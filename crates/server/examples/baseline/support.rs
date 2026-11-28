//! Configuration, artifact I/O and isolated production-process supervision.
use oxsum_core::Db;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Row;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub const FUNDING: i64 = 1_000_000_000;
pub const CHARGE: i64 = 192;
pub const MODEL: &str = "baseline-chat";
pub const SECRET: [u8; 32] = [37; 32];
pub const ADMIN: &str = "baseline-local-operator-20261128";
#[derive(Clone, Deserialize, Serialize)]
pub struct Settings {
    pub output: PathBuf,
    pub binary: PathBuf,
    pub credentials: PathBuf,
    pub database: String,
    pub template: String,
    pub run_id: String,
    pub profile: String,
    pub lane: String,
    pub customers: usize,
    pub keys_each: usize,
    pub duration_secs: u64,
    pub warmup_secs: u64,
    pub rate: u64,
    pub ceiling: usize,
    pub pool: u32,
    pub stream: bool,
    pub direct: bool,
    pub hot: bool,
    pub mock_port: u16,
    pub server_port: u16,
    #[serde(default)]
    pub pause_stage: Option<String>,
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        validate_database(&self.database)?;
        validate_database(&self.template)?;
        uuid::Uuid::parse_str(&self.run_id)?;
        if !matches!(self.profile.as_str(), "legacy" | "reported")
            || self.customers < 2
            || self.customers > 1000
            || self.keys_each == 0
            || self.keys_each > 10
            || self.rate == 0
            || self.rate > 160
            || self.ceiling == 0
            || self.ceiling > 1024
            || self.duration_secs == 0
            || self.duration_secs > 28800
            || self.duration_secs * self.rate > 300000
            || self.warmup_secs > 120
            || self.pool == 0
            || self.pool > 80
            || self.mock_port == self.server_port
        {
            return Err("invalid baseline configuration".into());
        }
        Ok(())
    }
    pub fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.server_port)
    }
}
pub fn validate_database(name: &str) -> Result<()> {
    if !name.starts_with("oxsum_baseline_")
        || name.len() > 60
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    {
        return Err("database must be an isolated oxsum_baseline_ identifier".into());
    }
    Ok(())
}
pub fn database_url(name: &str) -> Result<String> {
    let mut url = reqwest::Url::parse(
        &std::env::var("BASELINE_DATABASE_URL")
            .unwrap_or_else(|_| "postgres://postgres:postgres@127.0.0.1:5432/postgres".into()),
    )?;
    if !matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "::1")) {
        return Err("local rehearsal requires a loopback PostgreSQL endpoint".into());
    }
    url.set_path(name);
    Ok(url.to_string())
}
pub fn unix_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after Unix epoch")
        .as_nanos()
}
pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut f = OpenOptions::new().write(true).create_new(true).open(path)?;
    serde_json::to_writer_pretty(&mut f, value)?;
    writeln!(f)?;
    Ok(())
}
#[derive(Clone)]
pub struct Lines(Arc<Mutex<File>>);
impl Lines {
    pub fn new(path: &Path) -> Result<Self> {
        Ok(Self(Arc::new(Mutex::new(
            OpenOptions::new().create_new(true).write(true).open(path)?,
        ))))
    }
    pub fn push(&self, row: &impl Serialize) -> Result<()> {
        let mut f = self.0.lock().expect("evidence writer mutex poisoned");
        serde_json::to_writer(&mut *f, row)?;
        writeln!(f)?;
        Ok(())
    }
}
pub struct Server(Child);
impl Server {
    pub fn id(&self) -> u32 {
        self.0.id()
    }
    pub fn kill(&mut self) -> Result<()> {
        self.0.kill()?;
        self.0.wait()?;
        Ok(())
    }
    pub fn stop(&mut self) -> Result<()> {
        if self.0.try_wait()?.is_none() {
            Command::new("kill")
                .args(["-TERM", &self.id().to_string()])
                .status()?;
            self.0.wait()?;
        }
        Ok(())
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
pub fn start_server(cfg: &Settings) -> Result<Server> {
    use base64::Engine;
    // An empty local .env prevents dotenv from searching any parent deployment.
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(cfg.output.join(".env"))?;
    let log = File::create(cfg.output.join("server.log"))?;
    let mut command = Command::new(&cfg.binary);
    command.env_clear();
    if let Some(stage) = &cfg.pause_stage {
        command.env("OXSUM_BASELINE_PAUSE_STAGE", stage);
    }
    let child = command
        .current_dir(&cfg.output)
        .env("DATABASE_URL", database_url(&cfg.database)?)
        .env("OXSUM_DB_MAX_CONNECTIONS", cfg.pool.to_string())
        .env("OXSUM_ADDR", format!("127.0.0.1:{}", cfg.server_port))
        .env(
            "OXSUM_SECRET_KEY",
            base64::engine::general_purpose::STANDARD.encode(SECRET),
        )
        .env(
            "OXSUM_HEAD_SIGNING_KEY",
            base64::engine::general_purpose::STANDARD.encode([8; 32]),
        )
        .env("OXSUM_ADMIN_TOKEN", ADMIN)
        .env("OXSUM_SIGNUP", "invite")
        .env(
            "OXSUM_HOLD_TIMEOUT",
            if cfg.lane == "C1-process" {
                "60s"
            } else {
                "30m"
            },
        )
        .env(
            "OXSUM_BASELINE_EVENTS",
            cfg.output.join("resources/phases.ndjson"),
        )
        .env("RUST_LOG", "info,sqlx=warn,sqlx::pool::acquire=info")
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log))
        .spawn()?;
    Ok(Server(child))
}
pub async fn wait_ready(
    client: &reqwest::Client,
    cfg: &Settings,
    server: &mut Server,
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if let Some(status) = server.0.try_wait()? {
            return Err(format!("server exited {status}; inspect server.log").into());
        }
        if let Ok(r) = client.get(format!("{}/readyz", cfg.base())).send().await
            && r.status().is_success()
        {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err("server readiness timeout".into());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}
pub fn sample_resources(
    db: Db,
    client: reqwest::Client,
    cfg: Arc<Settings>,
    origin: Instant,
    pid: u32,
) -> Result<tokio::task::JoinHandle<()>> {
    let lines = Lines::new(&cfg.output.join("resources/samples.ndjson"))?;
    Ok(tokio::spawn(async move {
        loop {
            let sample:Result<Value>=async {
                let database:Value=sqlx::query_scalar("SELECT to_jsonb(s) FROM pg_stat_database s WHERE datname=current_database()").fetch_one(db.pool()).await?;
                let transactions:Vec<Value> = sqlx::query_scalar("SELECT jsonb_build_object('state',state,'age_ms',extract(epoch FROM clock_timestamp()-xact_start)*1000,'wait',wait_event_type) FROM pg_stat_activity WHERE datname=current_database() AND xact_start IS NOT NULL").fetch_all(db.pool()).await?;
                let waits:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('state',state,'wait_event_type',wait_event_type,'wait_event',wait_event,'count',count(*)) FROM pg_stat_activity WHERE datname=current_database() GROUP BY state,wait_event_type,wait_event").fetch_all(db.pool()).await?;
                let storage=sqlx::query("SELECT pg_database_size(current_database()) AS bytes, pg_current_wal_lsn()::text AS wal").fetch_one(db.pool()).await?;
                let jobs:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(j) FROM oxsum.jobs j").fetch_all(db.pool()).await?;
                let ps=Command::new("ps").args(["-p",&format!("{},{}",pid,std::process::id()),"-o","pid=,pcpu=,rss=,etime="]).output()?;
                let all_processes=Command::new("ps").args(["-Ao","comm="]).output()?;
                let competing:Vec<String>=String::from_utf8_lossy(&all_processes.stdout).lines()
                    .filter(|line| Path::new(line.trim()).file_name().and_then(|v|v.to_str()).is_some_and(|name|matches!(name,"cargo"|"rustc"|"cargo-nextest")))
                    .map(str::to_owned).collect();
                let metrics=client.get(format!("{}/metrics",cfg.base())).bearer_auth(ADMIN).send().await?.text().await?;
                Ok(json!({"at_us":origin.elapsed().as_micros(),"database":database,"active_transaction_age_ms":transactions,"waits":waits,"bytes":storage.get::<i64,_>("bytes"),"wal":storage.get::<String,_>("wal"),"jobs":jobs,"processes":String::from_utf8_lossy(&ps.stdout),"competing_builds_or_tests":competing,"metrics":metrics}))
            }.await;
            let row = sample.unwrap_or_else(|e| json!({"sample_error":e.to_string()}));
            if let Err(error) = lines.push(&row) {
                eprintln!("resource evidence error: {error}");
                return;
            }
            // These bounds are declared before execution. Stop the owned child,
            // preserving its database instead of trying to repair an overloaded run.
            let rss_exceeded = row["processes"].as_str().is_some_and(|text| {
                text.lines().any(|line| {
                    line.split_whitespace()
                        .nth(2)
                        .and_then(|v| v.parse::<u64>().ok())
                        .is_some_and(|rss| rss > 4 * 1024 * 1024)
                })
            });
            let storage_exceeded = row["bytes"]
                .as_u64()
                .is_some_and(|n| n > 20 * 1024 * 1024 * 1024);
            let free = Command::new("df")
                .args(["-Pk", cfg.output.to_str().unwrap_or(".")])
                .output()
                .ok()
                .and_then(|v| String::from_utf8(v.stdout).ok())
                .and_then(|v| v.lines().last().map(str::to_owned))
                .and_then(|v| {
                    v.split_whitespace()
                        .nth(3)
                        .and_then(|n| n.parse::<u64>().ok())
                });
            if rss_exceeded || storage_exceeded || free.is_some_and(|kb| kb < 2 * 1024 * 1024) {
                let _ = write_json(
                    &cfg.output.join("safety-stop.json"),
                    &json!({"rss_exceeded":rss_exceeded,"storage_exceeded":storage_exceeded,"disk_free_kib":free,"at_us":origin.elapsed().as_micros()}),
                );
                let _ = Command::new("kill")
                    .args(["-TERM", &pid.to_string()])
                    .status();
                return;
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }))
}
