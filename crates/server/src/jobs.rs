//! The jobs worker (issue #166, roadmap P8-1).
//!
//! One background task claims due runs off `oxsum.jobs` — the periodic kinds
//! [`kinds`] names — and runs each kind's pass. The claim is `SKIP LOCKED` plus
//! a lease, so the queue is already multi-instance safe; a worker that dies
//! mid-run simply has its row claimed again once the lease lapses. Every
//! handler is idempotent, which is what makes that takeover safe.
//!
//! On a finished run the next occurrence is enqueued at the kind's own
//! interval; on a failed one [`Db::fail_job`] backs off until the row lands
//! `dead`, where it stands as the `jobs_dead` drift class's evidence while the
//! kind is re-enqueued on the dead cooldown.

use std::sync::Arc;
use std::time::Duration;

use oxsum_core::{
    DEAD_RESCHEDULE, Db, JobOutcome, ModelPair, ProbeOutcome, Retention, SecretKey, Tenants,
    UpstreamPrices, kinds, next_run, sweep_stale_holds,
};
use serde::Deserialize;
use time::OffsetDateTime;
use tracing::{error, info, warn};

use crate::metrics::Metrics;

/// How often the worker asks the table for due runs. The kinds' own `run_at`
/// spacing is what bounds how often a pass runs — the poll only bounds how
/// late one starts.
pub const POLL_INTERVAL: Duration = Duration::from_secs(5);

/// The HTTP client every upstream-facing pass shares — the gateway client's
/// own connection pool, exposed to the binary that wires `JobContext` so the
/// webhook, witness, price-sync and task-poll halves clone one pool instead of
/// each opening its own to the same endpoints.
pub fn http_client() -> reqwest::Client {
    crate::gateway::client()
}

/// What one run needs beyond the database.
#[derive(Clone)]
pub struct JobContext {
    /// The sweeper's stale-hold age, `OXSUM_HOLD_TIMEOUT`.
    pub hold_timeout: Duration,
    /// The shared registry `/metrics` renders.
    pub metrics: Metrics,
    /// The webhook delivery pass's pieces — `None` runs no `deliver-webhooks`
    /// kind, the same deployment `POST /api/v1/webhooks` refuses on. The
    /// upstream price-sync pass reuses the pair: the client fetches the live
    /// catalog, the key unseals each channel's `api_key_sealed` for the probe's
    /// `Authorization` header (issue #222).
    pub webhook: Option<(reqwest::Client, SecretKey)>,
    /// The retention windows, `OXSUM_RETENTION_*`.
    pub retention: Retention,
    /// Whether `OXSUM_UPSTREAM_PRICE_SYNC` lets the `SYNC_UPSTREAM_PRICES`
    /// periodic kind run. It still needs `webhook` for the fetcher and the
    /// credential unsealer, so both must hold (issue #222).
    pub upstream_price_sync: bool,
    /// The witness anchoring pieces, `OXSUM_WITNESS_URLS` + the head-signing
    /// seed: the pass publishes each organization's signed head to these
    /// endpoints (issue #231). `None` — no witnesses or no signing key —
    /// schedules no `witness-checkpoints` runs.
    pub witness: Option<WitnessConfig>,
    /// The provider-bill reconciliation's pieces (issue #283): the provider the
    /// `upstream-bill-sync` pass asks for each channel's daily billed cost —
    /// plus the sealing key `billable_channels` opens `bill_key_sealed` under.
    /// `None` — no provider impl or no sealing key — schedules no bill pass.
    pub bill_provider: Option<(Arc<dyn oxsum_core::UpstreamBillProvider>, SecretKey)>,
    /// The Solana deposit rail's verifier (issue #1117): the poll pass asks it
    /// to find-and-validate each `pending` intent's paying transaction. `None`
    /// — the rail unconfigured — schedules no `solana-deposits` runs.
    pub solana: Option<Arc<oxsum_core::SolanaRailVerifier>>,
    /// Direct non-custodial EVM deposit verifier (`crypto-evm`). `None`
    /// schedules no `evm-deposits` runs.
    pub evm: Option<Arc<oxsum_core::EvmRailVerifier>>,
}

/// The background task: startup enqueues whatever periodic kinds have nothing
/// due — which both schedules a first pass the way the old in-process loops
/// ran one, and heals a chain whose last link died with the process.
pub fn spawn_worker(db: Db, ctx: JobContext) -> tokio::task::JoinHandle<()> {
    spawn_worker_with_shutdown(db, ctx, tokio_util::sync::CancellationToken::new())
}

