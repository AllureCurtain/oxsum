//! oxsum HTTP layer: routing, auth, error mapping. Business logic lives in oxsum-core.

// The Cala operation future graph reaches rustc layout query depth 130.
#![recursion_limit = "256"]
// Transitional test descriptors inherit legacy module deprecation until Phase 4.
#![cfg_attr(test, allow(deprecated))]

mod admin;
pub mod application_notifications;
mod runtime;
pub use runtime::FinancialRuntime;
mod auth;
pub mod baseline;
mod billing;
mod bills;
mod config;
mod deposit_refunds;
mod error;
mod gateway;
#[deprecated(note = "Use processor::Processor; the old reinjection hook is retiring")]
pub use gateway::legacy_processor;
pub mod gateway_config;
mod gateway_ops;
mod guardrail;
pub mod jobs;
mod merchant_payments;
mod metering;
mod metrics;
pub mod processor;
mod routes;
mod spa;
mod tasks;
pub mod telemetry;
/// Bounded provider usage recovery worker.
pub mod usage_recovery;
mod web;
pub mod webhooks;
mod ws;

// Third-party service clients live in oxsum-integrations; re-exported here so
// existing paths (`crate::oauth::…`, `oxsum_server::stripe::…`) keep working.
pub use oxsum_integrations::{
    airwallex, antibot, facilitator, hyperswitch, mail, oauth, oidc, openai_costs, stripe,
    x402_facilitator,
};

use std::sync::Arc;

use axum::Router;
use oxsum_core::{Db, Tenants, WalletError};
use time::OffsetDateTime;
use tokio::sync::broadcast;

pub use billing::BillingEvent;
pub use config::{
    Branding, Config, Gateway, RateLimitBackend, Signup, WitnessKey, WitnessServe, WitnessTrust,
};
pub use metrics::Metrics;
pub use oxsum_integrations::mail::Mailer;

/// Everything a request handler may need.
///
/// One database handle and one pool for the whole process: the ledger facades and oxsum's own
/// tables share it (docs/decisions.md, "all tenants share one connection pool"). The HTTP client is
/// shared for the same reason: one connection pool to upstream rather than one per request.
#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) db: Db,
    pub(crate) tenants: Tenants,
    pub(crate) config: Config,
    pub(crate) http: reqwest::Client,
    pub(crate) external_dispatch: Option<gateway::legacy_processor::Dispatch>,
    pub(crate) provider_http: oxsum_integrations::provider_http::ProviderHttp,
    /// Where the gateway publishes [`BillingEvent`]s: the `/ws/billing` route forwards
    /// them to the dashboard. Process-wide and in-memory — a missed event is a missed
    /// live update, not lost state, because the watch table stays the record.
    pub(crate) billing: broadcast::Sender<BillingEvent>,
    /// The per-key request limiter the hold-creation paths consult: in-process today,
    /// the trait is the seam a shared backend slots behind (docs/decisions.md).
    pub(crate) rate_limiter: Arc<dyn oxsum_core::RateLimiter>,
    /// The process's own telemetry registry: per-app, not the `metrics` facade's global
    /// slot, so a test reads back exactly the counts it caused (src/metrics.rs).
    pub(crate) metrics: Metrics,
    /// This process's instance id (issue #601): minted once at startup, it is the
    /// `lease_owner` every operation this worker binds heartbeats under. A uuid
    /// per process is what lets the sweeper tell a crashed worker's operations
    /// from a live one's.
    pub(crate) instance_id: String,
    /// The built `GuardrailSet`, rebuilt on a short TTL (see
    /// [`guardrail::GuardrailCache`]): admission reads it every request, so it
    /// must not pay the policies + bindings reads and the regex/secret build
    /// per turn.
    pub(crate) guardrails: Arc<tokio::sync::RwLock<guardrail::GuardrailCache>>,
}

impl AppState {
    /// The guardrail impls a turn runs (issue #502): the cached `GuardrailSet`
    /// filtered to this channel/key/mandate. The set rebuilds on a short TTL
    /// rather than per request — a policy the org writes or binds takes effect
    /// within the TTL, never on a restart, and the hot path stops paying the
    /// two reads plus the regex compile and secret unseal per turn.
    /// `build_guardrail_set` skips a policy that cannot build, so a
    /// misconfigured rule degrades to its absence rather than fail the app.
    /// Over-limit keyword configurations and effective policy unions are the
    /// explicit exception: affected turns refuse before evaluation/execution.
    pub(crate) async fn guardrails_for(
        &self,
        channel: &str,
        key_id: uuid::Uuid,
        key_required: &[String],
        mandate_required: &[String],
    ) -> Result<Vec<Arc<dyn oxsum_core::Guardrail>>, WalletError> {
        // A deployment without a secret seals nothing — and holds no moderation
        // credentials either, so a `moderation` policy is skipped for want of
        // the key that would open its bearer.
        let set = guardrail::GuardrailCache::get(
            &self.guardrails,
            &self.db,
            self.http.clone(),
            self.config.secret(),
        )
        .await?;
        set.for_turn(channel, key_id, key_required, mandate_required)
    }
}

/// Builds the full application router. Shared by main and the integration tests.
///
/// The router alone: what makes a deployment *able* to serve is [`prepare`], which a binary calls
/// first. Keeping them apart is what lets a test build a router over a pool that never connects, for
/// requests that are answered without the database.
pub fn app(db: Db, config: Config) -> Router {
    app_with_billing(db, config).0
}

