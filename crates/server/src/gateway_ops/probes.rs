//! Catalog-only connectivity probes; no paid inference and no customer accounting.

use std::collections::{BTreeSet, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use futures_util::{StreamExt, stream};
use oxsum_core::gateway_config::{GatewayProbe, GatewayRoute};
use oxsum_core::{ProviderDestinationPolicy, WalletError};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::AppState;

static IN_FLIGHT: LazyLock<Mutex<HashSet<(Uuid, String)>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

struct ProbeGuard((Uuid, String));

impl ProbeGuard {
    #[allow(
        clippy::expect_used,
        reason = "poisoned probe in-flight state must fail closed"
    )]
    fn try_acquire(key: (Uuid, String)) -> Option<Self> {
        let mut guard = IN_FLIGHT
            .lock()
            .expect("gateway probe in-flight lock poisoned");
        guard.insert(key.clone()).then_some(Self(key))
    }
}

impl Drop for ProbeGuard {
    #[allow(
        clippy::expect_used,
        reason = "poisoned probe in-flight state must fail closed"
    )]
    fn drop(&mut self) {
        let mut guard = IN_FLIGHT
            .lock()
            .expect("gateway probe in-flight lock poisoned");
        guard.remove(&self.0);
    }
}

async fn once(state: &AppState, route: &GatewayRoute) -> Result<(), WalletError> {
    let Some(_guard) = ProbeGuard::try_acquire((route.credential_id, route.upstream_model.clone()))
    else {
        return Ok(());
    };
    let recent: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM oxsum.gateway_probes WHERE credential_id=$1 AND model=$2 AND checked_at>clock_timestamp()-interval '30 seconds')",
    )
    .bind(route.credential_id)
    .bind(&route.upstream_model)
    .fetch_one(state.db.pool())
    .await?;
    if recent {
        return Ok(());
    }
    let start = Instant::now();
    let status = tokio::time::timeout(Duration::from_secs(5), async {
        let policy = ProviderDestinationPolicy::from_settings(&route.settings).ok()?;
        let key = state.config.secret()?.open(&route.api_key_sealed).ok()?;
        let segments = ["models", route.upstream_model.as_str()];
        let mut request = state
            .provider_http
            .request(reqwest::Method::GET, &route.base_url, &policy, &segments)
            .await
            .ok()?;
        request = match route.protocol.as_str() {
            "anthropic" => request
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01"),
            "gemini" => request.header("x-goog-api-key", key),
            "azure" => request.header("api-key", key),
            _ => request.bearer_auth(key),
        };
        request
            .timeout(Duration::from_secs(4))
            .send()
            .await
            .ok()
            .map(|r| r.status().as_u16())
    })
    .await
    .ok()
    .flatten();
    // Serialize and rate-limit probe writes across instances without holding a DB lock during HTTP I/O.
    let mut lease = state.db.pool().begin().await?;
    let locked: bool =
        sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1, 719))")
            .bind(format!("{}/{}", route.credential_id, route.upstream_model))
            .fetch_one(&mut *lease)
            .await?;
    if !locked {
        return Ok(());
    }
    let recent: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM oxsum.gateway_probes WHERE credential_id=$1 AND model=$2 AND checked_at>clock_timestamp()-interval '30 seconds')",
    )
    .bind(route.credential_id)
    .bind(&route.upstream_model)
    .fetch_one(&mut *lease)
    .await?;
    if recent {
        return Ok(());
    }
    oxsum_core::Db::note_gateway_outcome_in(
        &mut lease,
        route,
        status,
        start.elapsed().as_millis().min(i64::MAX as u128) as i64,
        true,
    )
    .await?;
    lease.commit().await?;
    Ok(())
}

pub(crate) async fn probe(
    state: &AppState,
    channel: Option<&str>,
    model: Option<&str>,
) -> Result<Vec<GatewayProbe>, WalletError> {
    let channel_id: Option<Uuid> = if let Some(name) = channel {
        Some(sqlx::query_scalar("SELECT channel_id FROM oxsum.channels WHERE name=$1 AND business_id=oxsum.default_business_id()")
            .bind(name).fetch_optional(state.db.pool()).await?.ok_or_else(|| WalletError::NotFound("unknown channel".into()))?)
    } else {
        None
    };
    let snapshot = state.db.gateway_config_snapshot().await?;
    let mut seen = BTreeSet::new();
    let mut routes: Vec<_> = snapshot
        .routes
        .into_iter()
        .filter(|r| {
            matches!(
                r.protocol.as_str(),
                "openai" | "anthropic" | "gemini" | "azure"
            ) && channel_id.is_none_or(|id| r.channel_id == id)
                && model.is_none_or(|model| r.upstream_model == model)
        })
        .filter(|r| seen.insert((r.credential_id, r.upstream_model.clone())))
        .collect();
    if model.is_some() && routes.is_empty() {
        return Err(WalletError::InvalidInput(
            "no active credential for configured model".into(),
        ));
    }
    // Oldest observations first prevent a large channel set starving later models.
    let observations: Vec<(Uuid, String, time::OffsetDateTime)> =
        sqlx::query_as("SELECT credential_id,model,checked_at FROM oxsum.gateway_probes")
            .fetch_all(state.db.pool())
            .await?;
    routes.sort_by_key(|r| {
        observations
            .iter()
            .find(|o| o.0 == r.credential_id && o.1 == r.upstream_model)
            .map(|o| o.2)
    });
    let results = stream::iter(routes.into_iter().take(16).map(|r| {
        let state = state.clone();
        async move { once(&state, &r).await }
    }))
    .buffer_unordered(4)
    .collect::<Vec<_>>()
    .await;
    for result in results {
        result?;
    }
    Ok(state
        .db
        .gateway_probes()
        .await?
        .into_iter()
        .filter(|p| {
            channel_id.is_none_or(|id| p.channel_id == id) && model.is_none_or(|m| p.model == m)
        })
        .collect())
}

pub(crate) async fn run(state: AppState, shutdown: CancellationToken) {
    let mut timer = tokio::time::interval(state.config.gateway_ops.interval);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! { biased; ()=shutdown.cancelled()=>break, _=timer.tick()=>{} }
        tokio::select! { biased; ()=shutdown.cancelled()=>break, result=probe(&state,None,None)=> {
            if let Err(error)=result { tracing::warn!(%error,"gateway probe pass failed"); }
        }}
    }
}