/// Stop claiming new work when cancelled, allowing the current pass to finish.
pub fn spawn_worker_with_shutdown(
    db: Db,
    ctx: JobContext,
    shutdown: tokio_util::sync::CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut periodic = vec![
            kinds::SWEEP_HOLDS,
            kinds::RECONCILE,
            kinds::PAYMENT_FULFILLMENT,
            kinds::STATEMENTS,
            kinds::RETENTION,
            kinds::USAGE_ANCHORS,
            kinds::SUBSCRIPTION_ROLLOVERS,
            kinds::PLAN_RECOGNITION,
            kinds::EXPIRE_LOTS,
            kinds::STATEMENT_PAST_DUE,
            kinds::RECONCILE_FINANCIAL,
            kinds::RECOVER_DEPOSIT_CREDITS,
        ];
        if ctx.webhook.is_some() {
            periodic.push(kinds::DELIVER_WEBHOOKS);
            // The task relay's poll pass reuses the same pair — the client to
            // reach the channel, the secret to open its credential (issue #503).
            periodic.push(kinds::POLL_TASKS);
            // The refund retry pass reuses the pair too: the secret unseals
            // the merchant credentials its PSP calls sign under (issue #608).
            periodic.push(kinds::REFUND_RETRIES);
        }
        if ctx.webhook.is_some() && ctx.upstream_price_sync {
            periodic.push(kinds::SYNC_UPSTREAM_PRICES);
        }
        if ctx.witness.is_some() {
            periodic.push(kinds::WITNESS_CHECKPOINTS);
        }
        if ctx.bill_provider.is_some() {
            periodic.push(kinds::UPSTREAM_BILL_SYNC);
        }
        if ctx.solana.is_some() {
            periodic.push(kinds::SOLANA_DEPOSITS);
        }
        if ctx.evm.is_some() {
            periodic.push(kinds::EVM_DEPOSITS);
        }
        for kind in periodic {
            match db.enqueue_job(kind, OffsetDateTime::now_utc()).await {
                Ok(true) => info!(kind, "scheduled a periodic job"),
                Ok(false) => {}
                Err(error) => error!(kind, %error, "could not schedule a periodic job"),
            }
        }
        while !shutdown.is_cancelled() {
            run_due(&db, &ctx).await;
            tokio::select! {
                () = shutdown.cancelled() => break,
                () = tokio::time::sleep(POLL_INTERVAL) => {},
            }
        }
    })
}

/// How far out a leader-required row is pushed when this worker cannot take
/// the kind's advisory lock — the leader is mid-pass, so the row should not
/// be reclaimable again in the next 5-second poll.
const LEADER_YIELD: time::Duration = time::Duration::seconds(60);

/// Claims due runs and dispatches each to its kind's pass — one iteration of
/// the worker loop, exposed so tests can drive it without the timer.
pub async fn run_due(db: &Db, ctx: &JobContext) {
    let jobs = match db.claim_due_jobs(16).await {
        Ok(jobs) => jobs,
        Err(error) => {
            error!(%error, "the jobs worker could not claim due runs");
            return;
        }
    };
    for job in jobs {
        // Leader election (issue #281): a leader-required run executes under a
        // session-scoped advisory lock held on a dedicated connection for the
        // whole pass. The lock outlives the claim lease, so a pass that runs
        // past CLAIM_LEASE_SECS cannot be reclaimed and duplicated mid-flight —
        // the reclaiming worker's try-lock fails and it hands the row back.
        // A crashed holder releases the lock with its connection, so the next
        // claim simply takes over.
        let mut leader_conn = if job.requires_leader {
            match db.pool().acquire().await {
                Ok(mut conn) => match Db::try_leader_lock(&mut conn, &job.kind).await {
                    Ok(true) => Some(conn),
                    Ok(false) => {
                        // Another instance is mid-pass on this kind. Yield:
                        // return the row to pending a little out so it is not
                        // hot-looped; this is the normal handoff, not a failure.
                        let _ = db
                            .unclaim_job(job.job_id, job.claimed_at, LEADER_YIELD)
                            .await;
                        ctx.metrics.job_run(&job.kind, "yielded");
                        continue;
                    }
                    Err(error) => {
                        // Cannot tell whether the lock is held — yield rather
                        // than run unlocked and risk a duplicate pass.
                        warn!(kind = %job.kind, %error, "could not try the job leader lock");
                        let _ = db
                            .unclaim_job(job.job_id, job.claimed_at, LEADER_YIELD)
                            .await;
                        ctx.metrics.job_run(&job.kind, "yielded");
                        continue;
                    }
                },
                Err(error) => {
                    warn!(kind = %job.kind, %error, "could not check out a leader-lock connection");
                    let _ = db
                        .unclaim_job(job.job_id, job.claimed_at, LEADER_YIELD)
                        .await;
                    ctx.metrics.job_run(&job.kind, "yielded");
                    continue;
                }
            }
        } else {
            None
        };
        let ran = run_one(db, ctx, &job).await;
        if let Some(conn) = leader_conn.as_mut() {
            match Db::leader_unlock(conn, &job.kind).await {
                Ok(true) => {}
                Ok(false) => warn!(kind = %job.kind, "the job leader lock was not held at release"),
                Err(error) => {
                    warn!(kind = %job.kind, %error, "could not release the job leader lock")
                }
            }
        }
        match ran {
            Ok(()) => {
                ctx.metrics.job_run(&job.kind, "done");
                if db
                    .finish_job(job.job_id, job.claimed_at)
                    .await
                    .unwrap_or(false)
                    && let Some(interval) = next_run(&job.kind)
                {
                    // The claim still stands, so the next occurrence is this
                    // worker's to schedule; a lapsed lease lets the next
                    // claimant schedule it instead.
                    let _ = db
                        .enqueue_job(&job.kind, OffsetDateTime::now_utc() + interval)
                        .await;
                }
            }
            Err(error) => {
                match db
                    .fail_job(job.job_id, job.claimed_at, &error.to_string())
                    .await
                {
                    Ok(Some(JobOutcome::Rescheduled(run_at))) => {
                        ctx.metrics.job_run(&job.kind, "failed");
                        warn!(kind = %job.kind, %error, %run_at, "a periodic job failed, retrying on the backoff");
                    }
                    Ok(Some(JobOutcome::Dead)) => {
                        ctx.metrics.job_run(&job.kind, "dead");
                        error!(kind = %job.kind, %error, "a periodic job exhausted its attempts");
                        // The dead row stays as the jobs_dead drift's evidence;
                        // a periodic kind's chain resumes on the cooldown rather
                        // than holding the pass hostage to one bad patch. An
                        // unknown kind carries no cadence — it stays dead.
                        if next_run(&job.kind).is_some() {
                            let _ = db
                                .enqueue_job(&job.kind, OffsetDateTime::now_utc() + DEAD_RESCHEDULE)
                                .await;
                        }
                    }
                    // The lease lapsed: whoever claimed the row next owns the
                    // outcome, so there is nothing here to record.
                    Ok(None) => {}
                    Err(error) => {
                        error!(kind = %job.kind, %error, "could not record a job's failure");
                    }
                }
            }
        }
    }
}

