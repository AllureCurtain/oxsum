//! Open-loop scheduling and durable measurements for the opt-in capacity run.
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::task::JoinSet;
use uuid::Uuid;

/// Count offered slots even when the generator cannot keep up.
pub(super) fn slots_due(elapsed: Duration, rate: usize, limit: usize) -> usize {
    ((elapsed.as_nanos() * rate as u128 / 1_000_000_000 + 1).min(limit as u128)) as usize
}

fn percentile(sorted: &[u64], percent: usize) -> u64 {
    assert!(!sorted.is_empty() && (1..=100).contains(&percent));
    sorted[(sorted.len() * percent).div_ceil(100) - 1]
}

#[derive(Debug)]
pub(super) struct Sample {
    pub(super) status: u16,
    pub(super) first_us: u64,
    pub(super) total_us: u64,
    pub(super) done: bool,
}

impl Sample {
    pub(super) fn succeeded(&self) -> bool {
        self.status == 200 && self.done
    }
}

/// Runtime checkout metadata accompanies build metadata, which can be cached.
pub(super) fn source() -> Value {
    fn git(args: &[&str]) -> Option<String> {
        let output = std::process::Command::new("git").args(args).output().ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }
    json!({"build_revision":option_env!("OXSUM_GIT_SHA"),"checkout_revision":git(&["rev-parse","HEAD"]),
        "checkout_status":git(&["status","--porcelain"]),
        "profile":std::env::var("OXSUM_COMPARISON_CASE").unwrap_or_else(|_| "native".into())})
}

/// Live counters are observational; the final snapshot follows all task joins.
#[derive(Default)]
pub(super) struct Progress {
    offered: AtomicUsize,
    submitted: AtomicUsize,
    completed: AtomicUsize,
    failures: AtomicUsize,
    skipped_scheduler: AtomicUsize,
    skipped_capacity: AtomicUsize,
}

impl Progress {
    pub(super) fn snapshot(&self) -> Value {
        json!({"offered":self.offered.load(Ordering::Relaxed),
            "submitted":self.submitted.load(Ordering::Relaxed),
            "completed":self.completed.load(Ordering::Relaxed),
            "failures":self.failures.load(Ordering::Relaxed),
            "skipped_scheduler":self.skipped_scheduler.load(Ordering::Relaxed),
            "skipped_capacity":self.skipped_capacity.load(Ordering::Relaxed)})
    }
}

async fn call(client: reqwest::Client, endpoint: String, key: String, index: usize) -> Sample {
    let started = Instant::now();
    let mut sample = Sample {
        status: 0,
        first_us: 0,
        total_us: 0,
        done: false,
    };
    let result = client.post(endpoint).bearer_auth(key)
        .header("idempotency-key", format!("capacity-{index}"))
        .json(&json!({"model":"capacity-chat","messages":[{"role":"user","content":format!("Say OK {index}")}],"max_tokens":8,"stream":true}))
        .send().await;
    if let Ok(mut response) = result {
        sample.status = response.status().as_u16();
        let mut bytes = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if sample.first_us == 0 && !chunk.is_empty() {
                        sample.first_us = started.elapsed().as_micros() as u64;
                    }
                    bytes.extend_from_slice(&chunk);
                    if bytes.len() > 64 * 1024 {
                        break;
                    }
                }
                Ok(None) => {
                    sample.done = bytes.ends_with(b"data: [DONE]\n\n");
                    break;
                }
                Err(_) => break,
            }
        }
    }
    sample.total_us = started.elapsed().as_micros() as u64;
    sample
}

