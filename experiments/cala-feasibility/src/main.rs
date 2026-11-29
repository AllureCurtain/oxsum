//! Isolated Cala feasibility executable. See the experiment README for scope.
mod catalog;
mod contention;
mod engine;
mod flow;
mod proof;
mod protocol;
mod suite;

use crate::flow::{Request, Service};
use anyhow::{Context, Result};
use ed25519_dalek::SigningKey;
use sqlx::postgres::PgPoolOptions;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let command = args.get(1).map(String::as_str).unwrap_or("suite");
    if command == "verify" {
        let receipts: Vec<proof::Receipt> =
            serde_json::from_slice(&std::fs::read(args.get(2).context("receipt file")?)?)?;
        let customer = args.get(3).context("retained customer")?.parse()?;
        let key = ed25519_dalek::VerifyingKey::from_bytes(
            &hex::decode(args.get(4).context("retained key")?)?
                .try_into()
                .map_err(|_| anyhow::anyhow!("key length"))?,
        )?;
        let head = args.get(5).context("retained head")?;
        anyhow::ensure!(
            receipts.last().is_some_and(|r| &r.hash == head),
            "retained head mismatch"
        );
        proof::verify_extension(
            &receipts,
            "",
            0,
            &proof::Trust {
                customer,
                business: engine::business(),
                journal: engine::journal(),
                wallet: engine::account(customer, "wallet"),
                revenue: engine::account(customer, "revenue"),
                key,
            },
        )?;
        println!("verified {} receipts without a database", receipts.len());
        return Ok(());
    }
    let url = std::env::var("CALA_DATABASE_URL")
        .context("CALA_DATABASE_URL must name a fresh isolated database")?;
    let pool = PgPoolOptions::new()
        .max_connections(
            std::env::var("CALA_POOL")
                .unwrap_or_else(|_| "30".into())
                .parse()?,
        )
        .connect(&url)
        .await?;
    let (ledger, jobs) = engine::init(&pool).await?;
    let service = Service {
        ledger,
        signing: SigningKey::from_bytes(&[42; 32]),
    };
    let result = match command {
        "suite" => suite::run(&service).await,
        "catalog" => catalog::run(&service).await,
        "contention" => contention::run(&service.ledger).await,
        "export" => export(&service, args.get(2).context("output directory")?).await,
        "provision" => {
            let count: u32 = args.get(2).context("count")?.parse()?;
            for n in 0..count {
                engine::provision(&service.ledger, engine::customer(n), 100 * engine::SCALE)
                    .await?;
            }
            Ok(())
        }
        "execute" => {
            let request: Request = serde_json::from_str(args.get(2).context("request JSON")?)?;
            let outcome = service.execute(&request).await?;
            println!("{}", serde_json::to_string(&outcome)?);
            Ok(())
        }
        "recover" => recover(&service).await,
        "serve" => protocol::serve(service.clone(), args.get(2).context("port")?.parse()?).await,
        "audit" => suite::audit(&service).await,
        _ => anyhow::bail!("unknown command"),
    };
    jobs.shutdown().await?;
    result
}
async fn recover(service: &Service) -> Result<()> {
    let requests:Vec<(serde_json::Value,String)>=sqlx::query_as("SELECT request,state FROM cf_operations WHERE state!='closed' AND (lease_until IS NULL OR lease_until<now())")
        .fetch_all(service.ledger.pool()).await?;
    for (value, _state) in requests {
        let r: Request = serde_json::from_value(value)?;
        service.close(&r, "recover").await?;
    }
    sqlx::query("UPDATE cf_outbox SET delivered_at=now() WHERE delivered_at IS NULL")
        .execute(service.ledger.pool())
        .await?;
    Ok(())
}

async fn export(s: &Service, path: &str) -> Result<()> {
    let path = std::path::Path::new(path);
    std::fs::create_dir(path)?;
    let customers: Vec<(uuid::Uuid, String)> =
        sqlx::query_as("SELECT id,head FROM cf_customers WHERE sequence>0 ORDER BY id")
            .fetch_all(s.ledger.pool())
            .await?;
    let mut manifest = Vec::new();
    for (customer, head) in customers {
        let values: Vec<(serde_json::Value,)> =
            sqlx::query_as("SELECT receipt FROM cf_evidence WHERE customer=$1 ORDER BY sequence")
                .bind(customer)
                .fetch_all(s.ledger.pool())
                .await?;
        let receipts: Vec<proof::Receipt> = values
            .into_iter()
            .map(|(v,)| serde_json::from_value(v))
            .collect::<Result<_, _>>()?;
        let file = format!("{customer}.json");
        std::fs::write(path.join(&file), serde_json::to_vec_pretty(&receipts)?)?;
        manifest.push(serde_json::json!({"customer":customer,"head":head,"key":hex::encode(s.signing.verifying_key().as_bytes()),"file":file}));
    }
    std::fs::write(
        path.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(())
}