/// Builds the router plus the broadcast sender the gateway publishes [`BillingEvent`]s to
/// and the metrics registry `GET /metrics` renders.
///
/// The dashboard's `/ws/billing` forwards the events to the browser; tests subscribe to the
/// sender to assert what a turn publishes, without opening a socket. The metrics come back
/// out so `main` can hand the same registry to the sweeper task, whose pass count would
/// otherwise record into a registry nobody scrapes.
pub fn app_with_billing(
    db: Db,
    config: Config,
) -> (Router, broadcast::Sender<BillingEvent>, Metrics) {
    let runtime = FinancialRuntime::new(db, config);
    (
        app_with_runtime(runtime.clone()),
        runtime.billing(),
        runtime.metrics(),
    )
}

/// Build control-plane HTTP with the same financial runtime as ExtProc.
pub fn app_with_runtime(runtime: FinancialRuntime) -> Router {
    let state = runtime.0;
    let router = routes::router(state);

    if baseline::enabled() {
        router.layer(axum::middleware::from_fn(baseline::ingress))
    } else {
        router
    }
}

/// Build the same financial dependencies for HTTP control and the private processor.
pub(crate) fn financial_state(
    db: Db,
    config: Config,
    billing: broadcast::Sender<BillingEvent>,
    metrics: Metrics,
    rate_limiter: Arc<dyn oxsum_core::RateLimiter>,
) -> AppState {
    AppState {
        external_dispatch: None,
        tenants: Tenants::for_database(&db),
        db,
        config,
        http: gateway::client(),
        provider_http: oxsum_integrations::provider_http::ProviderHttp::default(),
        billing: billing.clone(),
        rate_limiter,
        metrics: metrics.clone(),
        instance_id: uuid::Uuid::new_v4().to_string(),
        guardrails: Arc::new(tokio::sync::RwLock::new(guardrail::GuardrailCache::new())),
    }
}

/// Prepares a database for serving: seed the first channel, and make sure the configured key opens
/// every channel there is.
///
/// `main` calls this once at startup, and the integration tests call it too, so what they serve is
/// what a deployment serves. Two promises live here:
///
/// - The bootstrap channel the environment describes is written into `oxsum.channels` when the
///   database has no channels yet. A database that has them is left exactly as it is: configuration
///   outlives the environment it started in.
/// - Every stored channel credential is opened once. A deployment whose `OXSUM_SECRET_KEY` does not
///   match its channels — the wrong key, or none at all — refuses to start and says so, instead of
///   answering every relayed request with a 500.
///
/// # Errors
///
/// A message naming what is wrong, for `main` to print before it exits.
pub async fn prepare(db: &Db, config: &Config) -> Result<(), WalletError> {
    if let Some(defaults) = config.display_for_pair(None) {
        db.bootstrap_collection_terms(&oxsum_core::CollectionCurrency {
            code: defaults.currency().code.clone(),
            rate_per_credit: defaults.currency().rate_per_credit.clone(),
        })
        .await?;
    }
    // The witness's trust roots (issue #260): seed each pinned origin's
    // starting head into `witness_served`, without overwriting a head the
    // witness already advanced past — a restart re-seeds the root it started
    // from only when the row is absent, so re-pinning an older root can never
    // roll the witness back onto a fork it already moved off.
    if let Some(serve) = config.witness_serve() {
        for trust in &serve.trust {
            db.seed_witness_trust(&trust.origin, trust.size, &trust.root)
                .await?;
        }
    }
    let Some(secret) = config.secret() else {
        // Stored provider and merchant credentials require the original encryption key,
        // including historical merchant versions pinned by in-flight payments.
        return if db.has_channels().await?
            || db.has_merchants().await?
            || !config.merchant_bootstraps().is_empty()
        {
            Err(WalletError::Misconfigured(
                "the database holds channels or merchants, but OXSUM_SECRET_KEY is not set, so their \
                 credentials cannot be opened"
                    .into(),
            ))
        } else {
            Ok(())
        };
    };
    if !db.has_channels().await?
        && let Some(bootstrap) = config.bootstrap()
    {
        let seeded = db
            .seed_channel_as_policy(
                bootstrap.book(),
                bootstrap.base_url(),
                bootstrap.api_key(),
                oxsum_core::OPENAI,
                secret,
                Some(bootstrap.destination_policy()),
            )
            .await?;
        if seeded {
            tracing::info!(
                channel = bootstrap.book().channel(),
                "seeded the first channel from the environment"
            );
        }
    }
    for bootstrap in config.merchant_bootstraps() {
        db.bootstrap_merchant(bootstrap, secret).await?;
    }
    // Every credential must open: the alternative is finding out one request at a time.
    db.check_sealed_keys(secret).await?;
    db.check_merchant_secrets(secret).await
}

/// The posting date of every ledger write: the server's current UTC date, which a client cannot
/// choose (crates/server/AGENTS.md).
pub(crate) fn today() -> time::Date {
    OffsetDateTime::now_utc().date()
}

/// The admission instant of a request — the wall clock the sale-terms
/// resolution reads (issue #603), kept beside `today` so both halves of a
/// turn's clock come from the same place.
pub(crate) fn today_at() -> OffsetDateTime {
    OffsetDateTime::now_utc()
}