/// One run of the kind's pass.
async fn run_one(
    db: &Db,
    ctx: &JobContext,
    job: &oxsum_core::Job,
) -> Result<(), oxsum_core::WalletError> {
    let tenants = Tenants::for_database(db);
    match job.kind.as_str() {
        kinds::SWEEP_HOLDS => {
            crate::usage_recovery::recover_due(
                db,
                &tenants,
                ctx.webhook.as_ref().map(|(_, key)| key),
            )
            .await?;
            let older_than = OffsetDateTime::now_utc() - ctx.hold_timeout;
            let on = OffsetDateTime::now_utc().date();
            let report = sweep_stale_holds(db, &tenants, older_than, on).await?;
            if report.resolved > 0 {
                ctx.metrics.swept(report.resolved as u64);
                info!(
                    resolved = report.resolved,
                    "the hold sweeper resolved stale holds"
                );
            }
            if report.dead_lettered > 0 {
                ctx.metrics.dead_lettered(report.dead_lettered as u64);
                warn!(
                    dead_lettered = report.dead_lettered,
                    "the hold sweeper dead-lettered holds"
                );
            }
        }
        kinds::POLL_TASKS => {
            let report = poll_open_tasks(
                db,
                &tenants,
                ctx.webhook.as_ref(),
                OffsetDateTime::now_utc().date(),
            )
            .await;
            match report {
                Ok(report) => {
                    if report.settled > 0 || report.still_open > 0 {
                        info!(
                            polled = report.polled,
                            settled = report.settled,
                            still_open = report.still_open,
                            "the task-poll pass ran"
                        );
                    }
                }
                Err(error) => {
                    warn!(%error, "the task-poll pass failed");
                    return Err(error);
                }
            }
        }
        kinds::DELIVER_WEBHOOKS => {
            let Some((http, secret)) = &ctx.webhook else {
                return Err(oxsum_core::WalletError::Misconfigured(
                    "deliver-webhooks has no sealing key configured".into(),
                ));
            };
            crate::webhooks::deliver_due(db, http, secret, &ctx.metrics, None).await;
        }
        kinds::REFUND_RETRIES => {
            let Some((_http, secret)) = &ctx.webhook else {
                return Err(oxsum_core::WalletError::Misconfigured(
                    "refund-retries has no sealing key configured".into(),
                ));
            };
            crate::deposit_refunds::recover_due(db, secret).await?;
            let report = retry_due_refunds(db, secret).await;
            match report {
                Ok(report) => {
                    if report.retried > 0 || report.released > 0 {
                        info!(
                            due = report.due,
                            retried = report.retried,
                            released = report.released,
                            "the refund-retry pass ran"
                        );
                    }
                }
                Err(error) => {
                    warn!(%error, "the refund-retry pass failed");
                    return Err(error);
                }
            }
        }
        kinds::SYNC_UPSTREAM_PRICES => {
            let Some((_http, secret)) = &ctx.webhook else {
                return Err(oxsum_core::WalletError::Misconfigured(
                    "sync-upstream-prices has no sealing key configured".into(),
                ));
            };
            let report = sync_upstream_prices(
                db,
                &oxsum_integrations::provider_http::ProviderHttp::default(),
                secret,
            )
            .await?;
            info!(
                channels = report.channels,
                probed = report.probed,
                drifted = report.drifted,
                "the upstream price-sync pass probed the channels"
            );
        }
        kinds::WITNESS_CHECKPOINTS => {
            let Some(witness) = &ctx.witness else {
                return Err(oxsum_core::WalletError::Misconfigured(
                    "witness-checkpoints has no witnesses configured".into(),
                ));
            };
            let report = witness_checkpoints(db, &tenants, witness).await?;
            info!(
                organizations = report.organizations,
                anchored = report.anchored,
                cosigned = report.cosigned,
                unreachable = report.unreachable,
                "the witness-checkpoints pass published the heads"
            );
        }
        kinds::UPSTREAM_BILL_SYNC => {
            let Some((provider, secret)) = &ctx.bill_provider else {
                return Err(oxsum_core::WalletError::Misconfigured(
                    "upstream-bill-sync has no provider configured".into(),
                ));
            };
            let report = sync_upstream_bills(db, provider.as_ref(), secret).await?;
            info!(
                channels = report.channels,
                billed = report.billed,
                flagged = report.flagged,
                "the upstream-bill-sync pass reconciled the channels"
            );
        }
        kinds::PAYMENT_FULFILLMENT => {
            crate::merchant_payments::recover(db, &tenants).await?;
        }
        kinds::RECONCILE => {
            crate::merchant_payments::recover(db, &tenants).await?;
            let report = db.reconcile().await?;
            let drifted = report
                .classes
                .iter()
                .filter(|class| class.count > 0)
                .map(|class| format!("{:?}:{}", class.class, class.count))
                .collect::<Vec<_>>();
            if drifted.is_empty() {
                info!("the scheduled reconciliation found no drift");
            } else {
                warn!(drift = ?drifted, "the scheduled reconciliation found drift");
            }
        }
        kinds::STATEMENTS => {
            let report = db
                .run_statement_due(&tenants, OffsetDateTime::now_utc().date())
                .await?;
            info!(
                organizations = report.organizations,
                statements = report.statements,
                overdue_flipped = report.overdue_flipped,
                dunning_suspended = report.suspended,
                dunning_reinstated = report.reinstated,
                "the statements pass closed the ended month"
            );
        }
        kinds::USAGE_ANCHORS => {
            // Yesterday, not today: an open day's map can still change as the
            // day's settles land, and an anchor is immutable once written.
            let day = OffsetDateTime::now_utc().date() - time::Duration::days(1);
            let report = db.anchor_usage_days(day).await?;
            info!(
                day = %day,
                organizations = report.organizations,
                anchors = report.anchors,
                skipped = report.skipped,
                without_usage = report.without_usage,
                deferred = report.deferred,
                "the usage-anchor pass closed the previous day"
            );
        }
        kinds::PLAN_RECOGNITION => {
            let days = db.run_plan_recognition(200).await?;
            if days > 0 {
                info!(days, "plan recognition completed service days");
            }
        }
        kinds::SUBSCRIPTION_ROLLOVERS => {
            let report = db.rollover_due_subscriptions().await?;
            info!(
                rolled = report.rolled,
                expired = report.expired,
                "the subscription-rollover pass closed the ended periods"
            );
        }
        kinds::EXPIRE_LOTS => {
            let expired = db
                .expire_due_promo_lots(&tenants, 500, OffsetDateTime::now_utc().date())
                .await?;
            if expired > 0 {
                info!(expired, "the promo-lot expiry pass burned lapsed lots");
            }
        }
        kinds::STATEMENT_PAST_DUE => {
            let report = db.run_statement_past_due(200).await?;
            if report.flipped > 0 || report.suspended > 0 {
                info!(
                    flipped = report.flipped,
                    suspended = report.suspended,
                    "the statement-past-due pass ran"
                );
            }
        }
        kinds::RECONCILE_FINANCIAL => {
            // Yesterday, not today: a still-open day can book usage and orders
            // the run would flag as unmatched. The `daily` kind keys the run
            // so a re-pass under the same day replays rather than re-mints.
            let end = OffsetDateTime::now_utc().date() - time::Duration::days(1);
            let report = db.run_reconciliation("daily", end, end, None).await?;
            if report.matched {
                info!(run_id = %report.run_id, "the financial reconciliation found no drift");
            } else {
                warn!(
                    run_id = %report.run_id,
                    exceptions = report.exceptions,
                    "the financial reconciliation flagged exceptions"
                );
            }
        }
        kinds::RETENTION => {
            let report = db.run_retention(&ctx.retention).await?;
            info!(
                idempotency_records = report.idempotency_records,
                provider_raw_nulled = report.provider_raw_nulled,
                webhook_deliveries = report.webhook_deliveries,
                jobs = report.jobs,
                request_log = report.request_log,
                "the retention pass cleaned up"
            );
        }
        kinds::RECOVER_DEPOSIT_CREDITS => {
            let report = db
                .recover_x402_credits(&tenants, OffsetDateTime::now_utc().date())
                .await?;
            if report.found > 0 {
                info!(
                    found = report.found,
                    recovered = report.recovered,
                    still_failing = report.still_failing,
                    exhausted = report.exhausted,
                    "the x402 credit-recovery pass ran"
                );
            }
        }
        kinds::SOLANA_DEPOSITS => {
            let Some(verifier) = &ctx.solana else {
                return Err(oxsum_core::WalletError::Misconfigured(
                    "solana-deposits has no solana rail configured".into(),
                ));
            };
            let (checked, credited, expired, queued) = db
                .poll_solana_deposits(
                    verifier.as_ref(),
                    &tenants,
                    OffsetDateTime::now_utc().date(),
                )
                .await?;
            // The rail's operator surface (issue #1145): every pass refreshes
            // the exception-queue depth and the paid-but-uncredited gauges, so
            // a scrape reads the same table view the pass just worked. A
            // failed health read logs and is skipped — the pass itself
            // already ran; a metric must never fail the job.
            match db.solana_deposit_health().await {
                Ok((status_counts, paid_uncredited, oldest_secs, long_deferred)) => {
                    ctx.metrics.solana_deposit_health(
                        &status_counts,
                        paid_uncredited,
                        oldest_secs,
                        long_deferred,
                    );
                    if paid_uncredited > 0 {
                        warn!(
                            paid_uncredited,
                            oldest_secs, "solana deposits verified on-chain await their credit"
                        );
                    }
                    if long_deferred > 0 {
                        warn!(
                            long_deferred,
                            "solana deposits deferred too long to be routine"
                        );
                    }
                }
                Err(error) => {
                    warn!(%error, "the solana deposit-health read failed; gauges not refreshed")
                }
            }
            if checked > 0 || expired > 0 || queued > 0 {
                info!(
                    checked,
                    credited, expired, queued, "the solana deposit-poll pass ran"
                );
            }
        }
        kinds::EVM_DEPOSITS => {
            let Some(verifier) = &ctx.evm else {
                return Err(oxsum_core::WalletError::Misconfigured(
                    "evm-deposits has no evm rail configured".into(),
                ));
            };
            let summary = db
                .poll_evm_deposits(
                    verifier.as_ref(),
                    &tenants,
                    OffsetDateTime::now_utc().date(),
                )
                .await?;
            if summary.checked > 0 || summary.expired > 0 || summary.exceptions > 0 {
                info!(
                    checked = summary.checked,
                    credited = summary.credited,
                    expired = summary.expired,
                    exceptions = summary.exceptions,
                    "the evm deposit-poll pass ran"
                );
            }
        }
        kinds::CLOSE_MONTH => {
            // The operator's month rides the payload, validated when the
            // request queued it. A missing or malformed one is a row this
            // build did not queue: the attempt fails like any other, and once
            // the attempts run out the row stays dead, because the kind has no
            // cadence to resume on.
            let month = job
                .payload
                .get("month")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    oxsum_core::WalletError::InvalidInput(
                        "a close-month run needs payload.month".into(),
                    )
                })?;
            let first = month_first(month).map_err(|error| {
                oxsum_core::WalletError::InvalidInput(format!("close-month payload.month: {error}"))
            })?;
            // The pass writes its progress to the row as it walks, fenced on
            // this claim; the failures it names ride that progress, and the
            // next queue of the month retries the whole set idempotently (a
            // sealed month answers its record).
            let progress = db
                .close_month_organizations(&tenants, first, job.job_id, job.claimed_at)
                .await?;
            info!(
                month,
                organizations = progress.organizations,
                sealed = progress.sealed,
                failed = progress.failed,
                "the manual close-month pass ran"
            );
        }
        other => {
            return Err(oxsum_core::WalletError::InvalidInput(format!(
                "unknown job kind {other:?}"
            )));
        }
    }
    Ok(())
}

