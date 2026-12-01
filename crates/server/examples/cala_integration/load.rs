//! Completion-independent arrival scheduling and protocol-aware client observations.
use super::dataset::Account;
use super::support::{self, Lines, Result, Settings};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::task::JoinSet;
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
pub struct Sample {
    pub phase: String,
    pub index: u64,
    pub request_id: String,
    pub customer: usize,
    pub key: usize,
    pub scheduled_us: u64,
    pub submitted_us: Option<u64>,
    pub ended_us: u64,
    pub status: Option<u16>,
    pub operation_id: Option<String>,
    pub first_byte_us: Option<u64>,
    pub first_content_us: Option<u64>,
    pub content_us: Vec<u64>,
    pub bytes: usize,
    pub outcome: String,
    pub error: Option<String>,
}
pub fn assignment(index: u64, customers: usize, keys: usize, hot: bool) -> (usize, usize) {
    let i = index as usize;
    if hot {
        if i % 5 != 4 {
            let n = i - i / 5;
            (0, n % keys)
        } else {
            let n = i / 5;
            (1 + n % (customers - 1), (n / (customers - 1)) % keys)
        }
    } else {
        (i % customers, (i / customers) % keys)
    }
}
pub fn body(id: &str, stream: bool) -> Value {
    // 512 ASCII bytes alone cover the fixture's 128 input-token admission bound.
    json!({"model":support::MODEL,"messages":[{"role":"user","content":format!("{id} {}","a".repeat(512))}],
        "max_tokens":64,"stream":stream})
}
fn us(origin: Instant) -> u64 {
    origin.elapsed().as_micros() as u64
}
pub async fn generate(
    cfg: &Arc<Settings>,
    accounts: &Arc<Vec<Account>>,
    client: &reqwest::Client,
    origin: Instant,
    phase: &str,
    seconds: u64,
    rate: u64,
) -> Result<Vec<Sample>> {
    let count = seconds * rate;
    let plan = Lines::new(&cfg.output.join(format!("{phase}-schedule.ndjson")))?;
    let namespace = Uuid::parse_str(&cfg.run_id)?;
    for i in 0..count {
        let id = Uuid::new_v5(&namespace, format!("20261128/{phase}/{i}").as_bytes()).to_string();
        let (customer, key) = assignment(
            i,
            cfg.customers,
            cfg.keys_each,
            cfg.hot && phase == "measured",
        );
        plan.push(&json!({"index":i,"request_id":id,"offset_ns":i*1_000_000_000/rate,"customer":customer,"key":key}))?;
    }
    let out = Lines::new(&cfg.output.join(format!("{phase}-requests.ndjson")))?;
    let start = Instant::now();
    let start_us = us(origin);
    let mut tasks = JoinSet::new();
    let mut samples = Vec::with_capacity(count as usize);
    for i in 0..count {
        tokio::time::sleep_until((start + Duration::from_nanos(i * 1_000_000_000 / rate)).into())
            .await;
        while let Some(result) = tasks.try_join_next() {
            let row = result??;
            out.push(&row)?;
            samples.push(row);
        }
        let id = Uuid::new_v5(&namespace, format!("20261128/{phase}/{i}").as_bytes()).to_string();
        let (customer, key) = assignment(
            i,
            cfg.customers,
            cfg.keys_each,
            cfg.hot && phase == "measured",
        );
        let row = Sample {
            phase: phase.into(),
            index: i,
            request_id: id,
            customer,
            key,
            scheduled_us: start_us + i * 1_000_000 / rate,
            submitted_us: None,
            ended_us: us(origin),
            status: None,
            operation_id: None,
            first_byte_us: None,
            first_content_us: None,
            content_us: Vec::new(),
            bytes: 0,
            outcome: "pending".into(),
            error: None,
        };
        if tasks.len() >= cfg.ceiling || start.elapsed() >= Duration::from_secs(seconds) {
            let mut row = row;
            row.outcome = if tasks.len() >= cfg.ceiling {
                "generator_capacity_drop"
            } else {
                "scheduler_deadline_drop"
            }
            .into();
            out.push(&row)?;
            samples.push(row);
            continue;
        }
        let cfg = cfg.clone();
        let accounts = accounts.clone();
        let client = client.clone();
        tasks.spawn(async move { submit(&cfg, &accounts, &client, origin, row).await });
    }
    tokio::time::sleep_until((start + Duration::from_secs(seconds)).into()).await;
    while let Some(result) = tasks.join_next().await {
        let row = result??;
        out.push(&row)?;
        samples.push(row);
    }
    support::write_json(
        &cfg.output.join(format!("{phase}-timing.json")),
        &json!({"start_us":start_us,"offered_seconds":seconds,
        "including_drain_seconds":start.elapsed().as_secs_f64(),"drain_seconds":(start.elapsed().as_secs_f64()-seconds as f64).max(0.0)}),
    )?;
    Ok(samples)
}
async fn submit(
    cfg: &Settings,
    accounts: &[Account],
    client: &reqwest::Client,
    origin: Instant,
    mut row: Sample,
) -> Result<Sample> {
    let url = if cfg.direct {
        format!("http://127.0.0.1:{}/v1/chat/completions", cfg.mock_port)
    } else {
        format!("{}/v1/chat/completions", cfg.base())
    };
    row.submitted_us = Some(us(origin));
    let result: Result<()> = async {
        let mut response = client
            .post(url)
            .bearer_auth(&accounts[row.customer].keys[row.key].secret)
            .header("idempotency-key", &row.request_id)
            .json(&body(&row.request_id, cfg.stream))
            .send()
            .await?;
        row.status = Some(response.status().as_u16());
        row.operation_id = response
            .headers()
            .get("x-oxsum-request-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let mut pending = Vec::new();
        let mut done = false;
        let mut finish = false;
        let mut usage = false;
        let mut malformed = false;
        while let Some(chunk) = response.chunk().await? {
            let now = us(origin);
            row.first_byte_us.get_or_insert(now);
            row.bytes += chunk.len();
            if row.bytes > 2 * 1024 * 1024 {
                return Err("response exceeds fixture byte bound".into());
            }
            pending.extend_from_slice(&chunk);
            if !cfg.stream || row.status != Some(200) {
                continue;
            }
            while let Some(end) = pending.windows(2).position(|w| w == b"\n\n") {
                let event: Vec<_> = pending.drain(..end + 2).collect();
                for line in event.split(|b| *b == b'\n') {
                    let Some(data) = line.strip_prefix(b"data: ") else {
                        continue;
                    };
                    if data == b"[DONE]" {
                        done = true;
                        continue;
                    }
                    let Ok(v) = serde_json::from_slice::<Value>(data) else {
                        malformed = true;
                        continue;
                    };
                    if v["id"] != format!("chatcmpl-{}", row.request_id)
                        || v["model"] != support::MODEL
                    {
                        malformed = true;
                    }
                    if let Some(content) = v["choices"][0]["delta"]["content"].as_str()
                        && !content.is_empty()
                    {
                        row.first_content_us.get_or_insert(now);
                        row.content_us.push(now);
                    }
                    if v["choices"][0]["finish_reason"] == "stop" {
                        finish = true;
                    }
                    if v["usage"]["prompt_tokens"] == 128
                        && v["usage"]["completion_tokens"] == 64
                        && v["usage"]["total_tokens"] == 192
                    {
                        usage = true;
                    }
                }
            }
            // Completion is the protocol terminal marker, not an upstream EOF.
            if done {
                break;
            }
        }
        if row.status != Some(200) {
            row.outcome = "http_error".into();
            row.error = Some(
                String::from_utf8_lossy(&pending)
                    .chars()
                    .take(512)
                    .collect(),
            );
        } else if cfg.stream {
            row.outcome = if done && finish && usage && !malformed && row.content_us.len() == 100 {
                "completed"
            } else {
                "protocol_error"
            }
            .into();
        } else {
            let v: Value = serde_json::from_slice(&pending)?;
            let valid = v["id"] == format!("chatcmpl-{}", row.request_id)
                && v["model"] == support::MODEL
                && v["choices"][0]["finish_reason"] == "stop"
                && v["usage"]["prompt_tokens"] == 128
                && v["usage"]["completion_tokens"] == 64;
            if v["choices"][0]["message"]["content"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
            {
                let now = us(origin);
                row.first_content_us = Some(now);
                row.content_us.push(now);
            }
            row.outcome = if valid { "completed" } else { "protocol_error" }.into();
        }
        Ok(())
    }
    .await;
    if let Err(e) = result {
        row.outcome = if e
            .downcast_ref::<reqwest::Error>()
            .is_some_and(reqwest::Error::is_timeout)
        {
            "timeout"
        } else {
            "transport_error"
        }
        .into();
        row.error = Some(e.to_string());
    }
    row.ended_us = us(origin);
    Ok(row)
}
pub fn distribution(mut values: Vec<i64>) -> Value {
    values.sort_unstable();
    if values.is_empty() {
        return json!({"count":0,"p50":null,"p95":null,"p99":null});
    }
    let p = |n: usize| values[(values.len() * n).div_ceil(100) - 1];
    json!({"count":values.len(),"p50":p(50),"p95":p(95),"p99":p(99),"max":values[values.len()-1]})
}
fn client_summary(rows: &[&Sample]) -> Value {
    let mut outcomes = BTreeMap::<String, usize>::new();
    for r in rows {
        *outcomes.entry(r.outcome.clone()).or_default() += 1;
    }
    let latency = |f: fn(&Sample) -> Option<u64>| {
        distribution(
            rows.iter()
                .filter_map(|r| Some(f(r)? as i64 - r.submitted_us? as i64))
                .collect(),
        )
    };
    json!({"scheduled":rows.len(),"offered":rows.len(),"submitted":rows.iter().filter(|r|r.submitted_us.is_some()).count(),
        "outcomes":outcomes,"first_byte_us":latency(|r|r.first_byte_us),"first_content_us":latency(|r|r.first_content_us),
        "completion_us":latency(|r|if r.outcome=="completed"{Some(r.ended_us)}else{None}),
        "schedule_content_us":distribution(rows.iter().filter_map(|r|Some(r.first_content_us? as i64-r.scheduled_us as i64)).collect()),
        "schedule_completion_us":distribution(rows.iter().filter(|r|r.outcome=="completed").map(|r|r.ended_us as i64-r.scheduled_us as i64).collect()),
        "dispatch_delay_us":latency_schedule(rows),
        "content_gap_us":distribution(rows.iter().flat_map(|r|r.content_us.windows(2).map(|w|(w[1]-w[0]) as i64)).collect())})
}
fn latency_schedule(rows: &[&Sample]) -> Value {
    distribution(
        rows.iter()
            .filter_map(|r| Some(r.submitted_us? as i64 - r.scheduled_us as i64))
            .collect(),
    )
}
pub fn correlate(cfg: &Settings, rows: &mut [Sample]) -> Result<()> {
    let mut operations = BTreeMap::new();
    for line in BufReader::new(std::fs::File::open(
        cfg.output.join("resources/phases.ndjson"),
    )?)
    .lines()
    {
        let event: Value = serde_json::from_str(&line?)?;
        if event["stage"] == "identified"
            && let (Some(client), Some(operation)) =
                (event["related_id"].as_str(), event["request_id"].as_str())
        {
            operations.insert(client.to_owned(), operation.to_owned());
        }
    }
    for row in rows {
        if row.operation_id.is_none() {
            row.operation_id = operations.get(&row.request_id).cloned();
        }
    }
    Ok(())
}

pub fn summarize(
    cfg: &Settings,
    rows: &[Sample],
    audit: &Value,
    origin_unix_ns: u128,
) -> Result<()> {
    let measured: Vec<_> = rows.iter().filter(|r| r.phase == "measured").collect();
    let quiet: Vec<_> = measured
        .iter()
        .copied()
        .filter(|r| !cfg.hot || r.customer != 0)
        .collect();
    let mut stages = BTreeMap::<String, BTreeMap<String, u128>>::new();
    let mut received = 0;
    let mut repairs = 0;
    let mut recovery_attempts = 0;
    let ids: std::collections::HashSet<_> =
        measured.iter().map(|r| r.request_id.as_str()).collect();
    for line in BufReader::new(std::fs::File::open(
        cfg.output.join("resources/phases.ndjson"),
    )?)
    .lines()
    {
        let v: Value = serde_json::from_str(&line?)?;
        let stage = v["stage"].as_str().ok_or("missing stage")?;
        if stage == "received" && ids.contains(v["request_id"].as_str().unwrap_or("")) {
            received += 1;
        }
        if stage == "background_recovery" {
            repairs += 1;
        }
        if stage == "background_recovery_attempt" {
            recovery_attempts += 1;
        }
        stages
            .entry(v["request_id"].as_str().unwrap_or("").into())
            .or_default()
            .insert(
                stage.into(),
                v["unix_ns"].as_u64().ok_or("phase clock")? as u128,
            );
    }
    let mut phases = BTreeMap::<&str, Vec<i64>>::new();
    let mut settled_lat = Vec::new();
    let mut lag = Vec::new();
    let mut admission = Vec::new();
    let mut good = 0;
    let mut admitted = 0;
    let mut dispatched = 0;
    let mut settled = 0;
    for r in &measured {
        let Some(events) = r.operation_id.as_ref().and_then(|id| stages.get(id)) else {
            continue;
        };
        for (name, begin, end) in [
            (
                "admission_transaction",
                "admission_transaction_begin",
                "admitted",
            ),
            ("dispatch_preparation", "admitted", "dispatched"),
            ("upstream_headers", "dispatched", "upstream_headers"),
            (
                "request_transformation",
                "transformation_begin",
                "transformation_end",
            ),
            ("usage_checkpoint", "checkpoint_begin", "usage_checkpoint"),
            ("settlement", "settlement_begin", "settled"),
        ] {
            if let (Some(a), Some(b)) = (events.get(begin), events.get(end)) {
                phases
                    .entry(name)
                    .or_default()
                    .push((*b as i128 - *a as i128) as i64 / 1000);
            }
        }
        admitted += usize::from(events.contains_key("admitted"));
        dispatched += usize::from(events.contains_key("dispatched"));
        if let (Some(a), Some(b)) = (events.get("identified"), events.get("admitted")) {
            admission.push((*b as i128 - *a as i128) as i64 / 1000);
        }
        if let Some(t) = events.get("settled") {
            settled += 1;
            let t = (*t as i128 - origin_unix_ns as i128) / 1000;
            if let Some(s) = r.submitted_us {
                settled_lat.push((t - s as i128) as i64);
            }
            if r.outcome == "completed" {
                lag.push((t - r.ended_us as i128) as i64);
            }
            if r.outcome == "completed"
                && r.first_content_us
                    .zip(r.submitted_us)
                    .is_some_and(|(f, s)| f - s <= 300_000)
                && r.submitted_us.is_some_and(|s| r.ended_us - s <= 5_100_000)
                && audit["passed"] == true
            {
                good += 1;
            }
        }
    }
    let timing: Value =
        serde_json::from_slice(&std::fs::read(cfg.output.join("measured-timing.json"))?)?;
    let drops = measured.iter().any(|r| r.submitted_us.is_none());
    let mut mock_delays = Vec::new();
    for line in BufReader::new(std::fs::File::open(
        cfg.output.join("resources/mock-emissions.ndjson"),
    )?)
    .lines()
    {
        let value: Value = serde_json::from_str(&line?)?;
        if ids.contains(value["request_id"].as_str().unwrap_or(""))
            && let (Some(actual), Some(planned)) =
                (value["actual_us"].as_i64(), value["scheduled_ms"].as_i64())
        {
            mock_delays.push(actual - planned * 1000);
        }
    }
    let mock_delay = distribution(mock_delays);
    let client_report = client_summary(&measured);
    let resource_samples: Vec<Value> =
        std::fs::read_to_string(cfg.output.join("resources/samples.ndjson"))?
            .lines()
            .map(serde_json::from_str)
            .collect::<std::result::Result<_, _>>()?;
    let competing_samples = resource_samples
        .iter()
        .filter(|v| {
            v["competing_builds_or_tests"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        })
        .count();
    let load_limited = competing_samples > 0
        || drops
        || mock_delay["p99"].as_i64().is_some_and(|v| v > 20_000)
        || client_report["dispatch_delay_us"]["p99"]
            .as_i64()
            .is_some_and(|v| v > 20_000);
    let missing_success_events = measured
        .iter()
        .filter(|r| r.outcome == "completed" && !cfg.direct)
        .filter(|r| {
            !r.operation_id
                .as_ref()
                .and_then(|id| stages.get(id))
                .is_some_and(|s| {
                    ["identified", "admitted", "dispatched", "settled"]
                        .iter()
                        .all(|key| s.contains_key(*key))
                })
        })
        .count();
    let resource_errors = resource_samples
        .iter()
        .filter(|v| v.get("sample_error").is_some())
        .count();
    let settlement_drain: Value =
        serde_json::from_slice(&std::fs::read(cfg.output.join("settlement-drain.json"))?)?;
    let overhead = distribution(
        measured
            .iter()
            .filter(|r| r.outcome == "completed")
            .filter_map(|r| {
                Some(
                    r.ended_us as i64
                        - r.submitted_us? as i64
                        - if cfg.stream { 5_000_000 } else { 0 },
                )
            })
            .collect(),
    );
    let phase_distributions: BTreeMap<_, _> = phases
        .into_iter()
        .map(|(name, times)| (name, distribution(times)))
        .collect();
    let completed = measured.iter().filter(|r| r.outcome == "completed").count();
    let including_drain = timing["including_drain_seconds"]
        .as_f64()
        .ok_or("drain timing missing")?;
    let ansi = regex::Regex::new(r"\x1b\[[0-9;]*m")?;
    let acquisition = regex::Regex::new(r"ac?quired_after_secs=([0-9.eE+\-]+)")?;
    let mut pool_waits = Vec::new();
    for line in BufReader::new(std::fs::File::open(cfg.output.join("server.log"))?).lines() {
        let line = line?;
        let plain = ansi.replace_all(&line, "");
        if let Some(capture) = acquisition.captures(&plain)
            && let Ok(seconds) = capture[1].parse::<f64>()
        {
            pool_waits.push((seconds * 1_000_000.0) as i64);
        }
    }
    let summary = json!({"lane":cfg.lane,"profile":cfg.profile,"evidence_class":"local rehearsal","client":client_report,"mock_schedule_deviation_us":mock_delay,"load_system_limited":load_limited,
        "load_system_jitter_threshold_us":20_000,"per_request_overhead_upper_bound_us":overhead,
        "missing_success_events":missing_success_events,"resource_sample_errors":resource_errors,"competing_work_samples":competing_samples,"settlement_drain":settlement_drain,
        "quiet_cohort":client_summary(&quiet),"received":received,"admitted":admitted,"dispatched":dispatched,"settled":settled,
        "admission_phase_us":distribution(admission),"phases_us":phase_distributions,"pool_acquire_us_whole_process":distribution(pool_waits),
        "completed_per_second_including_drain":completed as f64/including_drain,"settlement_latency_us":distribution(settled_lat),"settlement_lag_us":distribution(lag),
        "goodput":{"count":good,"per_second":good as f64/cfg.duration_secs as f64,"slo":{"first_content_us":300_000,"completion_us":5_100_000}},
        "timing":timing,"rates_during_offered_interval":{"submitted":measured.iter().filter(|r|r.submitted_us.is_some()).count() as f64/cfg.duration_secs as f64,
            "completed":measured.iter().filter(|r|r.outcome=="completed").count() as f64/cfg.duration_secs as f64},
        "background_recovery_observations":repairs,"background_recovery_attempts":recovery_attempts,"oracle_passed":audit["passed"],"generator_constrained":drops,
        "exploratory":cfg.customers!=1000||cfg.keys_each!=10||cfg.duration_secs!=300||cfg.warmup_secs!=120,
        "safety_stop":cfg.output.join("safety-stop.json").exists(),
        "valid_clean_path":audit["passed"]==true&&repairs==0&&missing_success_events==0&&resource_errors==0&&!cfg.output.join("safety-stop.json").exists(),
        "limitations":["Loopback macOS rehearsal; generator and provider share the host with the gateway and Docker VM.",
            "Legacy automatic 429 retry has no disable switch; successful fixtures plus one-route attribution enforce one attempt.",
            "Cross-process settlement lag uses a recorded wall-clock mapping; database timestamps are not treated as monotonic client timings."]});
    support::write_json(&cfg.output.join("summary.json"), &summary)?;
    let out = Lines::new(&cfg.output.join("requests.ndjson"))?;
    for r in rows {
        out.push(r)?;
    }
    println!("{}", serde_json::to_string(&summary)?);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn population_rotation_and_hot_quiet_split() {
        assert_eq!(assignment(1000, 1000, 10, false), (0, 1));
        assert_eq!(assignment(9999, 1000, 10, false), (999, 9));
        let hot = (0..10000)
            .filter(|i| assignment(*i, 1000, 10, true).0 == 0)
            .count();
        assert_eq!(hot, 8000);
        let quiet: std::collections::HashSet<_> = (0..10000)
            .map(|i| assignment(i, 1000, 10, true).0)
            .filter(|i| *i > 0)
            .collect();
        assert_eq!(quiet.len(), 999);
    }
    #[test]
    fn empty_and_signed_percentiles() {
        assert_eq!(distribution(vec![])["p99"], Value::Null);
        assert_eq!(distribution(vec![-5, 2, 7])["p50"], 2);
    }
}

#[cfg(test)]
mod scheduler_tests {
    use super::*;
    #[tokio::test]
    async fn slow_service_records_every_arrival_without_waiting_for_a_slot() {
        let output =
            std::env::temp_dir().join(format!("oxsum-baseline-scheduler-{}", Uuid::new_v4()));
        std::fs::create_dir(&output).expect("test directory");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener");
        let port = listener.local_addr().expect("address").port();
        let app = axum::Router::new().route(
            "/v1/chat/completions",
            axum::routing::post(|| async {
                tokio::time::sleep(Duration::from_millis(1200)).await;
                axum::Json(json!({"error":"deliberately invalid fixture"}))
            }),
        );
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });
        let cfg = Arc::new(Settings {
            output: output.clone(),
            binary: "unused".into(),
            credentials: "unused".into(),
            database: "oxsum_baseline_test".into(),
            template: "oxsum_baseline_template".into(),
            run_id: Uuid::new_v4().to_string(),
            profile: "legacy".into(),
            lane: "scheduler-test".into(),
            customers: 2,
            keys_each: 1,
            duration_secs: 1,
            warmup_secs: 0,
            rate: 20,
            ceiling: 1,
            pool: 1,
            stream: false,
            direct: false,
            hot: false,
            mock_port: 1,
            server_port: port,
            pause_stage: None,
        });
        let accounts = Arc::new(
            (0..2)
                .map(|_| Account {
                    id: Uuid::new_v4(),
                    tenant: "unused".into(),
                    keys: vec![super::super::dataset::Credential {
                        id: Uuid::new_v4(),
                        secret: "synthetic".into(),
                    }],
                })
                .collect(),
        );
        let started = Instant::now();
        let rows = generate(
            &cfg,
            &accounts,
            &reqwest::Client::new(),
            started,
            "measured",
            1,
            20,
        )
        .await
        .expect("generator");
        assert_eq!(rows.len(), 20);
        assert_eq!(rows.iter().filter(|r| r.submitted_us.is_some()).count(), 1);
        assert_eq!(
            rows.iter()
                .filter(|r| r.outcome == "generator_capacity_drop")
                .count(),
            19
        );
        assert_eq!(
            rows.iter()
                .filter(|r| r.outcome == "protocol_error")
                .count(),
            1
        );
        assert!(started.elapsed() < Duration::from_secs(3));
        server.abort();
        std::fs::remove_dir_all(output).expect("remove owned fixture directory");
    }
}
