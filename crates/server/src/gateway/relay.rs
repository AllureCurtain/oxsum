//! Relaying an upstream stream, and settling the turn however it ends.
//!
//! Three ways a turn ends, and all three settle:
//!
//! - Upstream finishes. The usage it reported is the charge, or the degraded settle when it
//!   reported none — the locally-estimated input only (issue #230).
//! - Upstream fails mid-stream. What was forwarded is estimated on the cancelled side; the rest
//!   is not charged.
//! - The client goes away. hyper drops the response body, which drops the generator below, which
//!   drops the upstream response — reqwest's only way to cancel a call — and the turn settles from
//!   what had been forwarded, as `client_cancelled`, or as the finished turn it already was when the
//!   client left after upstream had ended.
//!
//! The last one is why the turn owns its settlement instead of the handler doing it: a dropped
//! future runs no code after the drop point, so the promise to settle travels with the data. It is
//! also why the settlement outlives the response body: the plan is only given up once an entry has
//! been attempted, so a client that disconnects *during* the append is settled by the drop instead
//! of leaving its hold outstanding. An OpenAI SDK client does exactly that, closing the connection as
//! soon as it reads the terminator.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use futures_core::Stream;
use http_body::Frame;
use oxsum_core::{
    Attribution, CountsProvenance, Db, PresentedMandate, Price, Serving, Settlement,
    SettlementKind, SettlementMandate, Tenants, UsageAdapter, UsageRecord, UsageRow, Wallet,
    WalletError, estimate_tokens, settlement_key_for,
};
use serde_json::Value;
use tokio::sync::broadcast;

use crate::billing::BillingEvent;
use crate::metrics::Metrics;

/// How much forwarded text is kept for the local estimate.
///
/// A turn that streams longer than this is estimated from its first 256 KiB. That undercounts the
/// output, and an undercount is the platform's cost rather than the user's (product.md): the
/// alternative is holding a whole completion in memory to price it.
const ESTIMATE_WINDOW: usize = 256 * 1024;

/// A progress event goes out at most every this many forwarded answer characters.
///
/// The dashboard shows live turns; per-chunk events would be a push per upstream packet.
const PROGRESS_EVERY_CHARS: usize = 1024;

/// What a turn is charged for.
#[derive(Debug, Clone)]
pub enum Charge {
    /// No customer charge, including flat fees: upstream failed, was unreachable,
    /// or a whole-response guardrail withheld the answer.
    Nothing,
    /// Upstream's own counts, normalized. Boxed: the record is wide and the other
    /// variants carry nothing.
    Usage(Box<UsageRecord>),
    /// A cached answer the store served (issue #497): the original turn's usage,
    /// repriced at the cache-read rate the hit deserves — every input token is a
    /// cached token, which is what "reused the answer" means to the price book —
    /// plus the entry id the answer was first produced under, so the v10
    /// settlement's `cache` block can name it.
    Cached {
        /// The original turn's usage, folded so the whole input counts as read.
        usage: Box<UsageRecord>,
        /// The ledger entry the answer was first produced under.
        source_entry_id: uuid::Uuid,
    },
    /// A local estimate — under kind `estimated` the input side only (the
    /// degraded policy, issue #230); under `client_cancelled` the input plus
    /// the forwarded prefix.
    Estimated,
}

/// One frozen turn, and the promise to settle it.
pub struct Turn {
    /// Taken by `settle`, or by `Drop` when the client goes away, so it settles exactly once.
    plan: Option<Plan>,
    /// The operation's heartbeat task while this turn streams (issue #601):
    /// kept on the turn so `Drop` aborts it — a client-hung-up turn's plan
    /// settles through `Drop` while the heartbeat would otherwise run on.
    heartbeat: Option<tokio::task::JoinHandle<()>>,
}

/// Everything a settlement needs, including the text the estimate is computed from.
struct Plan {
    tenants: Tenants,
    wallet: Arc<Wallet>,
    /// The watch row this hold was noted under, cleared once the turn settles: the sweeper only
    /// looks at rows, so a settled turn must leave none behind.
    db: Db,
    /// `req-<id>:hold`: the key the hold was taken under, which the settlement names.
    hold_key: String,
    /// The request id, as the description and the response header carry it.
    request: String,
    /// The organization whose ledger holds the freeze, as its ledger tenant id: billing
    /// events are filtered on it, so one organization's turns never reach another's
    /// dashboard.
    tenant_id: String,
    /// Where billing progress goes: the dashboard's live holds section.
    billing: broadcast::Sender<BillingEvent>,
    /// The registry the settlement counters record into: same one `/metrics` renders.
    metrics: Metrics,
    /// When the turn's hold was taken — the `turn_seconds` histogram's start,
    /// and the request-log row's `total_ms` base (issue #505).
    started: Instant,
    /// The first upstream byte's arrival — the request-log row's `ttft_ms`:
    /// `Some` once upstream answered its first chunk, `None` on a whole-body
    /// read or a refusal that never reached upstream (issue #505).
    first_byte: Option<Instant>,
    /// The selected gateway response status; absent if the handler was cancelled first.
    response_status: Option<StatusCode>,
    /// The channel that served the request, and the price version it was priced by. Both go into the
    /// settlement, so a bill says which version priced it and not only at what price. A failover
    /// swaps them for the route that answered (`Turn::reroute`, issue #168).
    channel: String,
    version: i64,
    /// The served name — what answered. A cross-model failover rewrites it via
    /// `reroute` (issue #500); the settlement records it as both `model` (the
    /// back-compat field) and `servedModel`.
    model: String,
    /// The name the caller asked for, fixed at construction (issue #500): the
    /// settlement's `requestedModel`, never rewritten by a failover. Equal to
    /// `model` until a cross-model failover serves under another name.
    requested_model: String,
    /// The upstream model the channel actually serves when `model` is an alias
    /// (issue #286): `Some` only for an aliased turn, and written into the v8
    /// settlement description as `upstreamModel` so a bill says both the name
    /// the caller asked for and the model that answered.
    upstream_model: Option<String>,
    price: Price,
    freeze: i64,
    /// The discount the organization qualified for when the turn started
    /// (issue #158): snapshotted like the price version, applied to the priced
    /// sum before the freeze cap, and written into the settlement description
    /// so the charge recomputes after the row has changed.
    discount_percent: Option<i64>,
    /// The key that took the hold: what the usage row records as its payer.
    key_id: uuid::Uuid,
    /// The spend mandate the turn's hold ran under (issue #262): the verified
    /// fields land on the usage row's `mandate_id`, and `{id, hash}` on the v7
    /// settlement description — so the bill proves which delegation authorized
    /// it. `None` for a turn admitted under the key alone.
    mandate: Option<PresentedMandate>,
    /// The caller's attribution on the turn, merged into the settled usage record.
    attribution: Attribution,
    /// The protocol adapter that reads this channel's usage reports.
    adapter: &'static dyn UsageAdapter,
    /// The input texts, for the estimate.
    texts: Vec<String>,
    /// The request's exact input count when the caller sent token arrays —
    /// an embeddings `input` of ids has no text to estimate over, so the
    /// estimate is the count itself (issue #170).
    counted_input: Option<i64>,
    /// What upstream said and what it emitted, for the estimate.
    frames: Frames,
    /// How many forwarded answer characters the last progress event covered: a new one
    /// goes out every [`PROGRESS_EVERY_CHARS`].
    progress_chars: usize,
    /// Set once upstream has ended and only the local write is left. A client that goes away then
    /// has not cut the turn short: the turn is billed as the finished turn it is.
    finished: bool,
    /// How many upstream calls the turn made under the one hold (issue #168):
    /// above 1 means it failed over between channels, or waited out a bounded
    /// `Retry-After` on a lone channel's 429. Written into the settlement
    /// description and the usage row.
    upstream_attempts: i64,
    /// The guardrail verdicts the turn's pipeline produced (issue #502):
    /// pre_call flags collected before the hold, post_call flags and a
    /// post_call block judged on the assembled answer — each lands in the v11
    /// settlement description's `guardrail` field.
    guardrails: Vec<oxsum_core::SettlementGuardrailOwned>,
    /// The policies a streamed turn's post_call judges the accumulated answer
    /// against at stream end (issue #502): the non-streamed path evaluates in
    /// `run`, but bytes already flow while a stream runs, so the verdict can
    /// only be recorded — the impls ride the plan to settle time. Empty on a
    /// turn no policy watches.
    response_guardrails: Vec<Arc<dyn oxsum_core::Guardrail>>,
    /// The organization the response's `ResponseContext` names — carried for
    /// the streamed post_call, which has no `run` scope left to read it from.
    organization_id: uuid::Uuid,
    /// The experiment a turn serves under (issue #509): the binding whose
    /// weighted pick chose this turn's model, recorded as `{id, variant}` on
    /// the v13 settlement description and `usage_details.experiment` so a
    /// report groups spend by variant. `None` on a turn no experiment served.
    experiment: Option<oxsum_core::ExperimentBinding>,
    /// The subscription quota this turn's hold drew on (issue #496): what the
    /// settlement settles against `subscription_draws` before the wallet's
    /// entry, and the `{subscriptionId, periodId, drawnMinor, chargedMinor}`
    /// the v9 description carries.
    subscription: oxsum_core::SubscriptionAdmission,
    /// The customer sale terms this turn priced under, when a sale book
    /// served it (issue #600, wired by #603): the resolved
    /// `SalePriceSnapshot`'s customer-facing price and discount replace the
    /// wholesale channel catalog's, and its digest is what the v14
    /// settlement's `sale` block commits. `None` on a wholesale-priced turn —
    /// the common case until a customer's schedule names the model.
    sale: Option<SalePricing>,
    /// Whether the wallet holds a pending reservation under `hold_key` (issues
    /// #602, #603): `false` on a fully entitlement-funded turn — the subscription
    /// draw covered the whole freeze, so no wallet hold was taken and the
    /// settlement writes the typed zero-cost receipt instead of a
    /// release-and-charge entry.
    wallet_held: bool,
    /// The turn's OTLP span (issue #224). Held, never entered: keeping the
    /// handle alive keeps the span open until the settlement task finishes,
    /// so its duration is the whole turn — relay plus ledger write — and
    /// `Span::record` lands the token counts once the charge is known.
    /// With no collector configured the handle costs a reference count.
    span: tracing::Span,
    /// The operation this turn serves (issue #601): the durable parent row's
    /// id and the lease owner this process holds it under. `None` when the
    /// operation write failed at admission — the turn still settles its hold
    /// exactly as before; the row is the recovery record, not the billing
    /// path.
    operation: Option<OperationContext>,
    /// The attempt row the winning upstream call wrote (issue #601): the row
    /// `Plan::write` completes with the usage the settle priced from. `None`
    /// until the attempt loop records one — and stays `None` when the
    /// operation never bound.
    winning_attempt: Option<uuid::Uuid>,
    provider_reported: bool,
    provider_stream: bool,
    provider_terminal: Option<&'static str>,
    observed: oxsum_core::usage_recovery::ObservedTextUsage,
}