/// `YYYY-MM` as the month's first day — the shape `oxsum_core::statement_period`
/// accepts when the request queues the run, kept local so the worker reads the
/// payload it owns without re-running the request's ended check.
fn month_first(month: &str) -> Result<time::Date, String> {
    let bad = || "month must be YYYY-MM".to_string();
    let (year, month) = month.split_once('-').ok_or_else(bad)?;
    let year = year.parse::<i32>().map_err(|_| bad())?;
    let month =
        time::Month::try_from(month.parse::<u8>().map_err(|_| bad())?).map_err(|_| bad())?;
    time::Date::from_calendar_date(year, month, 1).map_err(|_| bad())
}

/// The witness anchoring pass's dependencies (issue #231): the HTTP client,
/// the key the operator signs heads under, and the `tlog-witness` endpoints
/// `OXSUM_WITNESS_URLS` names.
#[derive(Clone)]
pub struct WitnessConfig {
    /// The HTTP client that POSTs each `add-checkpoint` request and reads the
    /// cosigned note back from the witness.
    pub http: reqwest::Client,
    /// The `OXSUM_HEAD_SIGNING_KEY` seed — the signing key is derived per pass
    /// (`SigningKey` is deliberately not `Clone`).
    pub head_signing_seed: [u8; 32],
    /// The `tlog-witness` base URLs `OXSUM_WITNESS_URLS` names, without a
    /// trailing slash; the pass appends `/add-checkpoint` to each when it
    /// offers a head.
    pub urls: Vec<String>,
}