pub(super) fn latency(samples: &[Sample], stream_ms: usize) -> Value {
    let mut first: Vec<_> = samples
        .iter()
        .filter(|s| s.succeeded())
        .map(|s| s.first_us)
        .collect();
    let mut total: Vec<_> = samples
        .iter()
        .filter(|s| s.succeeded())
        .map(|s| s.total_us)
        .collect();
    if first.is_empty() {
        return Value::Null;
    }
    first.sort_unstable();
    total.sort_unstable();
    json!({"ttft_p50":percentile(&first,50),"ttft_p95":percentile(&first,95),"ttft_p99":percentile(&first,99),
        "total_p50":percentile(&total,50),"total_p95":percentile(&total,95),"total_p99":percentile(&total,99),
        "overhead_upper_bound_p95":percentile(&total,95).saturating_sub(stream_ms as u64 * 1_000)})
}

#[derive(Clone, Copy)]
pub(super) struct Load {
    pub(super) seconds: usize,
    pub(super) rate: usize,
    pub(super) concurrency: usize,
    pub(super) customers: usize,
    pub(super) keys_each: usize,
}

pub(super) struct Run {
    pub(super) samples: Vec<Sample>,
    pub(super) expected: std::collections::HashMap<Uuid, usize>,
    pub(super) admission_seconds: f64,
    pub(super) elapsed_seconds: f64,
}

/// Missed slots are counted, never backfilled with a burst or blocked on capacity.
pub(super) async fn run(
    endpoint: &str,
    credentials: &[(Uuid, String)],
    load: Load,
    progress: Arc<Progress>,
) -> Run {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(90))
        .build()
        .unwrap();
    let started = Instant::now();
    let mut tasks = JoinSet::new();
    let mut samples = Vec::new();
    let mut expected = std::collections::HashMap::new();
    let mut offered = 0;
    let mut submitted = 0;
    while offered < load.seconds * load.rate {
        tokio::time::sleep_until(
            (started
                + Duration::from_nanos(
                    (offered as u64 * 1_000_000_000).div_ceil(load.rate as u64),
                ))
            .into(),
        )
        .await;
        let due = slots_due(started.elapsed(), load.rate, load.seconds * load.rate);
        progress
            .skipped_scheduler
            .fetch_add(due - offered - 1, Ordering::Relaxed);
        offered = due;
        progress.offered.store(offered, Ordering::Relaxed);
        while let Some(result) = tasks.try_join_next() {
            samples.push(result.unwrap());
        }
        if started.elapsed() >= Duration::from_secs(load.seconds as u64) {
            progress.skipped_scheduler.fetch_add(1, Ordering::Relaxed);
        } else if tasks.len() >= load.concurrency {
            progress.skipped_capacity.fetch_add(1, Ordering::Relaxed);
        } else {
            let index = submitted;
            let (org, key) = credentials[(index % load.customers) * load.keys_each
                + (index / load.customers) % load.keys_each]
                .clone();
            *expected.entry(org).or_default() += 1;
            let endpoint = endpoint.to_owned();
            let client = client.clone();
            let request_progress = progress.clone();
            tasks.spawn(async move {
                let sample = call(client, endpoint, key, index).await;
                request_progress.completed.fetch_add(1, Ordering::Relaxed);
                if !sample.succeeded() {
                    request_progress.failures.fetch_add(1, Ordering::Relaxed);
                }
                sample
            });
            submitted += 1;
            progress.submitted.store(submitted, Ordering::Relaxed);
        }
    }
    tokio::time::sleep_until((started + Duration::from_secs(load.seconds as u64)).into()).await;
    let admission_seconds = started.elapsed().as_secs_f64();
    while let Some(result) = tasks.join_next().await {
        samples.push(result.unwrap());
    }
    let elapsed_seconds = started.elapsed().as_secs_f64();
    assert_eq!(
        offered,
        submitted
            + progress.skipped_scheduler.load(Ordering::Relaxed)
            + progress.skipped_capacity.load(Ordering::Relaxed)
    );
    Run {
        samples,
        expected,
        admission_seconds,
        elapsed_seconds,
    }
}

/// Every checkpoint is flushed before its assertions can terminate the test.
pub(super) struct Evidence {
    events: Option<File>,
    report: Option<File>,
}