/// What a turn carries from the operation layer into its settlement: the
/// row's id and the lease owner under which the settle CAS runs (issue #601).
#[derive(Clone)]
pub(crate) struct OperationContext {
    /// `request_operations.operation_id`.
    pub operation_id: uuid::Uuid,
    /// The instance id this process holds the lease under.
    pub lease_owner: String,
}

/// The customer sale terms a turn priced under (issue #600, wired by #603):
/// everything the settlement needs once admission resolved a
/// `SalePriceSnapshot` — the snapshot's own price and discount, so the turn
/// never reads the wholesale catalog or the org-level discount again, and
/// the digest the v14 `sale` block commits.
#[derive(Clone)]
pub(crate) struct SalePricing {
    /// `snapshot.terms.price.price()` — the customer-facing rate the freeze
    /// reserved and the settle itemizes under.
    pub price: Price,
    /// `snapshot.terms.discount_percent` — the sale book's own discount,
    /// replacing the org-level `pricing_discounts` figure a wholesale turn
    /// applies.
    pub discount_percent: i64,
    /// `sale_snapshot_hash` over the canonical snapshot — the digest T09's
    /// `sale_snapshot_digests` row recorded and the checkpoint signs.
    pub digest: String,
}

/// The SSE scanner: chunks in, usage and answer text out.
///
/// It knows nothing about money or wallets, which is what makes it testable on its own.
#[derive(Debug, Default)]
struct Frames {
    /// Bytes of the frame currently being assembled. A frame can be split across chunks.
    buffer: Vec<u8>,
    /// The answer text forwarded so far, for the estimate, capped at [`ESTIMATE_WINDOW`].
    output: String,
    /// Upstream's report, once a chunk carried a usable one.
    usage: Option<UsageRecord>,
}

impl Frames {
    /// Reads one chunk and reports whether it contained the stream's own terminator.
    /// `adapter` reads each frame in the channel's own protocol: its usage report,
    /// its answer text, and what counts as the end.
    fn observe(&mut self, chunk: &[u8], adapter: &dyn UsageAdapter) -> bool {
        self.buffer.extend_from_slice(chunk);
        let mut terminated = false;
        // SSE is line-delimited, so only whole lines are parsed and a partial line waits.
        // Lines are walked with a cursor rather than drained one at a time: draining
        // shifts the whole remainder left per line (quadratic on line-heavy chunks),
        // while the cursor only advances and the consumed prefix is dropped once.
        let mut consumed = 0;
        while let Some(relative) = self.buffer[consumed..]
            .iter()
            .position(|byte| *byte == b'\n')
        {
            let line_end = consumed + relative;
            // The slice excludes the '\n' itself, matching the old
            // `line[..line.len() - 1]`; a '\r' survives for `trim` below.
            let line = String::from_utf8_lossy(&self.buffer[consumed..line_end]).into_owned();
            consumed = line_end + 1;
            let Some(payload) = line.strip_prefix("data:") else {
                continue;
            };
            let payload = payload.trim();
            let Ok(value) = serde_json::from_str::<Value>(payload) else {
                // A non-JSON payload can still be the terminator — OpenAI's
                // `[DONE]` sentinel parses as nothing else.
                if adapter.ends_stream(payload) {
                    terminated = true;
                }
                continue;
            };
            if let Some(usage) = adapter.usage(&value) {
                // A protocol may report usage across several events — Anthropic's
                // `message_start` knows the input side, `message_delta` the output
                // side — so a later report folds into the running one rather than
                // replacing it.
                match self.usage.as_mut() {
                    Some(known) => known.merge_report(&usage),
                    None => self.usage = Some(usage),
                }
            }
            let text = adapter.answer_text(&value);
            self.push_text(&text);
            // The terminator check comes after the usage read on purpose: the
            // Responses wire's terminal `response.completed` event carries the
            // turn's usage (issue #495), and ending the stream must not drop
            // the report it arrived on.
            if adapter.ends_stream(payload) {
                terminated = true;
            }
        }
        // One shift for the whole consumed prefix, not one per line.
        self.buffer.drain(..consumed);
        terminated
    }

    /// Keeps answer text for the estimate, up to the window.
    fn push_text(&mut self, text: &str) {
        if text.is_empty() || self.output.len() + text.len() > ESTIMATE_WINDOW {
            return;
        }
        self.output.push_str(text);
    }
}

