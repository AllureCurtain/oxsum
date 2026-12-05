//! Settled usage record persistence, TPM windows, and daily Merkle leaves.

use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{CountsProvenance, UsageRow};
use crate::db::Db;
use crate::error::WalletError;
use crate::heads::USAGE_DAY_DOMAIN;
use crate::keys::{BudgetDuration, TagScope, TpmScopes};
use crate::wallet::{BONUS, CREDIT_LINE, FACILITY, WALLET};
use crate::webhooks::BUDGET_THRESHOLD_CROSSED;

impl Db {
    /// Records one settled turn's usage. Ignores a second writer of the same
    /// `request_id` — a replay rewrites nothing, and the first row stands.
    ///
    /// Called beside the settlement write, on the caller's pool: the ledger entry
    /// is the source of truth, and a missing row is drift for the reconciler to
    /// report, not a second opinion about money.
    ///
    /// A row that lands also rolls into `oxsum.usage_daily` in the same
    /// transaction, keyed by the settlement entry's `booking_date` — the same
    /// day a statement period would count the turn under, not the instant the
    /// write happened. A replay inserts no usage row and rolls nothing, so the
    /// daily table can never double-count one turn.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn record_usage(&self, row: &UsageRow) -> Result<(), WalletError> {
        self.record_usage_balanced(row, None).await
    }

    /// `record_usage` carrying the post-settle balance: `available` is the
    /// organization's balance after this settlement, in minor units, when the
    /// caller holds the wallet to read it — the figure `balance.low` judges its
    /// threshold against (issue #200). `None` (a caller without the wallet in
    /// hand) skips the check rather than guess at a balance.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn record_usage_balanced(
        &self,
        row: &UsageRow,
        available: Option<i64>,
    ) -> Result<(), WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let wrote = self.record_usage_in(&mut tx, row, available).await?;
        if wrote {
            tx.commit().await?;
        } else {
            tx.rollback().await?;
        }
        Ok(())
    }

    /// [`record_usage_balanced`](Self::record_usage_balanced) on the caller's
    /// transaction: the usage row, the day rollup, the end-user day leaf, the
    /// token-window accrual, the idempotency-claim receipt, the webhook
    /// enqueue and the anomaly check all land where the caller commits them —
    /// the task relay's terminal settle needs its row update and these writes
    /// atomic (issue #503). Answers `false` when the `request_id` already has
    /// a row — a replay writes nothing.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn record_usage_in(
        &self,
        tx: &mut crate::FinancialOp,
        row: &UsageRow,
        available: Option<i64>,
    ) -> Result<bool, WalletError> {
        let inserted = sqlx::query(
            "INSERT INTO oxsum.usage_records \
             (request_id, tenant_id, key_id, mandate_id, model, channel, price_version, kind, entry_id, \
              input_tokens, output_tokens, cached_tokens, cache_write_5m_tokens, \
              cache_write_1h_tokens, reasoning_tokens, tool_calls, image_input_tokens, \
              audio_input_tokens, video_input_tokens, image_output_tokens, \
              audio_output_tokens, service_tier, event_type, end_user, tags, usage_details, \
              charged_minor, freeze_minor, upstream_cost_minor, upstream_attempts, \
              provider_input_tokens, provider_output_tokens, \
              local_input_tokens, local_output_tokens, \
              status, failure_reason, cost_basis) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, \
                     $17, $18, $19, $20, $21, $22, $23, $24, $25, $26, $27, $28, $29, \
                     $30, $31, $32, $33, $34, $35, $36, $37) \
             ON CONFLICT (request_id) DO NOTHING",
        )
        .bind(&row.request_id)
        .bind(&row.tenant_id)
        .bind(row.key_id)
        .bind(row.mandate_id)
        .bind(&row.model)
        .bind(&row.channel)
        .bind(row.price_version)
        .bind(row.kind.as_str())
        .bind(row.entry_id)
        .bind(row.usage.input_tokens)
        .bind(row.usage.output_tokens)
        .bind(row.usage.cached_tokens)
        .bind(row.usage.cache_write_5m_tokens)
        .bind(row.usage.cache_write_1h_tokens)
        .bind(row.usage.reasoning_tokens)
        .bind(row.usage.tool_calls)
        .bind(row.usage.image_input_tokens)
        .bind(row.usage.audio_input_tokens)
        .bind(row.usage.video_input_tokens)
        .bind(row.usage.image_output_tokens)
        .bind(row.usage.audio_output_tokens)
        .bind(&row.usage.service_tier)
        .bind(&row.usage.event_type)
        .bind(&row.usage.end_user)
        .bind(serde_json::to_value(&row.usage.tags).unwrap_or_default())
        .bind(&row.usage.usage_details)
        .bind(row.charged_minor)
        .bind(row.freeze_minor)
        .bind(row.upstream_cost_minor)
        .bind(row.upstream_attempts)
        .bind(match row.counts {
            CountsProvenance::Provider { input, .. } => Some(input),
            _ => None,
        })
        .bind(match row.counts {
            CountsProvenance::Provider { output, .. } => Some(output),
            _ => None,
        })
        .bind(match row.counts {
            CountsProvenance::Local { input, .. } => Some(input),
            _ => None,
        })
        .bind(match row.counts {
            CountsProvenance::Local {
                output: Some(output),
                ..
            } => Some(output),
            _ => None,
        })
        .bind(&row.status)
        .bind(&row.failure_reason)
        .bind(row.cost_basis.as_str())
        .execute(tx.connection())
        .await?
        .rows_affected();
        if inserted == 0 {
            return Ok(false);
        }
        // The verified settlement event determines the posting day. Its tenant
        // binding prevents unrelated synthetic usage rows from entering rollups.
        {
            sqlx::query(
                "INSERT INTO oxsum.usage_daily \
                     (tenant_id, day, key_id, channel, model, turns, \
                      input_tokens, output_tokens, cached_tokens, reasoning_tokens, \
                      charged_minor) \
                 SELECT $1, e.booking_date, $2, $3, $4, 1, $5, $6, $7, $8, $9 \
                 FROM oxsum.financial_event_rows e WHERE e.entry_id = $10 AND e.tenant_id=$1 \
                 ON CONFLICT (tenant_id, day, channel, model, key_id) DO UPDATE SET \
                     turns = usage_daily.turns + 1, \
                     input_tokens = usage_daily.input_tokens + EXCLUDED.input_tokens, \
                     output_tokens = usage_daily.output_tokens + EXCLUDED.output_tokens, \
                     cached_tokens = usage_daily.cached_tokens + EXCLUDED.cached_tokens, \
                     reasoning_tokens = usage_daily.reasoning_tokens + EXCLUDED.reasoning_tokens, \
                     charged_minor = usage_daily.charged_minor + EXCLUDED.charged_minor",
            )
            .bind(&row.tenant_id)
            .bind(row.key_id)
            .bind(&row.channel)
            .bind(&row.model)
            .bind(row.usage.input_tokens)
            .bind(row.usage.output_tokens)
            .bind(row.usage.cached_tokens)
            .bind(row.usage.reasoning_tokens)
            .bind(row.charged_minor)
            .bind(row.entry_id)
            .execute(tx.connection())
            .await?;
        }
        // The per-customer day leaf (issue #337): a settled turn carrying an
        // `endUser` is in a usage report's scope, so its day's log is rewritten
        // inside the same transaction as the row it comes from.
        if row.status == "settled"
            && let Some(end_user) = row.usage.end_user.as_deref()
        {
            record_usage_day(tx, &row.tenant_id, end_user, row.entry_id).await?;
        }
        // A settled turn feeds its key's token window in the same transaction —
        // the durable rolling-minute allowance `tokensPerMinute` checks (issue
        // #203). The accrual keys on the settle's own instant (`now()`), because
        // the window is when the spend landed, not the day the ledger books it
        // under; a replayed write lands nothing, so the early return above keeps
        // the window from double-counting. Holds never reach here — only a
        // settle moves the window. Rows past the window are pruned as each
        // settle lands, so the table stays bounded by what admission can still
        // read.
        if let Some(key_id) = row.key_id {
            let tokens = row.usage.input_tokens + row.usage.output_tokens;
            if tokens > 0 {
                sqlx::query(
                    "INSERT INTO oxsum.tpm_windows (key_id, scope, window_start, tokens) \
                     VALUES ($1, '', date_trunc('second', now()), $2) \
                     ON CONFLICT (key_id, scope, window_start) DO UPDATE SET \
                         tokens = tpm_windows.tokens + EXCLUDED.tokens",
                )
                .bind(key_id)
                .bind(tokens)
                .execute(tx.connection())
                .await?;
                // Tag-scoped buckets (issue #209): the turn accrues into each
                // bucket its tags select, in the same transaction, so a scoped
                // cap reads the same settle that fills it. The turn's tag values
                // name the buckets (`tag:<name>=<value>` for Each/Concrete,
                // `tag:<name>` for Total); a turn carrying no matching tag writes
                // only the plain row above. Scopes are read off the key row — a
                // `key_id` that names no key (the `usage_daily` rollup keys on an
                // unattributed label, not a credential) reads no scopes, so a
                // re-scoped PATCH shapes the next settle, not this one.
                let scopes: Option<serde_json::Value> = sqlx::query_scalar(
                    "SELECT tokens_per_minute_scopes FROM oxsum.api_keys WHERE key_id = $1",
                )
                .bind(key_id)
                .fetch_optional(tx.connection())
                .await?
                .flatten();
                let scopes: Option<TpmScopes> = scopes.and_then(|v| serde_json::from_value(v).ok());
                if let Some(scopes) = scopes {
                    for (tag, scope) in scopes {
                        let tag_scope = TagScope { tag, scope };
                        if let Some(name) = tag_scope.scope_name(&row.usage.tags) {
                            sqlx::query(
                                "INSERT INTO oxsum.tpm_windows \
                                     (key_id, scope, window_start, tokens) \
                                 VALUES ($1, $2, date_trunc('second', now()), $3) \
                                 ON CONFLICT (key_id, scope, window_start) DO UPDATE SET \
                                     tokens = tpm_windows.tokens + EXCLUDED.tokens",
                            )
                            .bind(key_id)
                            .bind(name)
                            .bind(tokens)
                            .execute(tx.connection())
                            .await?;
                        }
                    }
                }
                sqlx::query(
                    "DELETE FROM oxsum.tpm_windows \
                     WHERE key_id = $1 \
                       AND window_start <= now() - interval '60 seconds'",
                )
                .bind(key_id)
                .execute(tx.connection())
                .await?;
            }
        }
        // A settled turn resolves the request's idempotency claim, whenever one was
        // made: a retry of a streamed turn cannot be handed the stream back, so it
        // is answered with this receipt (issue #132). Running here covers the
        // sweeper's settlements too, not only the turn's own write.
        let receipt = serde_json::json!({
            "object": "oxsum.receipt",
            "requestId": row.request_id,
            "kind": row.kind.as_str(),
            "chargedMinor": row.charged_minor,
            "freezeMinor": row.freeze_minor,
            "settlementEntryId": row.entry_id,
            "usage": serde_json::to_value(&row.usage).unwrap_or_default(),
        });
        sqlx::query(
            "UPDATE oxsum.idempotency_records \
             SET status = 'completed', response_status = 200, response_body = $2 \
             WHERE request_id = $1 AND status = 'in_flight'",
        )
        .bind(&row.request_id)
        .bind(&receipt)
        .execute(tx.connection())
        .await?;
        // Webhook subscribers hear about the turn in the same transaction, so a
        // landed settlement and its notification can never diverge — and the
        // early return on a replayed row above keeps the queue free of
        // duplicates (issue #144).
        Self::enqueue_request_settled(
            tx,
            &row.tenant_id,
            serde_json::json!({
                "requestId": row.request_id,
                "model": row.model,
                "channel": row.channel,
                "kind": row.kind.as_str(),
                "chargedMinor": row.charged_minor,
                "freezeMinor": row.freeze_minor,
                "settlementEntryId": row.entry_id,
                "inputTokens": row.usage.input_tokens,
                "outputTokens": row.usage.output_tokens,
            }),
        )
        .await?;
        // An anomalous close is its own event (issue #200): a `usage` row and a
        // zero-charge refusal carry no anomaly to report.
        Self::enqueue_anomaly(
            tx,
            &row.tenant_id,
            row.kind,
            serde_json::json!({
                "requestId": row.request_id,
                "model": row.model,
                "channel": row.channel,
                "kind": row.kind.as_str(),
                "chargedMinor": row.charged_minor,
                "freezeMinor": row.freeze_minor,
                "settlementEntryId": row.entry_id,
                "upstreamAttempts": row.upstream_attempts,
            }),
        )
        .await?;
        // balance.low judges the post-settle balance the caller measured against
        // the endpoint's threshold, once per crossing (issue #200).
        if let (Some(available), Ok(organization)) = (available, Uuid::parse_str(&row.tenant_id)) {
            Self::enqueue_balance_low(tx, organization, available).await?;
        }
        // The settling key's budget window is forecast off the same settled
        // figures this transaction just wrote (issue #220): a key carrying both
        // `spendLimitMinor` and `budgetDuration` is projected forward, and the
        // warning enqueues once per window when the projection crosses inside it.
        Self::forecast_key_budget(tx, &row.tenant_id, row.key_id).await?;
        // Armed budget thresholds re-evaluate off those same settled figures
        // (issue #232) — an organization the settle belongs to and the ledger
        // it posts to are both required for the read.
        if let Ok(organization) = Uuid::parse_str(&row.tenant_id) {
            Self::budget_thresholds(tx, organization, &row.tenant_id, row.key_id).await?;
        }
        Ok(true)
    }

    /// `budget.exhaustion_forecast` (issue #220): project the settling key's
    /// current `budgetDuration` window forward at the rate its committed spend
    /// has run so far, and enqueue the event when the projection crosses the
    /// `spendLimitMinor` inside the window.
    ///
    /// Runs inside `record_usage`'s transaction, so the projection reads the
    /// settled figures this settle just wrote — the same `key_committed_in`
    /// scope the hold-side limit check reads (`pending` holds in full plus
    /// settled entries booked on or after the period start) — and the event, the
    /// latch and the usage row commit or roll back together. Once per key per
    /// window: `budget_forecast_sent_for` records which window the forecast was
    /// sent for, locked `FOR UPDATE` so two settles of the key cannot both pass
    /// the not-yet-sent check. A re-PATCH of the constraint clears the latch.
    ///
    /// A key with no periodic limit, an unattributed settle (`key_id` `None`), or
    /// a synthetic tenant with no ledger all skip quietly — there is no window
    /// to project, or no books to read it from.
    async fn forecast_key_budget(
        tx: &mut crate::FinancialOp,
        tenant_id: &str,
        key_id: Option<Uuid>,
    ) -> Result<(), WalletError> {
        let Some(key_id) = key_id else { return Ok(()) };
        // The key's constraint and latch. `FOR UPDATE` serializes the check the
        // same way `balance.low`'s latch does: two settles of this key cannot
        // both read `sent_for != window_start` and enqueue the event twice.
        let key = sqlx::query(
            "SELECT spend_limit_minor, budget_duration, budget_forecast_sent_for \
             FROM oxsum.api_keys WHERE key_id = $1 FOR UPDATE",
        )
        .bind(key_id)
        .fetch_optional(tx.connection())
        .await?;
        let Some(key) = key else { return Ok(()) };
        let limit: Option<i64> = key.try_get("spend_limit_minor")?;
        let duration: Option<String> = key.try_get("budget_duration")?;
        let sent_for: Option<time::Date> = key.try_get("budget_forecast_sent_for")?;
        let (Some(limit), Some(duration)) = (limit, duration) else {
            return Ok(());
        };
        let duration = BudgetDuration::parse(&duration)?;
        let today = OffsetDateTime::now_utc().date();
        let window_start = duration.period_start(today);
        // Already forecast for this window — one event per key per period.
        if sent_for == Some(window_start) {
            return Ok(());
        }
        // The pool account indexes the key's committed spend is summed over —
        // resolved from the tenant ledger's account registry by path, the same
        // three pools the hold check sums. A tenant with no ledger yet (the
        // synthetic ids the suites seed) has no accounts table: nothing to read.
        let pools: Vec<i32> = sqlx::query_scalar("SELECT account_index FROM (SELECT * FROM oxsum.accounting_account_rows WHERE tenant_id=$2) \
             WHERE path = ANY($1)")
        .bind(vec![
            WALLET.to_owned(),
            BONUS.to_owned(),
            CREDIT_LINE.to_owned(),
        ])
        .bind(tenant_id)
        .fetch_all(tx.connection())
        .await?;
        if pools.is_empty() {
            return Ok(());
        }
        // Committed spend this window: settled charges booked on or after the
        // period start, plus every outstanding hold — the figure the limit check
        // itself reads, so the forecast and the enforcement agree.
        let committed: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(CASE WHEN p.direction = 'D' THEN p.amount_minor \
                                  ELSE -p.amount_minor END), 0)::bigint \
             FROM (SELECT * FROM oxsum.accounting_posting_rows WHERE tenant_id=$4) p \
             JOIN (SELECT * FROM oxsum.financial_event_rows WHERE tenant_id=$4) e ON e.entry_id = p.entry_id \
             WHERE p.account_index = ANY($1) AND e.provenance_actor = $2 \
               AND (p.layer = 'pending' OR e.booking_date >= $3)")
        .bind(&pools)
        .bind(key_id.as_simple().to_string())
        .bind(window_start)
        .bind(tenant_id)
        .fetch_one(tx.connection())
        .await?;
        let Some(mut forecast) =
            crate::webhooks::forecast_exhaustion(duration, window_start, today, committed, limit)
        else {
            return Ok(());
        };
        forecast.key_id = key_id;
        Self::enqueue_budget_forecast(tx, tenant_id, &forecast).await
    }

    /// `budget.threshold_crossed` (issue #232): every budget scope this settle
    /// burned against re-evaluates its consumption percentage, and each armed
    /// line — `budgetThresholdsPercent` on an enabled subscribed endpoint —
    /// fires at most once per window, latched by `budget_threshold_fires`
    /// inside this transaction.
    ///
    /// Three scopes where a numeric limit exists: the settling key's
    /// `spendLimitMinor` (windowed by its `budgetDuration`, cumulative without
    /// one), the minting member's `budgetLimitMinor` across every key they
    /// minted, and the organization's credit line. `committed` is the figure
    /// the hold-side limit checks read — settled spend plus every outstanding
    /// hold — and `consumedPercent` floors `committed * 100 / limit`, so the
    /// crossing line is the one the caller sees.
    ///
    /// The latch write and the delivery enqueue happen in `record_usage`'s
    /// transaction: commit lands both, rollback lands neither, a replayed
    /// usage row refires nothing, and two settles racing the same threshold
    /// cannot both pass — `INSERT … ON CONFLICT DO NOTHING` returns the newly
    /// latched rows only. A constraint PATCH deletes the scope's rows, so a
    /// re-set limit announces again.
    async fn budget_thresholds(
        tx: &mut crate::FinancialOp,
        organization: Uuid,
        tenant_id: &str,
        key_id: Option<Uuid>,
    ) -> Result<(), WalletError> {
        // Nobody armed means no read at all — the usual case costs one EXISTS.
        let armed: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM oxsum.webhook_endpoints \
             WHERE organization_id = $1 AND enabled \
               AND 'budget.threshold_crossed' = ANY(events) \
               AND cardinality(budget_thresholds) > 0)",
        )
        .bind(organization)
        .fetch_one(tx.connection())
        .await?;
        if !armed {
            return Ok(());
        }
        let accounts: Vec<(i32, String)> = sqlx::query_as("SELECT account_index, path FROM (SELECT * FROM oxsum.accounting_account_rows WHERE tenant_id=$2) \
             WHERE path = ANY($1)")
        .bind(vec![
            WALLET.to_owned(),
            BONUS.to_owned(),
            CREDIT_LINE.to_owned(),
            FACILITY.to_owned(),
        ])
        .bind(tenant_id)
        .fetch_all(tx.connection())
        .await?;
        let pools: Vec<i32> = accounts
            .iter()
            .filter(|(_, path)| path != FACILITY)
            .map(|(index, _)| *index)
            .collect();
        if pools.is_empty() {
            return Ok(());
        }
        let facility = accounts
            .iter()
            .find(|(_, path)| path == FACILITY)
            .map(|(index, _)| *index);
        let credit_pool = accounts
            .iter()
            .find(|(_, path)| path == CREDIT_LINE)
            .map(|(index, _)| *index);

        // `(scope, scope id, window start, limit, committed)` for every scope a
        // settle can burn against. `window_start` latches on the epoch for the
        // cumulative scopes — one row per endpoint+threshold until the limit
        // itself is re-set.
        let epoch = time::macros::date!(1970 - 01 - 01);
        let today = OffsetDateTime::now_utc().date();
        let mut scopes: Vec<(&'static str, Uuid, time::Date, i64, i64)> = Vec::new();
        if let Some(key_id) = key_id {
            let key = sqlx::query(
                "SELECT spend_limit_minor, budget_duration, created_by \
                 FROM oxsum.api_keys WHERE key_id = $1",
            )
            .bind(key_id)
            .fetch_optional(tx.connection())
            .await?;
            if let Some(key) = key {
                let limit: Option<i64> = key.try_get("spend_limit_minor")?;
                let duration: Option<String> = key.try_get("budget_duration")?;
                if let Some(limit) = limit {
                    let window_start = duration
                        .as_deref()
                        .map(BudgetDuration::parse)
                        .transpose()?
                        .map(|duration| duration.period_start(today));
                    let committed = Self::committed_for(
                        tx,
                        tenant_id,
                        &pools,
                        &[key_id.as_simple().to_string()],
                        window_start,
                    )
                    .await?;
                    scopes.push((
                        "key",
                        key_id,
                        window_start.unwrap_or(epoch),
                        limit,
                        committed,
                    ));
                }
                // The member's own line: the budget a membership carries across
                // every key its owner minted — cumulative, no window.
                if let Some(member) = key.try_get::<Option<Uuid>, _>("created_by")? {
                    let limit: Option<i64> = sqlx::query_scalar(
                        "SELECT budget_limit_minor FROM oxsum.memberships \
                         WHERE organization_id = $1 AND user_id = $2",
                    )
                    .bind(organization)
                    .bind(member)
                    .fetch_one(tx.connection())
                    .await?;
                    if let Some(limit) = limit {
                        let actors: Vec<String> = sqlx::query_scalar(
                            "SELECT replace(key_id::text, '-', '') FROM oxsum.api_keys \
                             WHERE organization_id = $1 AND created_by = $2",
                        )
                        .bind(organization)
                        .bind(member)
                        .fetch_all(tx.connection())
                        .await?;
                        let committed =
                            Self::committed_for(tx, tenant_id, &pools, &actors, None).await?;
                        scopes.push(("member", member, epoch, limit, committed));
                    }
                }
            }
        }
        // The organization's line is the credit facility against what is drawn —
        // settled draws plus the reservations in flight, like `credit_used`.
        if let (Some(facility), Some(credit_pool)) = (facility, credit_pool) {
            let limit: i64 = sqlx::query_scalar("SELECT -COALESCE(SUM(CASE WHEN p.direction = 'C' \
                         THEN p.amount_minor ELSE -p.amount_minor END), 0)::bigint \
                 FROM (SELECT * FROM oxsum.accounting_posting_rows WHERE tenant_id=$2) p \
                 JOIN (SELECT * FROM oxsum.financial_event_rows WHERE tenant_id=$2) e ON e.entry_id = p.entry_id \
                 WHERE p.account_index = $1 AND p.layer = 'settled' AND e.log_index IS NOT NULL")
            .bind(facility)
            .bind(tenant_id)
        .fetch_one(tx.connection())
            .await?;
            let headroom: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(CASE \
                         WHEN p.layer = 'settled' AND p.direction = 'C' THEN p.amount_minor \
                         WHEN p.layer = 'settled' AND p.direction = 'D' THEN -p.amount_minor \
                         WHEN p.layer = 'pending' AND p.direction = 'D' THEN -p.amount_minor \
                         WHEN p.layer = 'pending' AND p.direction = 'C' THEN p.amount_minor \
                         ELSE 0 END), 0)::bigint \
                 FROM (SELECT * FROM oxsum.accounting_posting_rows WHERE tenant_id=$2) p \
                 JOIN (SELECT * FROM oxsum.financial_event_rows WHERE tenant_id=$2) e ON e.entry_id = p.entry_id \
                 WHERE p.account_index = $1 AND e.log_index IS NOT NULL")
            .bind(credit_pool)
            .bind(tenant_id)
        .fetch_one(tx.connection())
            .await?;
            if limit > 0 {
                scopes.push((
                    "organization",
                    organization,
                    epoch,
                    limit,
                    (limit - headroom).max(0),
                ));
            }
        }

        for (scope, scope_id, window_start, limit, committed) in scopes {
            if limit <= 0 {
                continue;
            }
            let consumed_percent = (i128::from(committed.max(0)) * 100 / i128::from(limit)) as i32;
            // The crossing writes the latch row; `RETURNING` gives back only the
            // thresholds latched by this settle — a refire is impossible even
            // under two settles racing the same line.
            let fired = sqlx::query(
                "INSERT INTO oxsum.budget_threshold_fires \
                 (endpoint_id, scope, scope_id, window_start, threshold_percent) \
                 SELECT e.endpoint_id, $2, $3, $4, t \
                 FROM oxsum.webhook_endpoints e \
                 CROSS JOIN LATERAL unnest(e.budget_thresholds) AS t \
                 WHERE e.organization_id = $1 AND e.enabled \
                   AND 'budget.threshold_crossed' = ANY(e.events) AND t <= $5 \
                 ON CONFLICT DO NOTHING \
                 RETURNING endpoint_id, threshold_percent",
            )
            .bind(organization)
            .bind(scope)
            .bind(scope_id)
            .bind(window_start)
            .bind(consumed_percent)
            .fetch_all(tx.connection())
            .await?;
            let scope_key = match scope {
                "key" => "keyId",
                "member" => "memberId",
                _ => "organizationId",
            };
            for fire in fired {
                let endpoint_id: Uuid = fire.try_get("endpoint_id")?;
                let threshold: i16 = fire.try_get("threshold_percent")?;
                let delivery_id = Uuid::new_v4();
                let payload = crate::webhooks::event_envelope(
                    delivery_id,
                    BUDGET_THRESHOLD_CROSSED,
                    organization,
                    serde_json::json!({
                        "scope": scope,
                        scope_key: scope_id,
                        "limitMinor": limit,
                        "committedMinor": committed,
                        "consumedPercent": consumed_percent,
                        "thresholdPercent": threshold,
                        "windowStart": (window_start != epoch).then(|| window_start.to_string()),
                    }),
                );
                sqlx::query(
                    "INSERT INTO oxsum.webhook_deliveries \
                     (delivery_id, endpoint_id, organization_id, event_type, payload) \
                     VALUES ($1, $2, $3, $4, $5)",
                )
                .bind(delivery_id)
                .bind(endpoint_id)
                .bind(organization)
                .bind(BUDGET_THRESHOLD_CROSSED)
                .bind(payload)
                .execute(tx.connection())
                .await?;
            }
        }
        Ok(())
    }

    /// Settled spend plus outstanding holds attributed to `actors` — the
    /// committed figure the budget scopes share, windowed to entries booked on
    /// or after `since` when the scope's `budgetDuration` gives one (pending
    /// always counts in full, like `key_committed_in`).
    async fn committed_for(
        tx: &mut crate::FinancialOp,
        tenant_id: &str,
        pools: &[i32],
        actors: &[String],
        since: Option<time::Date>,
    ) -> Result<i64, WalletError> {
        Ok(sqlx::query_scalar("SELECT COALESCE(SUM(CASE WHEN p.direction = 'D' THEN p.amount_minor \
                                  ELSE -p.amount_minor END), 0)::bigint \
             FROM (SELECT * FROM oxsum.accounting_posting_rows WHERE tenant_id=$4) p \
             JOIN (SELECT * FROM oxsum.financial_event_rows WHERE tenant_id=$4) e ON e.entry_id = p.entry_id \
             WHERE p.account_index = ANY($1) AND e.provenance_actor = ANY($2) \
               AND (p.layer = 'pending' OR $3::date IS NULL OR e.booking_date >= $3)")
        .bind(pools)
        .bind(actors)
        .bind(since)
        .bind(tenant_id)
        .fetch_one(tx.connection())
        .await?)
    }
}