impl Evidence {
    pub(super) fn new() -> Self {
        let path = std::env::var_os("SOAK_REPORT").map(PathBuf::from);
        assert!(
            path.as_ref()
                .is_none_or(|p| p.extension().is_some_and(|ext| ext == "json")),
            "SOAK_REPORT must end in .json"
        );
        Self::open(path.as_deref()).expect("new evidence paths; never overwrite a previous run")
    }

    fn open(path: Option<&Path>) -> std::io::Result<Self> {
        let open = |path: &Path| OpenOptions::new().write(true).create_new(true).open(path);
        Ok(Self {
            events: path.map(|p| open(&p.with_extension("jsonl"))).transpose()?,
            report: path.map(open).transpose()?,
        })
    }

    pub(super) fn append(&mut self, value: &Value) {
        println!("CAPACITY_EVENT {value}");
        if let Some(file) = self.events.as_mut() {
            writeln!(file, "{value}").unwrap();
            file.sync_all().unwrap();
        }
    }

    pub(super) fn finish(&mut self, value: &Value) {
        self.append(&json!({"event":"finished","report":value}));
        if let Some(file) = self.report.as_mut() {
            serde_json::to_writer_pretty(&mut *file, value).unwrap();
            file.sync_all().unwrap();
        }
    }
}

#[test]
fn slow_generator_does_not_relabel_offered_work_as_admitted() {
    assert_eq!(slots_due(Duration::ZERO, 20, 100), 1);
    assert_eq!(slots_due(Duration::from_millis(251), 20, 100), 6);
    assert_eq!(slots_due(Duration::from_secs(8), 20, 100), 100);
}

#[test]
fn latency_percentiles_use_nearest_rank() {
    let values: Vec<_> = (1..=100).collect();
    assert_eq!(percentile(&values, 50), 50);
    assert_eq!(percentile(&values, 95), 95);
    assert_eq!(percentile(&values, 99), 99);
    assert_eq!(percentile(&[7], 99), 7);
    assert_eq!(percentile(&[2, 4, 9], 50), 4);
}

#[tokio::test]
async fn saturated_generator_counts_skipped_work_and_drains() {
    async fn slow() -> &'static str {
        tokio::time::sleep(Duration::from_millis(50)).await;
        "data: [DONE]\n\n"
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            axum::Router::new().route("/", axum::routing::post(slow)),
        )
        .await
        .unwrap();
    });
    let progress = Arc::new(Progress::default());
    let run = run(
        &endpoint,
        &[(Uuid::nil(), "fixture".into())],
        Load {
            seconds: 1,
            rate: 200,
            concurrency: 1,
            customers: 1,
            keys_each: 1,
        },
        progress.clone(),
    )
    .await;
    server.abort();
    let counts = progress.snapshot();
    assert_eq!(counts["offered"], 200);
    assert_eq!(counts["failures"], 0);
    assert_eq!(counts["completed"], run.samples.len());
    assert_eq!(counts["submitted"], run.samples.len());
    assert!(counts["skipped_capacity"].as_u64().unwrap() > 0);
    assert!(!run.samples.is_empty());
    assert!(run.samples.len() < 30);
    assert!(run.elapsed_seconds >= 1.0);
}

#[test]
fn checkpoints_survive_drop_and_refuse_existing_evidence() {
    let directory =
        std::env::temp_dir().join(format!("oxsum-capacity-evidence-{}", Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("report.json");
    let mut evidence = Evidence::open(Some(&path)).unwrap();
    evidence.append(&json!({"event":"checkpoint","valid":false}));
    drop(evidence);
    let events = std::fs::read_to_string(path.with_extension("jsonl")).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(events.trim()).unwrap()["valid"],
        false
    );
    assert!(Evidence::open(Some(&path)).is_err());
    assert_eq!(
        std::fs::read_to_string(path.with_extension("jsonl")).unwrap(),
        events
    );
    assert!(std::fs::read_to_string(&path).unwrap().is_empty());
    std::fs::remove_dir_all(directory).unwrap();
}