impl Turn {
    /// Starts a turn that has already been frozen, priced by the channel and version it started on.
    // Twenty arguments because a turn needs the whole settlement context; splitting the
    // constructor would just move the list somewhere else.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        db: Db,
        tenants: Tenants,
        wallet: Arc<Wallet>,
        request_id: &str,
        model: &str,
        upstream_model: Option<String>,
        serving: &Serving,
        freeze: i64,
        discount_percent: Option<i64>,
        texts: Vec<String>,
        tenant_id: &str,
        billing: broadcast::Sender<BillingEvent>,
        key_id: uuid::Uuid,
        attribution: Attribution,
        adapter: &'static dyn UsageAdapter,
        metrics: Metrics,
        span: tracing::Span,
        mandate: Option<PresentedMandate>,
        subscription: oxsum_core::SubscriptionAdmission,
        sale: Option<SalePricing>,
        wallet_held: bool,
        organization_id: uuid::Uuid,
        response_guardrails: Vec<Arc<dyn oxsum_core::Guardrail>>,
        operation: Option<OperationContext>,
    ) -> Self {
        Self {
            plan: Some(Plan {
                db,
                tenants,
                wallet,
                hold_key: format!("req-{request_id}:hold"),
                request: request_id.to_owned(),
                tenant_id: tenant_id.to_owned(),
                billing,
                metrics,
                started: Instant::now(),
                first_byte: None,
                response_status: None,
                channel: serving.channel.clone(),
                version: serving.version,
                model: model.to_owned(),
                requested_model: model.to_owned(),
                upstream_model,
                price: serving.price.clone(),
                freeze,
                discount_percent,
                key_id,
                mandate,
                subscription,
                sale,
                wallet_held,
                attribution,
                adapter,
                texts,
                counted_input: None,
                frames: Frames::default(),
                finished: false,
                progress_chars: 0,
                upstream_attempts: 1,
                guardrails: Vec::new(),
                response_guardrails,
                organization_id,
                experiment: None,
                span,
                operation,
                winning_attempt: None,
                provider_reported: false,
                provider_stream: false,
                provider_terminal: None,
                observed: Default::default(),
            }),
            heartbeat: None,
        }
    }

    /// Retain the gateway status before settlement or handing off an SSE body.
    pub fn note_response_status(&mut self, status: StatusCode) {
        if let Some(plan) = self.plan.as_mut() {
            plan.response_status = Some(status);
        }
    }

    /// Preserve the caller's public name across experiment selection and fallback.
    pub fn note_requested_model(&mut self, model: &str) {
        if let Some(plan) = self.plan.as_mut() {
            plan.requested_model = model.to_owned();
        }
    }

    /// Records the experiment this turn serves under (issue #509): the binding
    /// whose weighted pick chose the model, written as `{id, variant}` into the
    /// v13 settlement description and the usage row's `usage_details` so a
    /// report groups spend by variant.
    pub fn note_experiment(&mut self, experiment: oxsum_core::ExperimentBinding) {
        if let Some(plan) = self.plan.as_mut() {
            plan.experiment = Some(experiment);
        }
    }

    /// Switches the turn to the route that actually answered (issue #168): a
    /// failover settles under that channel's price and version, so the bill
    /// names the channel that served it, not the one the request started on.
    /// Called between the last failure and the first answered attempt, before
    /// any settlement. A cross-model failover also swaps the served *model*
    /// (issue #500): `plan.model` becomes the name that answered — the
    /// settlement's `servedModel` — while `requested_model` keeps the caller's
    /// ask, and `upstream_model` becomes the served model's own resolution.
    ///
    /// A sale-priced turn never reaches here across models — admission
    /// narrowed its chain to the model the snapshot resolved, so a reroute is
    /// always a same-model channel failover. The wholesale `price` still
    /// swaps: it tracks the *platform's* upstream cost under the channel that
    /// actually served — the customer charge reads `sale.price` instead
    /// (issue #603).
    pub fn reroute(&mut self, serving: &Serving, model: &str, upstream_model: Option<String>) {
        if let Some(plan) = self.plan.as_mut() {
            plan.channel = serving.channel.clone();
            plan.version = serving.version;
            plan.price = serving.price.clone();
            plan.model = model.to_owned();
            plan.upstream_model = upstream_model;
        }
    }

    /// How many upstream calls the turn made — recorded on the settlement
    /// Select the winning supplier's usage parser before consuming response bytes.
    pub(super) fn note_adapter(&mut self, adapter: &'static dyn UsageAdapter) {
        if let Some(plan) = self.plan.as_mut() {
            plan.adapter = adapter;
        }
    }

    /// description and the usage row.
    pub fn note_attempts(&mut self, attempts: i64) {
        if let Some(plan) = self.plan.as_mut() {
            plan.upstream_attempts = attempts;
        }
    }

    /// The attempt row this turn's operation recorded for the winning route
    /// (issue #601): `Plan::write` completes it with the usage the settle
    /// priced from, so the operation's child table answers "which call
    /// produced this bill".
    pub fn note_winning_attempt(&mut self, attempt_id: uuid::Uuid) {
        if let Some(plan) = self.plan.as_mut() {
            plan.winning_attempt = Some(attempt_id);
        }
    }

    /// The operation this turn serves, when admission wrote one — the relay
    /// reads the lease owner off it for the attempt rows it records.
    pub(crate) fn operation(&self) -> Option<&OperationContext> {
        self.plan.as_ref().and_then(|plan| plan.operation.as_ref())
    }

    /// The operation's heartbeat while this turn streams (issue #601): the
    /// lease stays alive so a long answer never reads as a crashed worker to
    /// the sweeper. Spawned by [`stream`], stopped by `settle_operation`'s
    /// terminal CAS or a lost lease — a `false` heartbeat is the loop's own
    /// exit — or aborted in `Drop`/`settle` when the plan is given up. A
    /// failed heartbeat is logged, never fatal: the turn's billing is the
    /// ledger's, not the row's.
    /// Select the admission-bound policy before dispatch; cancellation uses the same path.
    pub(crate) fn enable_provider_recovery(&mut self, stream: bool) {
        if let Some(plan) = self.plan.as_mut() {
            plan.provider_reported = true;
            plan.provider_stream = stream;
        }
        self.start_heartbeat();
    }
    /// Preserve only allowlisted raw usage evidence, never completion text.
    pub(crate) fn note_provider_evidence(&mut self, value: &Value) {
        if let Some(plan) = self.plan.as_mut() {
            plan.observed = oxsum_core::usage_recovery::ObservedTextUsage::parse(value);
        }
    }
    pub(crate) fn start_heartbeat(&mut self) {
        if self.heartbeat.is_some() {
            return;
        }
        let (Some(operation), Some(db)) = (
            self.operation().cloned(),
            self.plan.as_ref().map(|plan| plan.db.clone()),
        ) else {
            return;
        };
        self.heartbeat = Some(tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(HEARTBEAT_SECS));
            // The first tick is immediate — skip it: the lease was just bound.
            interval.tick().await;
            loop {
                interval.tick().await;
                match db
                    .heartbeat(
                        operation.operation_id,
                        &operation.lease_owner,
                        oxsum_core::LEASE_SECS,
                    )
                    .await
                {
                    Ok(true) => {}
                    // The lease is gone — settled, swept, or lost: stop.
                    Ok(false) => break,
                    Err(error) => {
                        tracing::warn!(%error, operation_id = %operation.operation_id,
                            "the operation heartbeat failed; the lease may lapse");
                    }
                }
            }
        }));
    }

    fn is_provider_stream(&self) -> bool {
        self.plan.as_ref().is_some_and(|plan| plan.provider_stream)
    }

    fn provider_terminal(&mut self, terminal: &'static str) {
        if let Some(plan) = self.plan.as_mut() {
            plan.provider_terminal = Some(terminal);
            plan.finished = terminal == "answered";
        }
    }

    async fn checkpoint_provider_stream(
        &mut self,
        observed: &oxsum_core::usage_recovery::ObservedTextUsage,
    ) -> Result<(), WalletError> {
        let plan = self
            .plan
            .as_mut()
            .ok_or_else(|| WalletError::Misconfigured("missing stream plan".into()))?;
        if plan.observed == *observed {
            return Ok(());
        }
        let operation = plan
            .operation
            .as_ref()
            .ok_or_else(|| WalletError::Misconfigured("missing stream operation".into()))?;
        // Retain the observation in Drop too if this future is cancelled mid-write.
        plan.observed = observed.clone();
        crate::baseline::record("checkpoint_begin", &plan.request, None);
        plan.db
            .checkpoint_recovery_observation(
                operation.operation_id,
                &operation.lease_owner,
                observed,
            )
            .await?;
        crate::baseline::record(
            if observed.input.is_some() || observed.output.is_some() {
                "usage_checkpoint"
            } else {
                "identity_checkpoint"
            },
            &plan.request,
            None,
        );
        Ok(())
    }

    /// Stamps upstream's own request id onto the winning attempt row — the
    /// chat completion's `id`, when the body carried one (issue #601).
    /// Best-effort and spawned: a missed stamp is a NULL column, not a failed
    /// turn.
    pub(crate) fn note_attempt_external(&self, external_id: String) {
        let Some(attempt_id) = self.plan.as_ref().and_then(|plan| plan.winning_attempt) else {
            return;
        };
        let Some(db) = self.plan.as_ref().map(|plan| plan.db.clone()) else {
            return;
        };
        tokio::spawn(async move {
            if let Err(error) = db.note_attempt_external(attempt_id, &external_id).await {
                tracing::warn!(%error, "stamping the attempt's external id failed");
            }
        });
    }

    /// Records a guardrail verdict the turn's pipeline produced (issue #502):
    /// a pre_call flag collected before the hold, or a post_call flag/block
    /// judged on the assembled answer. Each lands in the v11 settlement
    /// description's `guardrail` field — the audit trail a flag exists to
    /// leave, and the reason a blocked turn's refund reads on the bill.
    pub fn note_guardrail(&mut self, verdict: oxsum_core::SettlementGuardrailOwned) {
        if let Some(plan) = self.plan.as_mut() {
            plan.guardrails.push(verdict);
        }
    }

    /// The streamed post_call (issue #502): judges the accumulated answer
    /// against this turn's response policies once upstream has ended. Called
    /// at stream end, before `closing` — the bytes already reached the client,
    /// so a `Block` cannot un-send them: every verdict here lands in the
    /// settlement's `guardrail` field, a `blocked` one marked `streamed` so the
    /// bill says the answer flew before the policy could hold it.
    pub async fn evaluate_response_guardrails(&mut self) {
        let Some(plan) = self.plan.as_ref() else {
            return;
        };
        if plan.response_guardrails.is_empty() {
            return;
        }
        let output_text = plan.frames.output.clone();
        let ctx = oxsum_core::ResponseContext {
            organization_id: plan.organization_id,
            key_id: plan.key_id,
            model: &plan.model,
            channel: &plan.channel,
            output_text: &output_text,
            request_texts: &plan.texts,
            streamed: true,
        };
        let mut notes: Vec<oxsum_core::SettlementGuardrailOwned> = Vec::new();
        for policy in &plan.response_guardrails {
            match policy.evaluate_response(&ctx).await {
                oxsum_core::Verdict::Allow => {}
                oxsum_core::Verdict::Flag { policy, reason } => {
                    notes.push(oxsum_core::SettlementGuardrailOwned {
                        policy,
                        verdict: "flagged",
                        reason,
                        phase: "post_call",
                        streamed: true,
                    });
                }
                oxsum_core::Verdict::Block { policy, reason } => {
                    // A streamed block settles as a flag — the bytes are out —
                    // but the verdict's own word stays, marked `streamed` so
                    // the record is honest that the answer could not be held.
                    notes.push(oxsum_core::SettlementGuardrailOwned {
                        policy,
                        verdict: "blocked",
                        reason,
                        phase: "post_call",
                        streamed: true,
                    });
                }
            }
        }
        if let Some(plan) = self.plan.as_mut() {
            plan.guardrails.extend(notes);
        }
    }

    /// The frame that ends this protocol's stream when upstream ended without
    /// terminating it — `data: [DONE]` for OpenAI, `message_stop` for Anthropic.
    /// Read before `settle`, which gives the plan up.
    #[must_use]
    pub fn closing_frame(&self) -> &'static [u8] {
        self.plan
            .as_ref()
            .map_or(b"data: [DONE]\n\n", |plan| plan.adapter.closing_frame())
    }

    /// What this turn is charged for if upstream just ended: its usage, or an estimate.
    #[must_use]
    pub fn closing(&self) -> (SettlementKind, Charge) {
        match self
            .plan
            .as_ref()
            .and_then(|plan| plan.frames.usage.clone())
        {
            Some(usage) => (SettlementKind::Usage, Charge::Usage(Box::new(usage))),
            None => (SettlementKind::Estimated, Charge::Estimated),
        }
    }

    /// Adds text to the estimate window, for a body read whole rather than streamed.
    pub fn note_text(&mut self, text: &str) {
        if let Some(plan) = self.plan.as_mut() {
            plan.frames.push_text(text);
        }
    }

    fn note_stream_progress(&mut self) {
        let Some(plan) = self.plan.as_mut() else {
            return;
        };
        let output_chars = plan.frames.output.len();
        if output_chars >= plan.progress_chars + PROGRESS_EVERY_CHARS {
            plan.progress_chars = output_chars;
            let _ = plan.billing.send(BillingEvent::TurnProgress {
                key_id: plan.key_id,
                tenant_id: plan.tenant_id.clone(),
                request_id: plan.request.clone(),
                output_chars,
            });
        }
    }

    /// The exact input count a token-array request already carried — the
    /// estimate for a reportless turn prices it instead of the texts.
    pub fn note_input_count(&mut self, tokens: Option<i64>) {
        if let Some(plan) = self.plan.as_mut() {
            plan.counted_input = tokens;
        }
    }

    /// Records upstream's usage report from a body read whole. A streamed turn gets the same thing
    /// out of [`observe`](Self::observe), from the chunk that carries it.
    pub fn note_usage(&mut self, usage: UsageRecord) {
        if let Some(plan) = self.plan.as_mut() {
            plan.frames.usage = Some(usage);
        }
    }

    /// Reads one streamed chunk, reports whether it carried the stream's terminator,
    /// and publishes billing progress as the answer grows.
    ///
    /// Seeing the terminator marks the turn finished: upstream has said everything it will
    /// say, whether or not its socket has closed yet — a real upstream keeps the body open
    /// past `[DONE]`, and a client that hangs up on the terminator drops the generator while
    /// it is suspended at the yield, before [`note_upstream_end`](Self::note_upstream_end)
    /// could ever run (issue #178).
    pub fn observe(&mut self, chunk: &[u8]) -> bool {
        let Some(plan) = self.plan.as_mut() else {
            return false;
        };
        // The first upstream byte is the row's ttft — set once, on the chunk
        // that opens the stream (issue #505).
        if plan.first_byte.is_none() {
            plan.first_byte = Some(Instant::now());
        }
        let terminated = plan.frames.observe(chunk, plan.adapter);
        if terminated {
            plan.finished = true;
        }
        // Best-effort: a dashboard that is not listening misses a progress tick, and the
        // settlement at the end still carries the final charge.
        self.note_stream_progress();
        terminated
    }

    /// Notes that upstream has ended: the turn is finished, and only the local write is left. A
    /// client that goes away from here on has not cut the turn short, and `Drop` bills it as the
    /// finished turn it is.
    pub fn note_upstream_end(&mut self) {
        if let Some(plan) = self.plan.as_mut() {
            plan.finished = true;
        }
    }

    /// Writes the settlement for this turn. Called once; later calls do nothing.
    /// `reason` is why the turn refused or errored, when it did (issue #233):
    /// it rides the settlement description — under the hash — and the usage
    /// row's `failure_reason`, so the billing page shows the terminal cause
    /// instead of leaving it in server logs.
    ///
    /// The write runs in a task of its own and is awaited here, so that nothing can cancel a
    /// settlement that has begun. hyper drops this future — and the plan in it — when the client
    /// hangs up, which over a real socket happens while the entry is being appended; a cancelled
    /// append leaves the freeze reserved with nothing left to release it, and a retried write behind
    /// it waits on the transaction the abandoned one still holds. An OpenAI SDK client closes the
    /// connection the moment it reads the terminator, so this is the ordinary case, not an edge one.
    ///
    /// Return the confirmed durable operation outcome, distinguishing valid zero
    /// from pending, failed and unknown. A bounded read also reconciles a commit
    /// whose acknowledgement was lost; it never repeats an upstream request.
    pub async fn settle(
        &mut self,
        kind: SettlementKind,
        charge: Charge,
        reason: Option<&str>,
    ) -> super::settlement::Outcome {
        let Some(mut plan) = self.plan.take() else {
            return super::settlement::Outcome::Unknown;
        };
        let db = plan.db.clone();
        let organization_id = plan.organization_id;
        let operation_id = plan
            .operation
            .as_ref()
            .map(|operation| operation.operation_id);
        // The turn is settling: the heartbeat's lease-extension is over —
        // `settle_operation` going terminal would stop it on the next tick
        // anyway, but the abort is the immediate, explicit stop (issue #601).
        if let Some(heartbeat) = self.heartbeat.take() {
            heartbeat.abort();
        }
        let request = plan.request.clone();
        let reason = reason.map(str::to_owned);
        match tokio::spawn(async move { plan.write(kind, charge, reason).await }).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => {
                tracing::error!(%error, %request, "settling a gateway turn failed");
            }
            Err(error) => {
                tracing::error!(%error, %request, "the settlement task did not finish");
            }
        }
        super::settlement::confirm(&db, organization_id, operation_id).await
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        // The heartbeat does not outlive the turn: `settle` aborts it on the
        // explicit path, and `Drop` aborts it on the hung-up one — a dropped
        // turn's plan still settles, but its lease stops beating here.
        if let Some(heartbeat) = self.heartbeat.take() {
            heartbeat.abort();
        }
        let Some(mut plan) = self.plan.take() else {
            return;
        };
        // Reaching here means the stream was dropped before it settled: the client disconnected, or
        // the process is shutting down. The upstream call went with this struct, and what was
        // forwarded before that is what the user received. The one case that is not a cut-short turn
        // is a client that goes away after upstream has already ended — the mainstream OpenAI SDK
        // does exactly that, closing the moment it reads the terminator — and that turn is billed as
        // the finished turn it is, with upstream's own counts when it reported them.
        let usage = plan.frames.usage.take().map(Box::new);
        let (kind, charge) = if plan.finished {
            match usage {
                Some(usage) => (SettlementKind::Usage, Charge::Usage(usage)),
                None => (SettlementKind::Estimated, Charge::Estimated),
            }
        } else {
            // Upstream's counts when it already reported them, and an estimate of what was forwarded
            // otherwise: the kind says the client left, and it should still not pay for an estimate
            // when upstream had already counted the turn.
            let charge = match usage {
                Some(usage) => Charge::Usage(usage),
                None => Charge::Estimated,
            };
            (SettlementKind::ClientCancelled, charge)
        };
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            tracing::error!(request = %plan.request, "no runtime to settle a cancelled turn");
            return;
        };
        handle.spawn(async move {
            if let Err(error) = plan.write(kind, charge, None).await {
                tracing::error!(%error, request = %plan.request, "settling a turn dropped mid-flight failed");
            }
        });
    }
}