/// Whether `day` is sealed for `tenant_id` — the check `record_usage_day`
/// runs under its advisory locks (issue #1088). Mirrors the wallet's
/// `day_is_anchored_in`: free-standing because this leaf writer is the one
/// place outside the wallet that needs it, and the `to_regclass` guard keeps
/// a synthetic tenant whose `usage_anchors` table an old schema lacks from
/// failing the write.
async fn day_is_anchored_for_tenant(
    tx: &mut crate::FinancialOp,
    tenant_id: &str,
    day: time::Date,
) -> Result<bool, WalletError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM oxsum.usage_anchors a JOIN oxsum.organizations o USING(organization_id) WHERE o.tenant_id=$1 AND a.day=$2) OR EXISTS(SELECT 1 FROM oxsum.financial_evidence_streams s JOIN oxsum.organizations o ON o.organization_id=s.customer_id WHERE o.tenant_id=$1 AND s.closed_through >= $2)",
    )
    .bind(tenant_id)
    .bind(day)
    .fetch_one(tx.connection())
    .await?)
}

/// Rewrites one customer's leaf for the UTC day `entry_id` booked on (issue
/// #337): reads that day's settled rows in log order, folds their content
/// hashes with the ledger's own Merkle accumulator, and upserts the day row
/// with the count, root and domain-tagged leaf.
///
/// The fold is recomputed rather than extended: the root is a pure function of
/// the ledger rows, so a replayed or concurrent write converges on the same
/// answer and the row can never disagree with the rows it claims. The cost is
/// the day's settled-row count per settle; a day is bounded by one customer's
/// turns, and a later stage can keep the accumulator state if that ever shows.
async fn record_usage_day(
    tx: &mut crate::FinancialOp,
    tenant_id: &str,
    end_user: &str,
    entry_id: Uuid,
) -> Result<(), WalletError> {
    let scope =
        crate::accounting::AccountingScope::for_tenant_in(tx.connection(), tenant_id).await?;
    tx.lock_customer(scope).await?;
    let Some(day) = sqlx::query_scalar::<_, time::Date>("SELECT booking_date FROM (SELECT * FROM oxsum.financial_event_rows WHERE tenant_id=$2) WHERE entry_id = $1")
    .bind(entry_id)
    .bind(tenant_id)
        .fetch_optional(tx.connection())
    .await?
    else {
        return Ok(());
    };
    // The customer guard covers first-time and existing end-user leaves alike.
    // Recheck both day and financial-period closure before touching the projection.
    if day_is_anchored_for_tenant(tx, tenant_id, day).await? {
        return Err(WalletError::DaySealed);
    }
    let hashes: Vec<Vec<u8>> = sqlx::query_scalar("SELECT e.content_hash FROM oxsum.usage_records u \
         JOIN (SELECT * FROM oxsum.financial_event_rows WHERE tenant_id=$4) e ON e.entry_id = u.entry_id \
         WHERE u.tenant_id = $1 AND u.end_user = $2 AND u.status = 'settled' \
           AND e.booking_date = $3 \
         ORDER BY e.log_index")
    .bind(tenant_id)
    .bind(end_user)
    .bind(day)
    .bind(tenant_id)
        .fetch_all(tx.connection())
    .await?;
    if hashes.is_empty() {
        return Ok(());
    }
    let mut accumulator = doubleentry::MerkleAccumulator::new();
    for hash in &hashes {
        let array: [u8; 32] = hash.as_slice().try_into().map_err(|_| {
            WalletError::InvalidInput("a settled row's content hash is not 32 bytes".into())
        })?;
        accumulator.push(doubleentry::Hash::from_bytes(array));
    }
    let rows_root = accumulator.root();
    let count = i64::try_from(hashes.len()).unwrap_or(i64::MAX);
    // `day || count || rows_root`, the same order the verifier will rebuild.
    let mut payload = Vec::with_capacity(10 + 8 + 32);
    payload.extend_from_slice(day.to_string().as_bytes());
    payload.extend_from_slice(&count.to_le_bytes());
    payload.extend_from_slice(rows_root.as_bytes());
    let leaf = doubleentry::Hash::digest(USAGE_DAY_DOMAIN, &payload);
    sqlx::query(
        "INSERT INTO oxsum.usage_day_log \
             (tenant_id, end_user, day, entry_count, rows_root, leaf_hash) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (tenant_id, end_user, day) DO UPDATE SET \
             entry_count = EXCLUDED.entry_count, \
             rows_root = EXCLUDED.rows_root, \
             leaf_hash = EXCLUDED.leaf_hash, \
             updated_at = now()",
    )
    .bind(tenant_id)
    .bind(end_user)
    .bind(day)
    .bind(count)
    .bind(rows_root.as_bytes().to_vec())
    .bind(leaf.as_bytes().to_vec())
    .execute(tx.connection())
    .await?;
    Ok(())
}
