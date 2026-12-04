#![recursion_limit = "256"]
//! The `oxsum` binary: configuration, database open and the HTTP server.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use oxsum_core::Db;
use oxsum_server::Config;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Pick up `.env` when it is there, so the quick start in README.md works as written.
    // A missing file is not an error: deployments pass real environment variables instead,
    // and real variables always win over the file.
    dotenvy::dotenv().ok();
    oxsum_server::baseline::init()?;

    // Preflight needs only database configuration. Run before telemetry,
    // provider configuration and migrations so it has no external side effects
    // and stdout contains only the JSON report.
    if std::env::args().nth(1).as_deref() == Some("ownership-preview") {
        let db = Db::connect(&required_env("DATABASE_URL")?, pool_size()?).await?;
        println!(
            "{}",
            serde_json::to_string_pretty(&db.business_migration_preview().await?)?
        );
        return Ok(());
    }

    // fmt is always on; OTLP trace export joins it on the same subscriber only
    // when OXSUM_OTLP_ENDPOINT names a collector (issue #224). The guard flushes
    // the buffered spans on the way out — held until after serving stops.
    // Logging is up before Config::from_env so a bad environment still reports.
    let otel_guard = oxsum_server::telemetry::init(
        std::env::var("OXSUM_OTLP_ENDPOINT")
            .ok()
            .filter(|v| !v.is_empty())
            .as_deref(),
    )?;

    // `oxsum --check-config` validates the whole environment and exits — the
    // same parse startup runs, so a bad value fails here with the same named
    // variable it would fail boot with, before a deployment ever opens the
    // database. stdout stays JSON so the compose `config` gate can parse it.
    // Compose passes its deployment env file to the one-shot migrator too.
    // Migration neither starts a publisher nor needs its sockets or binary.
    let gateway_settings = if std::env::args().nth(1).as_deref() == Some("--migrate-only") {
        None
    } else {
        oxsum_server::gateway_config::GatewayConfigSettings::from_env()?
    };
    if std::env::args().nth(1).as_deref() == Some("--gateway-config-sync") {
        let settings = gateway_settings
            .ok_or("--gateway-config-sync requires OXSUM_GATEWAY_CONFIG_* settings")?;
        let secret = oxsum_core::SecretKey::parse(&required_env("OXSUM_SECRET_KEY")?)?;
        let db = Db::connect(&required_env("DATABASE_URL")?, pool_size()?).await?;
        if db.applied_schema_version().await?.as_deref() != Some(Db::latest_schema_version()) {
            return Err("database schema is not current; run --migrate-only first".into());
        }
        let sync = oxsum_server::gateway_config::FileGatewayConfigSync::try_new(
            &settings.binary,
            &settings.path,
        )
        .await?;
        let worker = oxsum_server::gateway_config::GatewayConfigWorker::try_new(
            db,
            settings.compiler(secret)?,
            sync,
        )
        .await?;
        tracing::info!(
            "gateway configuration sync ready; Phase 1 requires a separate financial hook"
        );
        let shutdown = tokio_util::sync::CancellationToken::new();
        tokio::select! {
            () = worker.run(shutdown.clone()) => {},
            () = shutdown_signal() => shutdown.cancel(),
        }
        return Ok(());
    }
    let processor = if std::env::args().nth(1).as_deref() == Some("--migrate-only") {
        None
    } else {
        oxsum_server::processor::Processor::from_env()?
    };
    if std::env::args().nth(1).as_deref() == Some("--check-config") {
        required_env("DATABASE_URL")?;
        let config = Config::from_env()?;
        pool_size()?;
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": true,
                "signup": format!("{:?}", config.signup()).to_lowercase(),
            }))?
        );
        return Ok(());
    }

    if std::env::args().nth(1).as_deref() == Some("seed") && !demo_seed_enabled() {
        return Err(
            "refusing to seed: OXSUM_DEMO_SEED is not set to true — demo data is \
                 opt-in, and a production deployment must never carry it"
                .into(),
        );
    }

    let database_url = required_env("DATABASE_URL")?;
    // Mutable while the boot's mint audit fills the whitelist's on-chain
    // decimals into the rail's terms — nothing else shares the `Arc` yet.
    let mut config = Config::from_env()?;

    // One pool for the whole database, shared by every tenant. Each PostgreSQL connection
    // is a backend process, so this number is the process's whole connection budget rather
    // than a per-tenant allowance; see docs/decisions.md, "all tenants share one connection
    // pool". Customers are resolved through immutable shared account mappings.
    // Cala holds two LISTEN slots; Jobs also owns a separate pool of at most four.
    let max_connections = pool_size()?;
    let db = Db::connect(&database_url, max_connections).await?;
    tracing::info!(%max_connections, "database pool ready");

    // `oxsum --migrate-only` brings the schema current and exits — the compose
    // `oxsum-migrate` service runs this so the serving containers never block on
    // migrations, and an upgrade can migrate before the new binary rolls out.
    if std::env::args().nth(1).as_deref() == Some("--migrate-only") {
        db.migrate().await?;
        println!(
            "schema migrated to {}",
            oxsum_core::Db::latest_schema_version()
        );
        return Ok(());
    }

    // Deployment migration runs separately with its privileged database role.
    // Refuse incompatible accounting before starting listeners or workers.
    if db.applied_schema_version().await?.as_deref() != Some(Db::latest_schema_version()) {
        return Err(
            "database schema is not current; run --migrate-only with the migration role".into(),
        );
    }
    db.start_accounting().await?;
    tracing::info!("accounting runtime ready");

    // Every whitelisted SPL mint is audited on-chain before the rail serves
    // traffic (issues #1129, #1140, #1182): the mint's own decimals replace
    // the config's placeholder — a 6-decimal USDC mint priced at 9 would
    // mischarge 1000× — its owner program must be the classic SPL Token
    // program and nothing else (Token-2022 is named outright; any other
    // owner is not a mint at all), and its account data must be the classic
    // 82-byte initialized mint layout. A failure refuses the boot with the
    // mint named. The audit mutates the verifier's terms, so it runs before
    // the config is shared with the router and the jobs worker.
    if let Some(verifier) = config.solana_for_boot_audit() {
        verifier
            .verify_mints()
            .await
            .map_err(|e| format!("the solana rail's mint audit refused the boot: {e}"))?;
    }

    // `oxsum seed` fills the database with the demo world and exits — it shares this boot path so
    // a seeded deployment looks exactly like one the server has been running on.
    match std::env::args().nth(1).as_deref() {
        Some("seed") => {
            // Demo data is opt-in and only ever lands on a database nothing has
            // used yet: a deployment that already holds organizations is a
            // production one, and the seed must refuse to touch it rather than
            // silently drop demo rows into live books (issue #619).
            if db.any_organizations().await? {
                return Err(
                    "refusing to seed: the database already holds organizations — demo data \
                     is for a fresh install only"
                        .into(),
                );
            }
            // Seeding reads only the catalog — channels and prices, never the
            // credentials — except when the database has no catalog at all: then
            // the seed creates the demo channel, which needs the sealing key
            // (issue #330). With a key configured, `prepare` still runs so the
            // bootstrap channel lands before the demo turns pick models from it.
            if config.secret().is_some() {
                oxsum_server::prepare(&db, &config).await?;
            }
            return seed(&db, config.secret()).await;
        }
        Some(other) => {
            return Err(
                format!("unknown argument {other:?}: supported subcommands are `seed`, `--migrate-only`, `--check-config` `ownership-preview` and `--gateway-config-sync`").into(),
            );
        }
        None => {}
    }

    let addr: SocketAddr = std::env::var("OXSUM_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:3000".into())
        .parse()?;

    // Seeding the bootstrap channel and opening every stored channel credential happen before the
    // listener: a deployment that cannot open its channels must not accept a request at all.
    oxsum_server::prepare(&db, &config).await?;
    // The app's own metrics registry comes back out so the jobs worker can count its passes into
    // the same registry `/metrics` renders.
    let runtime = oxsum_server::FinancialRuntime::new(db.clone(), config.clone());
    let app = oxsum_server::app_with_runtime(runtime.clone());
    let metrics = runtime.metrics();
    // The app's own registry also takes the metrics facade's global slot, so
    // facade-level emissions — the Solana rail's per-endpoint RPC series in
    // oxsum-integrations (issue #1145) — render on /metrics beside the
    // registry's own. Tests never install one: their per-app registry stays
    // private by design.
    metrics.install_global();
    // One worker claims the periodic jobs off oxsum.jobs: the hold sweeper that
    // releases crashed turns' holds, the webhook delivery pass (only when the
    // sealing key can open endpoint secrets — `POST /api/v1/webhooks` refuses
    // without it either), the daily reconcile/statements/retention passes.
    // Every pass that reaches an upstream shares this one client — the gateway
    // client's connection pool, cloned (an `Arc`, not a second pool) — instead
    // of each pass opening its own pool to the same endpoints.
    let jobs_http = oxsum_server::jobs::http_client();
    let jobs_shutdown = tokio_util::sync::CancellationToken::new();
    let mut jobs_worker = oxsum_server::jobs::spawn_worker_with_shutdown(
        db.clone(),
        oxsum_server::jobs::JobContext {
            hold_timeout: config.hold_timeout(),
            metrics: metrics.clone(),
            webhook: config
                .secret()
                .cloned()
                .map(|secret| (jobs_http.clone(), secret)),
            retention: config.retention(),
            upstream_price_sync: config.upstream_price_sync(),
            // Anchoring needs both halves: witnesses to publish to and the key
            // the heads are signed under (issue #231).
            witness: match (config.witness_urls(), config.head_signing_seed()) {
                (urls, Some(seed)) if !urls.is_empty() => Some(oxsum_server::jobs::WitnessConfig {
                    http: jobs_http.clone(),
                    head_signing_seed: seed,
                    urls: urls.to_vec(),
                }),
                _ => None,
            },
            // The bill pass needs the provider to ask and the sealing key to
            // open each channel's bill_key_sealed — both or neither.
            bill_provider: match (config.bill_provider(), config.secret()) {
                (Some(provider), Some(secret)) => Some((provider.clone(), secret.clone())),
                _ => None,
            },
            // The solana deposit-poll needs the rail's verifier; a missing
            // `OXSUM_SOLANA_*` set schedules no `solana-deposits` runs.
            solana: config.solana().map(|v| Arc::new(v.clone())),
        },
        jobs_shutdown.clone(),
    );
    let service_shutdown = tokio_util::sync::CancellationToken::new();
    let gateway_shutdown = service_shutdown.clone();
    let operations_runtime = runtime.clone();
    let gateway_sync = async {
        if let Some(settings) = gateway_settings {
            let secret = config
                .secret()
                .ok_or("gateway config sync requires OXSUM_SECRET_KEY")?
                .clone();
            let sync = oxsum_server::gateway_config::FileGatewayConfigSync::try_new(
                &settings.binary,
                &settings.path,
            )
            .await?;
            let worker = oxsum_server::gateway_config::GatewayConfigWorker::try_new(
                db.clone(),
                settings.compiler(secret)?,
                sync,
            )
            .await?;
            tokio::join!(
                worker.run(gateway_shutdown.clone()),
                operations_runtime.run_gateway_probes(gateway_shutdown)
            );
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    };

    let processor_shutdown = service_shutdown.clone();
    let processor = async move {
        if let Some(processor) = processor {
            let listener = processor.bind().await?;
            tracing::info!(addr = %listener.local_addr()?, "billing processor listening");
            processor
                .serve_with_runtime(listener, runtime, processor_shutdown.cancelled())
                .await?;
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    };
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "oxsum listening");
    // The signal starts the drain; the deadline bounds it. A connection the client
    // never lets go of — a lingering keep-alive socket, a stream that outlives its
    // requester — must not keep the process alive past the supervisor's patience
    // (issue #179): after the grace window the process leaves anyway, and the
    // sweeper settles what the exit left.
    let http_shutdown = service_shutdown.clone();
    let http = async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(http_shutdown.cancelled_owned())
            .await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    };
    drain_services(
        http,
        processor,
        gateway_sync,
        drain_deadline(service_shutdown),
    )
    .await?;
    jobs_shutdown.cancel();
    if tokio::time::timeout(Duration::from_secs(5), &mut jobs_worker)
        .await
        .is_err()
    {
        jobs_worker.abort();
        let _ = jobs_worker.await;
        tracing::warn!("domain worker drain timed out; durable work remains recoverable");
    }
    match tokio::time::timeout(Duration::from_secs(5), db.stop_accounting()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(%error, "accounting jobs drain failed"),
        Err(_) => tracing::warn!("accounting jobs drain timed out"),
    }
    // Serving is over: flush whatever the batch exporter still holds. Without
    // the endpoint this is `None` and the process exits exactly as before.
    if let Some(guard) = otel_guard {
        guard.shutdown();
    }
    Ok(())
}