impl Plan {
    /// Charges the turn and writes the settlement entry, answering the settled charge.
    async fn write(
        &mut self,
        kind: SettlementKind,
        charge: Charge,
        reason: Option<String>,
    ) -> Result<Option<i64>, WalletError> {
        crate::baseline::record("settlement_begin", &self.request, None);
        if self.provider_reported {
            let operation = self.operation.as_ref().ok_or_else(|| {
                WalletError::Misconfigured("provider policy has no operation".into())
            })?;
            let terminal = if let Some(terminal) = self.provider_terminal {
                terminal
            } else if matches!(charge, Charge::Nothing) && self.observed.eligible {
                "withheld"
            } else if kind == SettlementKind::ClientCancelled {
                "cancelled"
            } else if self.finished && self.observed.eligible {
                "answered"
            } else {
                "upstream_error"
            };
            self.db
                .observe_recovery_terminal(
                    operation.operation_id,
                    &operation.lease_owner,
                    terminal,
                    &self.observed,
                    &self.guardrails,
                )
                .await?;
            crate::baseline::record(
                if self.provider_stream {
                    "terminal_checkpoint"
                } else {
                    "usage_checkpoint"
                },
                &self.request,
                None,
            );
            let charged = crate::usage_recovery::recover_one(
                &self.db,
                &self.tenants,
                operation.operation_id,
                None,
            )
            .await?;
            if let Some(charged) = charged {
                crate::baseline::record("settled", &self.request, None);
                let terminal = self
                    .db
                    .operation(self.organization_id, operation.operation_id)
                    .await?;
                let kind = terminal
                    .and_then(|o| o.outcome_kind)
                    .and_then(|s| serde_json::from_value::<SettlementKind>(Value::String(s)).ok())
                    .unwrap_or(SettlementKind::Usage);
                crate::metrics::settled(
                    &self.metrics,
                    kind,
                    charged,
                    self.observed.input.unwrap_or(0),
                    self.observed.output.unwrap_or(0),
                    self.started.elapsed().as_secs_f64(),
                );
                let _ = self.billing.send(BillingEvent::TurnSettled {
                    key_id: self.key_id,
                    tenant_id: self.tenant_id.clone(),
                    request_id: self.request.clone(),
                    charged_minor: charged,
                    kind,
                    input_tokens: self.observed.input.unwrap_or(0),
                    output_tokens: self.observed.output.unwrap_or(0),
                });
            }
            return Ok(charged);
        }
        // Complete reason bytes survive in the usage transaction. The canonical
        // encoder uses an explicit commitment when inline JSON would be large.
        // A cache hit's provenance: the source entry id has to outlive the
        // match that produces `usage` — the `SettlementCache` below borrows
        // it — so it is named here, on the plan's own stack frame. The flag
        // also decides the cost basis (issue #604): a cache reuse made no
        // upstream call, a local estimate priced no upstream report.
        let charge_cached = matches!(charge, Charge::Cached { .. });
        let charge_estimated = matches!(charge, Charge::Estimated);
        let cache_source_id = match &charge {
            Charge::Cached {
                source_entry_id, ..
            } => Some(*source_entry_id),
            _ => None,
        };
        // Whether the charge carried something worth recording on the winning
        // attempt (issue #601). Explicit refunds retain provider usage separately
        // below, while the customer receipt records zero-priced usage. Lift
        // the flag before `charge` is consumed below.
        let answered = !matches!(charge, Charge::Nothing);
        // A withheld whole answer still incurred a provider call. Keep its
        // actual report separate from the customer's explicit zero-charge usage.
        let refunded_response = !answered && kind == SettlementKind::Usage;
        let refunded_provider_usage = refunded_response
            .then(|| self.frames.usage.clone())
            .flatten();
        let (mut usage, counts) = match charge {
            Charge::Nothing => (UsageRecord::tokens(0, 0)?, CountsProvenance::None),
            Charge::Usage(usage) => {
                let counts = CountsProvenance::Provider {
                    input: usage.input_tokens,
                    output: usage.output_tokens,
                };
                (*usage, counts)
            }
            Charge::Cached { mut usage, .. } => {
                // The whole input is a cached read: the answer was produced
                // once and is being re-served, so the input side prices at
                // the cache-read rate — or folds into the input rate when the
                // price book has none, which is the honest "no cache
                // discount" the same rule gives a provider cache hit.
                usage.cached_tokens = usage.input_tokens;
                let counts = CountsProvenance::Provider {
                    input: usage.input_tokens,
                    output: usage.output_tokens,
                };
                (*usage, counts)
            }
            Charge::Estimated => {
                // A token-array request's input is counted, not estimated; the
                // count stands in for the text bound (issue #170).
                let input = match self.counted_input {
                    Some(count) => count,
                    None => {
                        let texts: Vec<&str> = self.texts.iter().map(String::as_str).collect();
                        estimate_tokens(&texts)
                    }
                };
                // The degraded policy (issue #230): a turn that ends with no
                // usage report bills only the side it can count — the
                // locally-estimated input. Output was forwarded but cannot be
                // counted, and billing it would charge for tokens nobody
                // counted; an undercount is the platform's cost, an overcount
                // the user's (product.md). `local_output` stays uncounted:
                // NULL, not zero.
                //
                // A client-cancelled turn is the other doctrine, not this
                // one: it pays what was delivered, and the forwarded prefix
                // is countable text, so its estimate stands on both sides.
                if kind == SettlementKind::ClientCancelled {
                    let output = estimate_tokens(&[self.frames.output.as_str()]);
                    (
                        UsageRecord::tokens(input, output)?,
                        CountsProvenance::Local {
                            input,
                            output: Some(output),
                        },
                    )
                } else {
                    (
                        UsageRecord::tokens(input, 0)?,
                        CountsProvenance::Local {
                            input,
                            output: None,
                        },
                    )
                }
            }
        };
        // The estimate's own paper trail: how the counts were produced lives
        // beside them, so a reconciler sees method and scope without
        // re-deriving it from `kind` (issue #230). Merged, not replaced — an
        // adapter that did report extras keeps them.
        if let CountsProvenance::Local { input, output } = counts {
            let estimation = serde_json::json!({
                "method": if self.counted_input.is_some() {
                    "token-array-count"
                } else {
                    "tiktoken-o200k"
                },
                "scope": if output.is_some() {
                    "forwarded-prefix"
                } else {
                    "input-only"
                },
                "reason": "missing-usage-report",
                "inputTokens": input,
                "outputTokens": output,
            });
            let details = usage
                .usage_details
                .get_or_insert_with(|| serde_json::json!({}));
            if let Some(map) = details.as_object_mut() {
                map.insert("estimation".to_owned(), estimation);
            }
        }
        // A hit's own paper trail, in the same escape hatch: the usage row
        // names the ledger entry the answer was produced under, so the admin
        // surface can tell a re-served answer from a fresh one without
        // re-parsing the settlement description (issue #497).
        if let Some(source_entry_id) = cache_source_id {
            let details = usage
                .usage_details
                .get_or_insert_with(|| serde_json::json!({}));
            if let Some(map) = details.as_object_mut() {
                map.insert(
                    "cache".to_owned(),
                    serde_json::json!({
                        "sourceEntryId": source_entry_id,
                        "similarity": 1.0,
                        "cachedAnswer": true,
                    }),
                );
            }
        }
        // The experiment's paper trail on the usage row, in the same escape
        // hatch the cache hit uses (issue #509): `usage_details.experiment`
        // carries `{id, variant}` so a results read can group spend by variant
        // without re-parsing the settlement description.
        if let Some(binding) = &self.experiment {
            let details = usage
                .usage_details
                .get_or_insert_with(|| serde_json::json!({}));
            if let Some(map) = details.as_object_mut() {
                map.insert(
                    "experiment".to_owned(),
                    serde_json::json!({
                        "id": binding.experiment_id,
                        "variant": binding.variant,
                    }),
                );
            }
        }
        // The turn's OTLP span gets the counts the charge was priced from —
        // upstream's own report or the local estimate — at the one place every
        // settlement path passes through, plus the turn's wall time (the span's
        // own start is at request parse, so elapsed here is admission + relay;
        // issue #224).
        self.span
            .record("gen_ai.usage.input_tokens", usage.input_tokens);
        self.span
            .record("gen_ai.usage.output_tokens", usage.output_tokens);
        // The caller's attribution rides whatever the turn was charged for: it is
        // request-scoped, not upstream-reported.
        usage.end_user = self.attribution.end_user.clone();
        usage.tags = self.attribution.tags.clone();
        usage.service_tier = self.attribution.service_tier.clone();
        oxsum_core::retain_reason_evidence(&mut usage, &self.guardrails, reason.as_deref());
        // The user never pays more than the freeze: that is the gateway's promise (product.md). A
        // usage report above it is charged at the freeze and recorded as `capped`, an anomaly for
        // the admin page rather than a silent loss. Explicit `Nothing` also
        // refunds flat fees. Successful zero-token usage remains billable.
        let upstream_billable = !matches!(
            kind,
            SettlementKind::UpstreamError | SettlementKind::UpstreamUnreachable
        );
        let billable = answered && upstream_billable;
        // The rate the turn prices under: the resolved sale terms' own price
        // when a sale book served the admission (issue #603), the wholesale
        // channel catalog otherwise. The snapshot's price is complete — it
        // replaces the catalog's, not layers onto it.
        let pricing = self.sale.as_ref().map_or(&self.price, |s| &s.price);
        let itemized = pricing.itemize(&usage, billable)?;
        // The discount the turn applies: the sale book's own percent when it
        // priced the turn — the snapshot's terms are the customer's whole
        // deal, so the org-level `pricing_discounts` figure does not stack on
        // top — else the single most favorable org discount (issue #158).
        // Applied after the gross lines — never stacked — and the freeze
        // stays the undiscounted bound: `cost.min(freeze)` below holds.
        let discount = self.sale.as_ref().map_or(self.discount_percent, |s| {
            (s.discount_percent > 0).then_some(s.discount_percent)
        });
        let cost = match discount {
            Some(percent) => itemized.discounted_minor(percent)?,
            None => itemized.total_minor()?,
        };
        // Fail closed on what the price book cannot cover: a usage report naming a
        // dimension outside every price set settles for the computable part and is
        // recorded `unpriced` — the anomaly the admin page reviews — never billed at
        // zero or folded into a rate the dimension does not belong to (issue #110).
        let unpriced = pricing.unpriced_dimensions(&usage);
        let (kind, charged) = if !unpriced.is_empty() {
            tracing::error!(request = %self.request, model = %self.model, ?unpriced,
                "upstream's usage carried dimensions the price book cannot bill");
            (SettlementKind::Unpriced, cost.min(self.freeze))
        } else if cost > self.freeze {
            (SettlementKind::Capped, self.freeze)
        } else {
            (kind, cost)
        };
        // The subscription's share of the charge: `min(charged, drawn_minor)`
        // settles against the draw inside the settlement transaction below,
        // the released part returning to the period's counter. The description
        // carries which subscription period paid, so the bill proves the
        // entitlement the same way it proves the figure (issue #496). A turn
        // that drew nothing — no binding, or an exhausted quota — carries no
        // `subscription` field at all, never a zero-draw marker.
        let subscription_charge = self.subscription.drawn_minor.min(charged);
        let subscription_ref =
            (self.subscription.drawn_minor > 0).then_some(oxsum_core::SettlementSubscription {
                subscription_id: &self.subscription.subscription_id,
                period_id: &self.subscription.period_id,
                drawn_minor: self.subscription.drawn_minor,
                charged_minor: subscription_charge,
            });
        // The guardrail verdicts serialize through their borrowed view — the
        // owned notes live on the plan, the description reads them as references.
        let guardrail_notes: Vec<oxsum_core::SettlementGuardrail<'_>> =
            self.guardrails.iter().map(|note| note.borrowed()).collect();
        let settlement = Settlement {
            request: &self.request,
            channel: &self.channel,
            model: &self.model,
            // The asked-for name and the name that answered: equal until a
            // cross-model failover rewrote `model` (issue #500).
            requested_model: &self.requested_model,
            served_model: &self.model,
            upstream_model: self.upstream_model.as_deref(),
            price_version: self.version,
            kind,
            usage: &usage,
            lines: &itemized.lines,
            matched_rule: itemized.matched_rule.as_ref(),
            discount_percent: discount,
            charged,
            freeze: self.freeze,
            upstream_attempts: self.upstream_attempts,
            mandate: self.mandate.as_ref().map(|m| SettlementMandate {
                id: &m.verified.mandate_id,
                hash: &m.verified.hash,
            }),
            subscription: subscription_ref,
            cache: cache_source_id
                .as_ref()
                .map(|source_entry_id| oxsum_core::SettlementCache {
                    source_entry_id,
                    // Exact-digest hits are the only kind this build serves, so
                    // the score is honest at 1.0 — a similarity-search version
                    // writes the real figure, never a threshold it borrowed.
                    similarity: 1.0,
                }),
            guardrail: guardrail_notes,
            reason: reason.as_deref(),
            experiment: self
                .experiment
                .as_ref()
                .map(|binding| oxsum_core::SettlementExperiment {
                    id: &binding.experiment_id,
                    variant: &binding.variant,
                }),
            // The sale terms the turn priced under (issue #600, wired by
            // #603): the resolved snapshot's digest — inside the hash, so the
            // bill proves which customer terms the charge computed from.
            // `None` on a wholesale-catalog turn.
            sale: self
                .sale
                .as_ref()
                .map(|s| oxsum_core::SettlementSale { digest: &s.digest }),
        };
        let description = settlement.description()?;
        oxsum_core::validate_gateway_description(&description)?;
        // The wallet settles only its own share: the hold took `freeze -
        // drawn_minor`, so settling the full `charged` would exceed the
        // reservation. The description still carries the full figure — the
        // bill owes the caller the turn's whole price, and the
        // `subscription` block names what the entitlement paid instead
        // (issue #496).
        let wallet_charge = charged - subscription_charge;
        // The settle is one transaction (issue #602, D05): the subscription
        // draw's consumption, the ledger entry — the release-and-charge for a
        // held turn, the typed zero-cost receipt for a fully-funded one — the
        // winning attempt's usage, the operation's terminal row, the usage
        // record and the watch-row clear all commit or roll back together. A
        // crash mid-settle can no longer leave money moved without the
        // operation that explains it, nor an operation closed over a charge
        // the ledger never took.
        let actor = self.key_id.as_simple().to_string();
        let correlation = self
            .mandate
            .as_ref()
            .map(|m| m.verified.mandate_id.as_simple().to_string());
        let operation_state = match kind {
            SettlementKind::Usage
            | SettlementKind::Estimated
            | SettlementKind::Capped
            | SettlementKind::Unpriced => oxsum_core::OperationState::Succeeded,
            SettlementKind::ClientCancelled => oxsum_core::OperationState::Cancelled,
            SettlementKind::UpstreamError
            | SettlementKind::UpstreamUnreachable
            | SettlementKind::Swept
            | SettlementKind::Released
            | SettlementKind::Refused => oxsum_core::OperationState::Failed,
        };
        // The operation's outcome names cache reuse apart from a fresh serve
        // (issue #604): the usage row's `kind` stays the settlement's honest
        // `usage`, but the operation's `outcome_kind` is `cache_hit` when the
        // answer came off the semantic cache — so a cost read never confuses a
        // re-served answer with one a fresh upstream attempt produced.
        let operation_outcome_kind = if charge_cached {
            "cache_hit"
        } else {
            kind.as_str()
        };
        // The platform's own cost for the same usage, under the set the turn
        // priced with — `None` when it carries no `upstream` block, which is
        // untracked rather than free (issue #112). Bound to a variable so the
        // cost basis below reads the same figure the row records.
        let refunded_cache = refunded_response && self.upstream_attempts == 0;
        let provider_usage = if refunded_response {
            refunded_provider_usage.as_ref()
        } else {
            Some(&usage)
        };
        // A customer refund cannot erase provider exposure. Price the actual
        // retained report, or mark missing counts untracked; a refused cache
        // reuse made no new provider attempt and has zero new provider cost.
        let upstream_cost_minor = if refunded_cache {
            Some(0)
        } else {
            provider_usage.and_then(|usage| {
                self.price
                    .upstream_cost(usage, upstream_billable)
                    .unwrap_or_else(|error| {
                        tracing::error!(%error, request = %self.request,
                    "pricing upstream's cost failed; the row records untracked");
                        None
                    })
            })
        };
        // How the platform's cost figure was derived (issue #604): a cache hit
        // made no upstream call, a local estimate priced no report, a NULL
        // figure is untracked, and anything else is a real attempt's priced
        // cost — including a failed-but-billed one, which records its cost
        // rather than fabricating a zero.
        let cost_basis = if charge_cached || refunded_cache {
            oxsum_core::CostBasis::CacheReuse
        } else if charge_estimated {
            oxsum_core::CostBasis::Estimate
        } else {
            match upstream_cost_minor {
                Some(_) => oxsum_core::CostBasis::RealAttempt,
                None => oxsum_core::CostBasis::Missing,
            }
        };
        // The turn's usage row rides inside the settlement transaction it
        // describes: `ON CONFLICT (request_id)` keeps a raced replay a no-op.
        let usage_row = UsageRow {
            request_id: self.request.clone(),
            tenant_id: self.tenant_id.clone(),
            key_id: Some(self.key_id),
            mandate_id: self.mandate.as_ref().map(|m| m.verified.mandate_id),
            model: self.model.clone(),
            channel: self.channel.clone(),
            price_version: self.version,
            kind,
            entry_id: *self
                .wallet
                .event_id_for(&settlement_key_for(&self.hold_key))
                .as_uuid(),
            usage: usage.clone(),
            status: kind.status().to_owned(),
            failure_reason: reason.clone(),
            counts,
            charged_minor: charged,
            freeze_minor: self.freeze,
            upstream_cost_minor,
            cost_basis,
            upstream_attempts: self.upstream_attempts,
        };
        let usage_json = if refunded_response {
            refunded_provider_usage.as_ref()
        } else {
            answered.then_some(&usage)
        }
        .and_then(|usage| serde_json::to_value(usage).ok());
        // What the settlement transaction answered: the ledger write's
        // outcome, or the operation CAS that lost — the arms below read it.
        enum Outcome {
            /// The whole settle committed.
            Settled,
            /// The ledger's idempotency refused — the sweeper's settle or a
            /// raced copy of this one landed first. Its record stands; this
            /// turn writes nothing of its own.
            Replay,
        }
        let outcome: Result<Outcome, WalletError> = async {
            let mut tx = self.wallet.begin_key_settlement(self.key_id).await?;
            // The subscription draw settles first: its consumption and the
            // released share's return ride the same commit as the charge.
            if self.subscription.drawn_minor > 0 {
                self.db
                    .settle_subscription_draw_in(&mut tx, &self.hold_key, subscription_charge)
                    .await?;
            }
            // The ledger effect. A turn with a wallet hold settles it — the
            // release plus the charge; a fully entitlement-funded turn writes
            // the typed zero-cost receipt instead — the turn is recorded, the
            // usage is proven, and no money ever moved (issue #602).
            let outcome = if self.wallet_held {
                self.wallet
                    .settle_in(
                        &mut tx,
                        &self.hold_key,
                        &description,
                        wallet_charge,
                        crate::today(),
                    )
                    .await
            } else {
                self.wallet
                    .usage_receipt_in(
                        &mut tx,
                        &self.hold_key,
                        &description,
                        Some(&actor),
                        correlation.as_deref(),
                        crate::today(),
                    )
                    .await
            };
            if let Err(error) = outcome {
                let replay = matches!(
                    error,
                    WalletError::Conflict(_) | WalletError::HoldNotFound(_)
                );
                tx.rollback().await?;
                return if replay {
                    Ok(Outcome::Replay)
                } else {
                    Err(error)
                };
            }
            // The winning attempt's usage and terminal operation share this
            // financial transaction. Losing settlement ownership must roll back
            // every effect; the caller then confirms the durable winner.
            if let Some(operation) = &self.operation {
                if let Some(attempt_id) = self.winning_attempt {
                    self.db
                        .complete_attempt_in(
                            &mut tx,
                            attempt_id,
                            oxsum_core::AttemptStatus::Answered,
                            usage_json.as_ref(),
                            reason.as_deref(),
                        )
                        .await?;
                }
                match self
                    .db
                    .settle_operation_in(
                        &mut tx,
                        operation.operation_id,
                        &operation.lease_owner,
                        operation_state,
                        charged,
                        operation_outcome_kind,
                    )
                    .await?
                {
                    oxsum_core::OperationSettle::Settled => {}
                    oxsum_core::OperationSettle::AlreadySettled
                    | oxsum_core::OperationSettle::LeaseLost => {
                        return Err(WalletError::Conflict(
                            "operation settlement ownership changed".into(),
                        ));
                    }
                }
            }
            // The post-settle balance feeds `balance.low`, read on the
            // transaction's own connection so it already counts the
            // uncommitted settlement.
            let available = self.wallet.available_in(tx.connection()).await.ok();
            self.db
                .record_usage_in(&mut tx, &usage_row, available)
                .await?;
            self.db.clear_open_hold_in(&mut tx, &self.hold_key).await?;
            tx.commit().await?;
            Ok(Outcome::Settled)
        }
        .await;
        // The ledger write is the turn's last phase boundary: hold-taken → this
        // event is the relay, this → span end is the settlement write itself
        // (issue #224). The event lands whether or not the write succeeded —
        // a failed settle is exactly the turn a trace exists to explain.
        self.span.in_scope(|| {
            tracing::info!(
                settlement.kind = ?kind,
                oxsum.charged_minor = charged,
                "settle written"
            );
        });
        let settled = match &outcome {
            Ok(Outcome::Settled) => true,
            Ok(Outcome::Replay) => {
                // The race the derived settlement key decides: the sweeper's
                // settle or a raced copy of this turn's landed first, and its
                // record stands — there is nothing left to watch, and this
                // turn must not write a second usage row or operation close.
                if let Err(error) = self.db.clear_open_hold(&self.hold_key).await {
                    tracing::error!(%error, request = %self.request,
                        "clearing the settled hold's watch row failed");
                }
                false
            }
            Err(error) => {
                tracing::error!(%error, request = %self.request,
                    "the settlement transaction rolled back; the sweeper owns the hold now");
                false
            }
        };
        if settled {
            crate::baseline::record("settled", &self.request, None);
            // Await the operational log after financial commit so a dispute
            // lookup can see it immediately. A logging error is best-effort.
            let log_row = oxsum_core::RequestLogRow {
                request_id: self.request.clone(),
                tenant_id: self.tenant_id.clone(),
                organization_id: self.organization_id,
                entry_id: Some(
                    *self
                        .wallet
                        .event_id_for(&settlement_key_for(&self.hold_key))
                        .as_uuid(),
                ),
                key_id: Some(self.key_id),
                model_requested: self.requested_model.clone(),
                model_served: self.model.clone(),
                channel: self.channel.clone(),
                admission_outcome: "admitted".to_owned(),
                status: kind.status().to_owned(),
                ttft_ms: self
                    .first_byte
                    .map(|at| at.duration_since(self.started).as_millis() as i64),
                total_ms: Some(self.started.elapsed().as_millis() as i64),
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cached_tokens: usage.cached_tokens,
                charge_minor: charged,
                upstream_attempts: self.upstream_attempts,
                error_kind: if kind == SettlementKind::Usage {
                    None
                } else {
                    Some(kind.as_str().to_owned())
                },
                http_status: self
                    .response_status
                    .map(|status| i64::from(status.as_u16())),
                created_at: time::OffsetDateTime::now_utc(),
            };
            let log_start = Instant::now();
            let result = self.db.record_request_log(&log_row).await;
            tracing::debug!(target: "oxsum_gateway_timing", request = %self.request,
                log_write_us = log_start.elapsed().as_micros() as u64, written = result.is_ok(), "request_log");
            if let Err(error) = result {
                tracing::warn!(%error, request = %self.request,
                    "the settled turn's request-log row did not write");
            }
        }
        // The settlement counters record here, at the one place every kind of settle
        // passes through — including the Drop path a hung-up client triggers.
        crate::metrics::settled(
            &self.metrics,
            kind,
            charged,
            usage.input_tokens,
            usage.output_tokens,
            self.started.elapsed().as_secs_f64(),
        );
        // The turn is over however the write went: the dashboard stops showing it live.
        // Best-effort, like the progress ticks — the ledger, not this event, is the bill.
        let _ = self.billing.send(BillingEvent::TurnSettled {
            key_id: self.key_id,
            tenant_id: self.tenant_id.clone(),
            request_id: self.request.clone(),
            charged_minor: charged,
            kind,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
        });
        match outcome {
            Ok(Outcome::Settled) => Ok(Some(charged)),
            Ok(Outcome::Replay) => Err(WalletError::Conflict("hold already settled".into())),
            Err(error) => Err(error),
        }
    }
}