/// What a `WITNESS_CHECKPOINTS` pass did, for the worker's log line.
struct WitnessReport {
    /// The organizations the pass walked.
    organizations: usize,
    /// The heads newly anchored this pass.
    anchored: usize,
    /// The cosignatures the witnesses returned.
    cosigned: usize,
    /// The witnesses that did not answer — logged, never fatal: one unreachable
    /// witness must not hold every other signature hostage, and the next pass
    /// retries the head anyway.
    unreachable: usize,
}

/// One `WITNESS_CHECKPOINTS` pass (issue #231): for every organization, publish
/// the signed head to each configured witness, then record the checkpoint and
/// the cosigned notes inside one transaction. The witness's own state machine
/// (trust, consistency proof, fork refusal) runs on its side; the pass only
/// publishes and persists.
///
/// A witness that does not answer counts `unreachable` and the pass records
/// the others — partial anchoring is real anchoring. A head that *shrunk*
/// below the stored checkpoint or a note that will not parse fails the run:
/// both say our own log contradicts what we already vouched for, which is
/// never routine.
async fn witness_checkpoints(
    db: &Db,
    tenants: &Tenants,
    cfg: &WitnessConfig,
) -> Result<WitnessReport, oxsum_core::WalletError> {
    let mut report = WitnessReport {
        organizations: 0,
        anchored: 0,
        cosigned: 0,
        unreachable: 0,
    };
    let organizations = db.organization_tenants().await?;
    for (organization, tenant) in organizations {
        report.organizations += 1;
        let wallet = tenants.get(&tenant).await?;
        let signing = oxsum_core::signing_key(cfg.head_signing_seed).map_err(|error| {
            oxsum_core::WalletError::Misconfigured(format!("head signing key: {error}"))
        })?;
        let signed = wallet.signed_head(&signing).await?;
        let Some(stored) = db.witness_checkpoint_state(organization).await? else {
            // First anchor: the witness takes the first non-empty head on
            // trust — from an empty starting head there is nothing to prove,
            // and the proof's empty path is exactly what the wire encodes.
            let empty = oxsum_core::ConsistencyProof {
                old_size: 0,
                new_size: signed.head.size,
                path: Vec::new(),
            };
            witness_offer(db, cfg, organization, &signed, empty, &mut report).await?;
            report.anchored += 1;
            continue;
        };
        let (old_size, old_note) = stored;
        let old = oxsum_core::SignedTreeHead::parse(&old_note).map_err(|error| {
            oxsum_core::WalletError::InvalidInput(format!(
                "the stored checkpoint does not parse: {error}"
            ))
        })?;
        if signed.head.size == old.head.size {
            if signed.head.root != old.head.root {
                return Err(oxsum_core::WalletError::Conflict(
                    "the current head contradicts the one the witnesses already cosigned — same size, different root"
                        .into(),
                ));
            }
            continue; // the anchored head is already current
        }
        if signed.head.size < old.head.size {
            return Err(oxsum_core::WalletError::Conflict(format!(
                "the log shrunk below the anchored head ({} < {old_size})",
                signed.head.size
            )));
        }
        let consistency = wallet.consistency(old.head.size, &signing).await?;
        witness_offer(
            db,
            cfg,
            organization,
            &signed,
            consistency.proof,
            &mut report,
        )
        .await?;
        report.anchored += 1;
    }
    Ok(report)
}

