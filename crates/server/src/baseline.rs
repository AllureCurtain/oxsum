//! Opt-in local benchmark phase observations; never a financial authority.
//!
//! Only UUID identities and fixed stage names are written. The runner must reject
//! missing observations or I/O errors; ordinary serving never depends on this sink.
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;

struct Sink {
    file: Mutex<File>,
    origin: Instant,
    unix_ns: u128,
    pause_stage: Option<String>,
}

static SINK: OnceLock<Sink> = OnceLock::new();

/// Opens a new benchmark event file when explicitly configured by the operator.
/// Existing evidence is never overwritten. Call before starting the listener.
pub fn init() -> Result<(), Box<dyn std::error::Error>> {
    let Some(path) = std::env::var_os("OXSUM_BASELINE_EVENTS") else {
        return Ok(());
    };
    let pause_stage = std::env::var("OXSUM_BASELINE_PAUSE_STAGE").ok();
    if pause_stage.as_deref().is_some_and(|v| {
        !matches!(
            v,
            "received"
                | "admitted"
                | "dispatched"
                | "upstream_headers"
                | "usage_checkpoint"
                | "settled"
        )
    }) {
        return Err("unsupported baseline fault boundary".into());
    }
    let sink = Sink {
        pause_stage,
        file: Mutex::new(OpenOptions::new().write(true).create_new(true).open(path)?),
        origin: Instant::now(),
        unix_ns: SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
    };
    SINK.set(sink)
        .map_err(|_| "baseline sink already initialized")?;
    Ok(())
}

pub(crate) fn enabled() -> bool {
    SINK.get().is_some()
}

#[allow(
    clippy::expect_used,
    reason = "a poisoned evidence writer must not be reused"
)]
pub(crate) fn record(stage: &str, request: &str, related: Option<&str>) {
    let Some(sink) = SINK.get() else { return };
    let Ok(request) = uuid::Uuid::parse_str(request) else {
        return;
    };
    let related = related.and_then(|v| uuid::Uuid::parse_str(v).ok());
    let monotonic_ns = sink.origin.elapsed().as_nanos();
    let row = serde_json::json!({"stage":stage,"request_id":request,"related_id":related,
        "monotonic_ns":monotonic_ns,"unix_ns":sink.unix_ns+monotonic_ns});
    let mut file = sink
        .file
        .lock()
        .expect("benchmark event sink mutex poisoned");
    if let Err(error) = writeln!(file, "{row}") {
        tracing::error!(%error, "baseline evidence write failed");
    }
    drop(file);
    // A dedicated fault run stops exactly after a durable boundary. The parent
    // observes the flushed event, kills this process and starts a clean worker.
    if sink.pause_stage.as_deref() == Some(stage) {
        loop {
            std::thread::park();
        }
    }
}

pub(crate) async fn ingress(request: Request, next: Next) -> Response {
    if SINK.get().is_some()
        && let Some(id) = request
            .headers()
            .get("idempotency-key")
            .and_then(|v| v.to_str().ok())
    {
        record("received", id, None);
    }
    next.run(request).await
}