/// How often a streaming turn heartbeats its operation lease (issue #601):
/// a quarter of the lease itself, so one missed tick never lapses it.
const HEARTBEAT_SECS: u64 = 15;

/// Translate output when requested while metering only original supplier events.
pub(super) fn stream_with_bridge(
    mut turn: Turn,
    mut upstream: reqwest::Response,
    bridge_model: Option<String>,
) -> impl Stream<Item = Result<Frame<Bytes>, std::io::Error>> + Send + 'static {
    // The heartbeat starts with the stream and runs until the settle CAS ends
    // it — `heartbeat` returns `false` on a terminal or lost lease, which is
    // the loop's own exit, and `Drop` aborts it for the client-hung-up case.
    turn.start_heartbeat();
    async_stream::stream! {
        if turn.is_provider_stream() {
            use futures_util::StreamExt as _;
            let strict = reported_stream(turn, upstream);
            tokio::pin!(strict);
            while let Some(frame) = strict.next().await { yield frame; }
            return;
        }
        let Some(adapter) = turn.plan.as_ref().map(|plan| plan.adapter) else { return; };
        let mut bridge = bridge_model.as_deref().map(super::chat_bridge::Stream::new);
        let mut events = super::success_tail::Events::default();
        let mut tail = super::success_tail::Tail::default();
        let mut terminated = false;
        let mut failure = None;
        'read: loop {
            match upstream.chunk().await {
                Ok(Some(chunk)) => {
                    let mut remaining = chunk.as_ref();
                    while !remaining.is_empty() {
                        let event = match events.next(&mut remaining) {
                            Ok(Some(event)) => event,
                            Ok(None) => continue,
                            Err(reason) => { failure = Some(reason); break 'read; }
                        };
                        let success = super::success_tail::success(&event, adapter);
                        let output = if let Some(bridge) = bridge.as_mut() {
                            match bridge.event(&event) {
                                Ok(output) => output,
                                Err(reason) => { failure = Some(reason); break 'read; }
                            }
                        } else { event.clone() };
                        if bridge.is_some() {
                            let payload = String::from_utf8_lossy(&event).lines()
                                .filter_map(|line| line.strip_prefix("data:").map(str::trim))
                                .collect::<Vec<_>>().join("\n");
                            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&payload) {
                                terminated |= turn.observe(format!("data: {value}\n\n").as_bytes());
                                if let Some(id) = value.pointer("/message/id").and_then(serde_json::Value::as_str) {
                                    turn.note_attempt_external(id.to_owned());
                                }
                            }
                        } else {
                            terminated |= turn.observe(&event);
                        }
                        match tail.forward(&output, success) {
                            Ok(true) if !output.is_empty() => yield Ok(Frame::data(output)),
                            Ok(true) => {},
                            Ok(false) => {},
                            Err(reason) => { failure = Some(reason); break 'read; }
                        }
                        // A final protocol marker carries all required evidence.
                        // Gemini has no final sentinel and continues through EOF.
                        if terminated && !adapter.closing_frame().is_empty() { break 'read; }
                    }
                }
                Ok(None) => {
                    if events.incomplete() { failure = Some("stream_incomplete"); }
                    break;
                }
                Err(error) => { failure = Some(stream_failure(&error)); break; }
            }
        }
        drop(upstream);
        if bridge.as_ref().is_some_and(|bridge| !bridge.complete()) && failure.is_none() {
            failure = Some("anthropic_stream_incomplete");
        }
        if failure.is_none() { turn.note_upstream_end(); }
        turn.evaluate_response_guardrails().await;
        let closing_frame = turn.closing_frame();
        let (kind, charge) = turn.closing();
        let outcome = turn.settle(kind, charge, failure).await;
        if let Some(reason) = failure {
            yield Ok(Frame::data(stream_error(reason)));
        } else if outcome.is_success() {
            let terminal = tail.release();
            if !terminal.is_empty() { yield Ok(Frame::data(terminal)); }
            if !terminated && !closing_frame.is_empty() {
                yield Ok(Frame::data(Bytes::from_static(closing_frame)));
            }
        } else {
            yield Ok(Frame::data(stream_error("SETTLEMENT_UNCONFIRMED")));
        }
        if let Some(trailers) = charge_trailers(outcome.charge()) {
            yield Ok(Frame::trailers(trailers));
        }
    }
}

/// Strict stream transport: validate and retain evidence before exposing each event.
fn reported_stream(
    mut turn: Turn,
    mut upstream: reqwest::Response,
) -> impl Stream<Item = Result<Frame<Bytes>, std::io::Error>> + Send + 'static {
    async_stream::stream! {
        let mut decoder = super::reported_stream::Decoder::default();
        let mut tail = super::success_tail::Tail::default();
        let failure;
        'read: loop {
            match upstream.chunk().await {
                Ok(Some(chunk)) => {
                    if let Some(plan) = turn.plan.as_mut() {
                        plan.first_byte.get_or_insert_with(Instant::now);
                    }
                    let mut remaining = chunk.as_ref();
                    while !remaining.is_empty() {
                        let event = match decoder.next(&mut remaining) {
                            Ok(Some(event)) => event,
                            Ok(None) => continue,
                            Err(reason) => {
                                decoder.invalidate(reason);
                                turn.provider_terminal("stream_invalid");
                                let _ = turn.checkpoint_provider_stream(&decoder.observed).await;
                                failure = "stream_invalid";
                                break 'read;
                            }
                        };
                        if turn.checkpoint_provider_stream(&decoder.observed).await.is_err() {
                            turn.provider_terminal("stream_invalid");
                            failure = "stream_evidence_unavailable";
                            break 'read;
                        }
                        if let Some(text) = &event.text { turn.note_text(text); }
                        turn.note_stream_progress();
                        let forward = match tail.forward(&event.bytes, event.success) {
                            Ok(forward) => forward,
                            Err(_) => { failure = "stream_incomplete"; break 'read; }
                        };
                        if event.done {
                            turn.provider_terminal("answered");
                            turn.evaluate_response_guardrails().await;
                            let charged = turn.settle(SettlementKind::Usage, Charge::Estimated, None).await;
                            // Never wait for provider EOF after its final protocol marker.
                            drop(upstream);
                            if charged.is_success() {
                                yield Ok(Frame::data(tail.release()));
                            } else {
                                yield Ok(Frame::data(stream_error("SETTLEMENT_UNCONFIRMED")));
                            }
                            if let Some(trailers) = charge_trailers(charged.charge()) { yield Ok(Frame::trailers(trailers)); }
                            return;
                        }
                        if forward { yield Ok(Frame::data(event.bytes)); }
                    }
                }
                Ok(None) => { failure = "stream_incomplete"; break; }
                Err(error) => {
                    failure = stream_failure(&error);
                    break;
                }
            }
        }
        turn.provider_terminal(if failure == "stream_evidence_unavailable" { "stream_invalid" } else { failure });
        turn.evaluate_response_guardrails().await;
        let charged = turn.settle(SettlementKind::UpstreamError, Charge::Estimated, Some(failure)).await;
        drop(upstream);
        let error = serde_json::json!({"error":{"type":"upstream_error","code":failure,"message":"The provider stream did not complete. Check the charge receipt for recorded usage and released funds."}});
        yield Ok(Frame::data(Bytes::from(format!("data: {error}\n\n"))));
        if let Some(trailers) = charge_trailers(charged.charge()) { yield Ok(Frame::trailers(trailers)); }
    }
}