/// Offers one organization's new head to every witness and records the
/// checkpoint with whatever cosignatures answered, in one transaction: the
/// progress marker and the vouchers land or vanish together.
async fn witness_offer(
    db: &Db,
    cfg: &WitnessConfig,
    organization: uuid::Uuid,
    signed: &oxsum_core::SignedHead,
    proof: oxsum_core::ConsistencyProof,
    report: &mut WitnessReport,
) -> Result<(), oxsum_core::WalletError> {
    let head_note = oxsum_core::SignedTreeHead::parse(&signed.note).map_err(|error| {
        oxsum_core::WalletError::InvalidInput(format!("the signed head does not re-parse: {error}"))
    })?;
    let request = oxsum_core::AddCheckpoint::new(head_note, proof);
    let body = request.to_body();
    let mut tx = oxsum_core::FinancialOp::begin(db.pool()).await?;
    Db::record_witness_checkpoint(&mut tx, organization, signed.head.size as i64, &signed.note)
        .await?;
    for url in &cfg.urls {
        let add = format!("{url}/add-checkpoint");
        match cfg
            .http
            .post(&add)
            .header("content-type", "text/plain")
            .timeout(Duration::from_secs(10))
            .body(body.clone())
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => {
                let cosigned = response.text().await.unwrap_or_default();
                Db::record_witness_cosignature(
                    &mut tx,
                    organization,
                    url,
                    signed.head.size as i64,
                    cosigned.trim(),
                )
                .await?;
                report.cosigned += 1;
            }
            Ok(response) => {
                report.unreachable += 1;
                warn!(
                    %organization, %add, status = %response.status(),
                    "a witness refused the checkpoint"
                );
            }
            Err(error) => {
                report.unreachable += 1;
                warn!(%organization, %add, %error, "a witness could not be reached");
            }
        }
    }
    tx.commit().await?;
    Ok(())
}

/// What a `SYNC_UPSTREAM_PRICES` pass did, for the worker's log line.
struct SyncReport {
    /// The channels the pass tried to probe.
    channels: usize,
    /// The channels whose catalog answered and diffed.
    probed: usize,
    /// The open drift rows the pass left behind.
    drifted: usize,
}

/// The live catalog as a probe reads it: `{data:{models:[...]}}`, each model
/// carrying the model name and its `upstream` block. `CatalogModel` is
/// serialize-only, so the wire side needs its own shape (issue #222).
#[derive(Deserialize)]
struct RemoteCatalog {
    data: RemoteData,
}

#[derive(Deserialize)]
struct RemoteData {
    models: Vec<RemotePricedModel>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemotePricedModel {
    model: String,
    upstream: Option<UpstreamPrices>,
}

/// One `SYNC_UPSTREAM_PRICES` pass: probe every channel's live catalog, diff
/// its `upstream` rates against the stored ones, and let the persistence layer
/// open or resolve drift. A channel that will not answer records its outcome
/// and the pass moves on — drift is detected, never inferred from silence, so
/// one unreachable channel never fails the pass.
async fn sync_upstream_prices(
    db: &Db,
    http: &oxsum_integrations::provider_http::ProviderHttp,
    secret: &SecretKey,
) -> Result<SyncReport, oxsum_core::WalletError> {
    let channels = db.probe_channels().await?;
    let stored = db.catalog().await?;
    let mut report = SyncReport {
        channels: channels.len(),
        probed: 0,
        drifted: 0,
    };
    for channel in channels {
        match probe_channel(db, http, secret, &channel, &stored).await {
            Ok(drifted) => {
                report.probed += 1;
                report.drifted += drifted;
            }
            Err(error) => {
                error!(channel = %channel.name, %error, "the upstream price probe failed");
            }
        }
    }
    Ok(report)
}

/// Probes one channel and returns how many fresh drift rows the diff opened.
/// Every failure is recorded as its own probe outcome rather than propagated:
/// the channel's catalog is the probe's business, not the pass's.
async fn probe_channel(
    db: &Db,
    http: &oxsum_integrations::provider_http::ProviderHttp,
    secret: &SecretKey,
    channel: &oxsum_core::ProbeChannel,
    stored: &[oxsum_core::CatalogModel],
) -> Result<usize, oxsum_core::WalletError> {
    let api_key = match &channel.api_key_sealed {
        Some(sealed) => match secret.open(sealed) {
            Ok(api_key) => api_key,
            Err(_error) => {
                db.record_probe(&channel.name, ProbeOutcome::Auth, "provider request failed")
                    .await?;
                return Ok(0);
            }
        },
        // A pool with no active credential has no key to probe under — the
        // outcome records it rather than skipping the channel silently.
        None => {
            db.record_probe(&channel.name, ProbeOutcome::Auth, "no active credential")
                .await?;
            return Ok(0);
        }
    };
    let call = match http
        .request(
            reqwest::Method::GET,
            &channel.base_url,
            &channel.destination_policy,
            &["api", "v1", "pricing"],
        )
        .await
    {
        Ok(call) => call,
        Err(_error) => {
            db.record_probe(
                &channel.name,
                ProbeOutcome::Unreachable,
                "provider request failed",
            )
            .await?;
            return Ok(0);
        }
    };
    let response = match call
        .bearer_auth(api_key)
        .timeout(Duration::from_secs(10))
        .send()
        .await
    {
        Ok(response) => response,
        Err(_error) => {
            db.record_probe(
                &channel.name,
                ProbeOutcome::Unreachable,
                "provider request failed",
            )
            .await?;
            return Ok(0);
        }
    };
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        db.record_probe(&channel.name, ProbeOutcome::Auth, status.as_str())
            .await?;
        return Ok(0);
    }
    if !status.is_success() {
        db.record_probe(&channel.name, ProbeOutcome::Invalid, status.as_str())
            .await?;
        return Ok(0);
    }
    let catalog = match response.json::<RemoteCatalog>().await {
        Ok(catalog) => catalog,
        Err(_error) => {
            db.record_probe(
                &channel.name,
                ProbeOutcome::Invalid,
                "provider request failed",
            )
            .await?;
            return Ok(0);
        }
    };