/// How long a shutdown drain may hold the process open before it exits anyway —
/// comfortably under a supervisor's kill timeout (`docker stop` defaults to 10 s
/// of SIGTERM grace before SIGKILL, Kubernetes 30 s, so a stream still in flight
/// gets a real chance to settle).
const SHUTDOWN_GRACE: Duration = Duration::from_secs(9);

/// One signal cancels every serving listener and starts the bounded drain window.
async fn drain_deadline(shutdown: tokio_util::sync::CancellationToken) {
    shutdown_signal().await;
    shutdown.cancel();
    tokio::time::sleep(SHUTDOWN_GRACE).await;
}

/// A completed optional service cannot cancel the other services' in-flight work.
async fn drain_services(
    http: impl Future<Output = Result<(), Box<dyn std::error::Error>>>,
    processor: impl Future<Output = Result<(), Box<dyn std::error::Error>>>,
    gateway_sync: impl Future<Output = Result<(), Box<dyn std::error::Error>>>,
    deadline: impl Future<Output = ()>,
) -> Result<(), Box<dyn std::error::Error>> {
    tokio::select! {
        result = async { tokio::try_join!(http, processor, gateway_sync) } => { result?; },
        () = deadline => tracing::warn!(
            secs = SHUTDOWN_GRACE.as_secs(),
            "shutdown drain timed out; exiting with connections still open"
        ),
    }
    Ok(())
}