/// Protocol-native error shape; no success marker accompanies it.
fn stream_error(code: &str) -> Bytes {
    let error = serde_json::json!({"type":"error","error":{"type":"api_error","code":code,"message":"The response could not complete. Check the charge receipt; recorded usage may still be billed. Retain the original Idempotency-Key."}});
    Bytes::from(format!("event: error\ndata: {error}\n\n"))
}

/// Preserve a body-read timeout separately from other interrupted transports.
fn stream_failure(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "stream_timeout"
    } else {
        "stream_incomplete"
    }
}

fn charge_trailers(charged: Option<i64>) -> Option<HeaderMap> {
    let value = HeaderValue::from_str(&charged?.to_string()).ok()?;
    let mut trailers = HeaderMap::new();
    trailers.insert(crate::gateway::error::CHARGED_MINOR, value);
    Some(trailers)
}

#[cfg(test)]
mod tests {
    // The tests may unwrap: a panic here is a failing test, which is what a test is for.
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use axum::body::Body;
    use axum::{Router, routing};
    use serde_json::json;

    fn adapter() -> &'static dyn UsageAdapter {
        oxsum_core::adapter_for(oxsum_core::OPENAI).expect("the OpenAI adapter")
    }

    fn anthropic() -> &'static dyn UsageAdapter {
        oxsum_core::adapter_for(oxsum_core::ANTHROPIC).expect("the Anthropic adapter")
    }

    #[tokio::test]
    async fn stream_body_timeout_uses_strict_timeout_classification() {
        let app = Router::new().route(
            "/",
            routing::get(|| async {
                Body::from_stream(async_stream::stream! {
                    yield Ok::<Bytes, std::io::Error>(Bytes::from_static(b": ready\n\n"));
                    std::future::pending::<()>().await;
                })
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .read_timeout(Duration::from_millis(100))
            .build()
            .unwrap();
        // The outer bound fails promptly if body-read timeout handling regresses.
        let result = tokio::time::timeout(Duration::from_secs(2), async {
            let mut response = client.get(url).send().await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let mut first_event = Vec::new();
            while first_event.len() < b": ready\n\n".len() {
                first_event.extend_from_slice(&response.chunk().await.unwrap().unwrap());
            }
            assert_eq!(first_event, b": ready\n\n");
            // Headers and a first chunk arrived; this is a stalled response body,
            // not a connect timeout or a refused upstream request.
            let error = response.chunk().await.unwrap_err();
            assert!(error.is_timeout());
            assert_eq!(stream_failure(&error), "stream_timeout");
        })
        .await;
        server.abort();
        let _ = server.await;
        result.expect("the stalled response body must time out within the test bound");
    }

    #[test]
    fn usage_is_read_from_a_final_chunk_and_ignored_when_absent() {
        let adapter = adapter();
        let mut frames = Frames::default();
        frames.observe(b"data: {\"choices\": [], \"usage\": null}\n\n", adapter);
        frames.observe(b"data: {\"usage\": {}}\n\n", adapter);
        assert!(frames.usage.is_none());
        frames.observe(
            b"data: {\"usage\": {\"prompt_tokens\": 11, \"completion_tokens\": 7}}\n\n",
            adapter,
        );
        let usage = frames.usage.expect("a chunk with counts carries usage");
        assert_eq!(usage.input_tokens, 11);
        assert_eq!(usage.output_tokens, 7);
    }

    #[test]
    fn the_answer_text_is_read_from_a_delta_or_a_message() {
        assert_eq!(
            adapter().answer_text(&json!({"choices": [{"delta": {"content": "he"}}]})),
            "he"
        );
        assert_eq!(
            adapter()
                .answer_text(&json!({"choices": [{"delta": {"content": "llo"}}, {"delta": {}}]})),
            "llo"
        );
        assert_eq!(
            adapter().answer_text(&json!({"choices": [{"message": {"content": "whole"}}]})),
            "whole"
        );
        assert_eq!(adapter().answer_text(&json!({"choices": []})), "");
        assert_eq!(adapter().answer_text(&json!({"error": "no"})), "");
    }

    #[test]
    fn frames_split_across_chunks_are_reassembled() {
        let mut frames = Frames::default();
        // One frame, then the terminator itself cut in two.
        assert!(!frames.observe(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\ndata: [DO",
            adapter()
        ));
        assert!(frames.observe(b"NE]\n\n", adapter()));
        assert_eq!(frames.output, "hi");
        assert!(frames.usage.is_none());
    }

    #[test]
    fn a_usage_frame_is_kept_and_garbage_is_ignored() {
        let mut frames = Frames::default();
        frames.observe(b": keep-alive\n\ndata: not json\n\n", adapter());
        assert!(frames.usage.is_none());
        frames.observe(
            b"data: {\"usage\":{\"prompt_tokens\":2,\"completion_tokens\":3}}\n\n",
            adapter(),
        );
        let usage = frames.usage.expect("the usage frame was kept");
        assert_eq!(usage.input_tokens, 2);
        assert_eq!(usage.output_tokens, 3);
    }

    #[test]
    fn the_estimate_window_stops_growing() {
        let mut frames = Frames::default();
        frames.push_text(&"x".repeat(ESTIMATE_WINDOW + 1));
        assert_eq!(frames.output.len(), 0);
        frames.push_text(&"y".repeat(ESTIMATE_WINDOW));
        frames.push_text("more");
        assert_eq!(frames.output.len(), ESTIMATE_WINDOW);
    }

    /// Anthropic reports usage twice on a stream — `message_start` knows the input
    /// side, `message_delta` the cumulative output side — and the scanner folds the
    /// two into one record.
    #[test]
    fn anthropic_reports_merge_across_frames() {
        let adapter = anthropic();
        let mut frames = Frames::default();
        assert!(!frames.observe(
            b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":50,\"output_tokens\":1,\"cache_read_input_tokens\":10}}}\n\n",
            adapter
        ));
        frames.observe(
            b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
            adapter,
        );
        assert!(frames.observe(
            b"event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":42}}\n\n\
              event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
            adapter
        ));
        let usage = frames.usage.expect("the merged report is kept");
        assert_eq!(usage.input_tokens, 60);
        assert_eq!(usage.cached_tokens, 10);
        assert_eq!(usage.output_tokens, 42);
        // The provider's raw object kept both frames' fields.
        let raw = &usage.usage_details.as_ref().unwrap()["provider_raw"];
        assert_eq!(raw["input_tokens"], 50);
        assert_eq!(raw["output_tokens"], 42);
        assert_eq!(frames.output, "hi");
    }

    /// The OpenAI terminator is opaque to the Anthropic scanner, and vice versa:
    /// each protocol ends only on its own close.
    #[test]
    fn a_terminator_belongs_to_its_protocol() {
        let mut frames = Frames::default();
        assert!(!frames.observe(b"data: [DONE]\n\n", anthropic()));
        assert!(!frames.observe(b"data: {\"type\":\"message_stop\"}\n\n", adapter()));
    }
}