    // Pair each stored model for this channel with the live entry of the same
    // name. A live model the stored side never saw has nothing to contradict,
    // so it is not added; a stored model the live catalog dropped pairs
    // `live: None` and resolves whatever drift was open on it.
    let mut pairs: Vec<ModelPair<'_>> = Vec::new();
    let mut drifted = 0;
    for entry in stored.iter().filter(|entry| entry.channel == channel.name) {
        let live = catalog
            .data
            .models
            .iter()
            .find(|remote| remote.model == entry.model);
        pairs.push(ModelPair {
            model: &entry.model,
            stored: entry.price.upstream.as_ref(),
            live: live.and_then(|remote| remote.upstream.as_ref()),
        });
        if let (Some(stored_up), Some(live_up)) = (
            entry.price.upstream.as_ref(),
            live.and_then(|r| r.upstream.as_ref()),
        ) {
            drifted += oxsum_core::diff_upstream(stored_up, live_up).len();
        }
    }
    db.sync_upstream_prices(&channel.name, &pairs).await?;
    db.record_probe(
        &channel.name,
        ProbeOutcome::Ok,
        &format!("{} models", catalog.data.models.len()),
    )
    .await?;
    Ok(drifted)
}

/// What an `UPSTREAM_BILL_SYNC` pass did, for the worker's log line.
struct BillSyncReport {
    /// The channels the pass tried to reconcile.
    channels: usize,
    /// The channels whose provider answered a billed total — the rest recorded
    /// a coverage-gap day (`provider_billed_minor` NULL).
    billed: usize,
    /// The bill rows whose drift crossed the alert threshold.
    flagged: usize,
}

/// One `UPSTREAM_BILL_SYNC` pass: pull each channel's billed cost for
/// yesterday, record it against the day's Σ `upstream_cost_minor`, and let the
/// persistence layer flag drift over the alert threshold. Yesterday, not today —
/// a provider's own day roll-up closes at midnight UTC, so pulling today's
/// partial figure would read a half-day as a full bill and flag a false drift.
/// One channel that will not answer records a coverage-gap row and the pass
/// moves on; drift is detected, never inferred from silence.
async fn sync_upstream_bills(
    db: &Db,
    provider: &dyn oxsum_core::UpstreamBillProvider,
    secret: &SecretKey,
) -> Result<BillSyncReport, oxsum_core::WalletError> {
    let channels = db.billable_channels(secret).await?;
    // Yesterday's observation window; provider reports may still be revised.
    let date = (OffsetDateTime::now_utc() - time::Duration::days(1)).date();
    let mut report = BillSyncReport {
        channels: channels.len(),
        billed: 0,
        flagged: 0,
    };
    for channel in channels {
        // OpenAI Costs is organization scoped, so the immutable scoped import
        // owns new observations. Preserve any old unscoped row without upsert.
        if channel.protocol == oxsum_core::OPENAI {
            continue;
        }
        let bill = provider.daily_cost(&channel, date).await;
        if bill.is_some() {
            report.billed += 1;
        }
        match db.record_bill(&channel, date, bill).await {
            Ok(row) => {
                report.flagged += usize::from(row.flagged);
            }
            Err(error) => {
                error!(channel = %channel.name, %error, "the bill record failed");
            }
        }
    }
    Ok(report)
}

/// What one `poll-tasks` pass did.
#[derive(Debug, Default)]
struct TaskPollReport {
    /// Open tasks the pass asked upstream about.
    polled: usize,
    /// Tasks the pass walked to a terminal state and settled.
    settled: usize,
    /// Tasks still open after the pass — `submitted` or `running`.
    still_open: usize,
}