#[cfg(test)]
#[path = "shutdown_tests.rs"]
mod shutdown_tests;

/// `oxsum seed` (roadmap P7-4): populates the demo world and prints the logins
/// and the first key's secret — the only place the secret is ever visible.
///
/// With the sealing key, a database that has no catalog first gets the demo
/// channel, so the seeded turns have prices to bill under (issue #330); without
/// one, the world is written without history, exactly as before.
async fn seed(
    db: &Db,
    key: Option<&oxsum_core::SecretKey>,
) -> Result<(), Box<dyn std::error::Error>> {
    let report = match key {
        Some(key) => db.seed_demo_with_channel(key).await?,
        None => db.seed_demo().await?,
    };
    if !report.created {
        println!(
            "already seeded — log in as {} / {} (the API key secret was printed on the first run)",
            report.email,
            oxsum_core::DEMO_PASSWORD
        );
        return Ok(());
    }
    println!(
        "seeded {:?}: {} turns settled ({} of {} minor spent), statement {}",
        report.organization,
        report.turns,
        report.spent_minor,
        report.topped_up_minor,
        report.statement.as_deref().unwrap_or("none"),
    );
    println!(
        "  log in as  {} / {}",
        report.email,
        oxsum_core::DEMO_PASSWORD
    );
    println!(
        "  member     {} / {}",
        report.member_email,
        oxsum_core::DEMO_PASSWORD
    );
    if let Some(secret) = &report.api_secret {
        println!("  api key    {secret}  (shown once)");
    }
    Ok(())
}

/// The shared pool's size, from `OXSUM_DB_MAX_CONNECTIONS` (default 20 — issue
/// #235: a gateway turn's admission and settle each draw several connections in
/// short bursts, so a pool of 10 saturated into 500s under a 10-way load test;
/// each connection is a Postgres backend process, and 20 leaves the default
/// `max_connections = 100` headroom for sessions, psql and migrations).
fn pool_size() -> Result<u32, String> {
    match std::env::var("OXSUM_DB_MAX_CONNECTIONS") {
        Ok(v) => v
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| {
                format!("OXSUM_DB_MAX_CONNECTIONS must be a positive integer, got {v:?}")
            }),
        Err(_) => Ok(20),
    }
}

/// Parses `OXSUM_DEMO_SEED`: the explicit opt-in `oxsum seed` requires before
/// it writes demo data (issue #619). `true`/`1` opt in; anything else — and
/// absence — refuses, so a production deployment can never seed by accident.
fn demo_seed_enabled() -> bool {
    matches!(
        std::env::var("OXSUM_DEMO_SEED")
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref(),
        Ok("true") | Ok("1")
    )
}

/// Validates required environment variables at startup and exits rather than running with an empty config.
fn required_env(name: &str) -> Result<String, String> {
    match std::env::var(name) {
        Ok(v) if !v.trim().is_empty() => Ok(v),
        _ => Err(format!("{name} must be set (see .env.example)")),
    }
}

/// Resolves on the first shutdown signal the platform delivers: `CTRL_C` everywhere,
/// `SIGTERM` where a service manager or `docker stop` sends it, and `CTRL_BREAK` on
/// Windows — the console event a deployment can always raise, including onto a
/// process group that was created with CTRL+C disabled (issue #179). A listener
/// that fails to install pends instead of firing: a broken arm is not a shutdown
/// request, and the other arms still work.
async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %e, "failed to listen for ctrl-c");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sigterm) => {
                sigterm.recv().await;
            }
            Err(e) => {
                tracing::error!(error = %e, "failed to listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    #[cfg(windows)]
    let ctrl_break = async {
        match tokio::signal::windows::ctrl_break() {
            Ok(mut sigbreak) => {
                sigbreak.recv().await;
            }
            Err(e) => {
                tracing::error!(error = %e, "failed to listen for ctrl-break");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(windows))]
    let ctrl_break = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => tracing::info!("ctrl-c received; draining in-flight requests"),
        _ = terminate => tracing::info!("SIGTERM received; draining in-flight requests"),
        _ = ctrl_break => tracing::info!("ctrl-break received; draining in-flight requests"),
    }
}