/// The `poll-tasks` pass: ask each open task's channel for the job's state and
/// settle the hold on the terminal answer (issue #503).
///
/// The pass is deliberately unleadered: two workers polling the same task
/// race on the settlement's derived key, which only one can win — a loser is
/// a wasted upstream question, not a double charge. The batch is bounded per
/// pass so a backlog drains over ticks rather than in one sweep; a task left
/// open past the hold timeout is the sweeper's, the same as any orphaned
/// hold.
async fn poll_open_tasks(
    db: &Db,
    tenants: &Tenants,
    webhook: Option<&(reqwest::Client, SecretKey)>,
    on: time::Date,
) -> Result<TaskPollReport, oxsum_core::WalletError> {
    let Some((_http, secret)) = webhook else {
        return Err(oxsum_core::WalletError::Misconfigured(
            "poll-tasks needs the webhook client and the sealing key".into(),
        ));
    };
    let http = oxsum_integrations::provider_http::ProviderHttp::default();
    let targets = db.open_task_poll_targets(64).await?;
    let mut report = TaskPollReport {
        polled: targets.len(),
        ..TaskPollReport::default()
    };
    for target in targets {
        let task = target.task;
        let Some(endpoint) = target.endpoint else {
            report.still_open += 1;
            continue;
        };
        let Some(sealed) = &endpoint.api_key_sealed else {
            // An old task with no captured credential cannot be safely
            // redirected to a later pool member; leave it for recovery.
            report.still_open += 1;
            continue;
        };
        let api_key = match secret.open(sealed) {
            Ok(key) => key,
            Err(error) => {
                error!(%error, task = %task.task_id, "a task's credential would not open");
                report.still_open += 1;
                continue;
            }
        };
        let call = match http
            .request(
                reqwest::Method::GET,
                &endpoint.base_url,
                &endpoint.destination_policy,
                &["tasks", &task.external_task_id],
            )
            .await
        {
            Ok(call) => call,
            Err(error) => {
                warn!(%error, task = %task.task_id, "task poll destination refused");
                report.still_open += 1;
                continue;
            }
        };
        let upstream = match call
            .timeout(Duration::from_secs(30))
            .bearer_auth(&api_key)
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) => {
                warn!(error = %error.without_url(), task = %task.task_id, "the task poll's upstream was unreachable");
                report.still_open += 1;
                continue;
            }
        };
        if !upstream.status().is_success() {
            warn!(status = %upstream.status(), task = %task.task_id,
                "the task poll's upstream refused");
            report.still_open += 1;
            continue;
        }
        let body: serde_json::Value = match upstream.json().await {
            Ok(body) => body,
            Err(error) => {
                warn!(%error, task = %task.task_id, "the task poll's answer was not JSON");
                report.still_open += 1;
                continue;
            }
        };
        // The reported state: `status` is the wire spelling new-api and its
        // kin use; `state` covers the providers that name it theirs.
        let raw_state = body
            .get("status")
            .or_else(|| body.get("state"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let state = match oxsum_core::TaskState::parse(raw_state) {
            Ok(state) => state,
            Err(_) => {
                // An unrecognized state is mid-flight to us — upstream's own
                // vocabulary for "still working" is `running` to the row.
                oxsum_core::TaskState::Running
            }
        };
        if !state.is_terminal() {
            if let Err(error) = db
                .heartbeat_task(task.task_id, state == oxsum_core::TaskState::Running)
                .await
            {
                warn!(%error, task = %task.task_id, "marking a task running failed");
            }
            report.still_open += 1;
            continue;
        }
        // The terminal answer's usage, normalized through the tasks adapter —
        // the same seam a chat turn's report reads through.
        let usage = oxsum_core::adapter_for(oxsum_core::TASKS).and_then(|a| a.usage(&body));
        let outcome = oxsum_core::TaskOutcome {
            state,
            usage,
            result_json: body.get("result").cloned(),
            error_json: body.get("error").cloned(),
            usage_json: body.get("usage").cloned(),
        };
        match oxsum_core::settle_task(db, tenants, &task, task.organization_id, &outcome, on).await
        {
            Ok(_) => report.settled += 1,
            Err(oxsum_core::WalletError::Conflict(_)) => {
                // A conflict is not proof of completion. Confirm the retained
                // task and its accounting source on a fresh connection.
                match db.task(task.organization_id, task.task_id).await {
                    Ok(Some(current))
                        if matches!(db.confirm_task_closure(tenants, &current).await, Ok(true)) =>
                    {
                        report.settled += 1
                    }
                    _ => report.still_open += 1,
                }
            }
            Err(error) => {
                error!(%error, task = %task.task_id, "the task settle failed");
                report.still_open += 1;
            }
        }
    }
    Ok(report)
}

/// What one `refund-retries` pass did.
#[derive(Debug, Default)]
struct RefundRetryReport {
    /// `provider_pending` refunds whose `next_retry_at` was due.
    due: usize,
    /// Refunds the pass re-issued a provider call for.
    retried: usize,
    /// Reservations the pass released — the attempt budget ran out or the
    /// provider refused outright.
    released: usize,
}

/// Claims each due refund before I/O, then retrieves or safely creates the
/// pinned external operation. The durable bounded lease survives crashes and
/// excludes concurrent workers. Unknown outcomes remain reserved even after
/// automatic retries stop; a signed terminal event is still recoverable.
async fn retry_due_refunds(
    db: &Db,
    secret: &SecretKey,
) -> Result<RefundRetryReport, oxsum_core::WalletError> {
    let http = oxsum_integrations::provider_http::ProviderHttp::default();
    let due = db.due_refund_retries(64).await?;
    let mut report = RefundRetryReport {
        due: due.len(),
        ..RefundRetryReport::default()
    };
    for refund in due {
        let Some(target) = db.claim_refund_attempt(refund.refund_id).await? else {
            continue;
        };
        let Some(context) = db
            .merchant_signing_context(target.merchant_id, target.merchant_version_id, secret)
            .await?
        else {
            // Missing configuration does not disprove an external operation.
            report.retried += 1;
            continue;
        };
        let Some(provider_payment) = target.provider_payment_id.as_deref() else {
            report.retried += 1;
            continue;
        };
        match oxsum_integrations::merchant_checkout::create_refund(
            &context,
            &target.refund,
            provider_payment,
            &http,
        )
        .await
        {
            Ok(handle) => {
                db.note_refund_provider(refund.refund_id, &handle.provider_refund_id)
                    .await?;
                // Acknowledgment retains the precommitted recovery schedule.
                // Only a signed terminal event settles or releases funds.
                report.retried += 1;
            }
            Err(oxsum_integrations::merchant_checkout::RefundRequestError::Unknown) => {
                report.retried += 1;
            }
            Err(oxsum_integrations::merchant_checkout::RefundRequestError::Refused) => {
                if db.refuse_claimed_refund(refund.refund_id).await? {
                    report.released += 1;
                } else {
                    report.retried += 1;
                }
            }
        }
    }
    Ok(report)
}
