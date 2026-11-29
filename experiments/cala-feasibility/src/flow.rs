//! Durable operation orchestration around Cala's single financial transaction.
use crate::{engine, proof};
use anyhow::{Context, Result, ensure};
use cala_ledger::CalaLedger;
use cala_ledger::es_entity::AtomicOperation;
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct Service {
    pub ledger: CalaLedger,
    pub signing: SigningKey,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Request {
    pub customer: Uuid,
    pub key: String,
    pub hold: i64,
    pub price: i64,
    pub quantity: i64,
    #[serde(default)]
    pub input_digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Outcome {
    pub id: Uuid,
    pub state: String,
    pub charge: Option<i64>,
}
impl Request {
    pub(crate) fn id(&self) -> Uuid {
        engine::id(&format!("operation/{}/{}", self.customer, self.key))
    }
    fn fingerprint(&self) -> Result<String> {
        Ok(proof::digest(&serde_json::to_vec(self)?))
    }
}
impl Service {
    pub(crate) async fn reserve(&self, r: &Request) -> Result<Outcome> {
        ensure!(
            r.hold >= 0 && r.price >= 0 && r.quantity >= 0,
            "negative request"
        );
        let mut op = self.ledger.begin_operation().await?;
        lock_customer(&mut op, r.customer).await?;
        if let Some(row) = sqlx::query(
            "SELECT id,state,charge,fingerprint FROM cf_operations WHERE customer=$1 AND key=$2",
        )
        .bind(r.customer)
        .bind(&r.key)
        .fetch_optional(op.as_executor())
        .await?
        {
            ensure!(
                row.get::<String, _>("fingerprint") == r.fingerprint()?,
                "idempotency conflict"
            );
            return Ok(Outcome {
                id: row.get("id"),
                state: row.get("state"),
                charge: row.get("charge"),
            });
        }
        sqlx::query("INSERT INTO cf_operations (customer,key,id,fingerprint,hold,price,state,request,lease_until) VALUES ($1,$2,$3,$4,$5,$6,'admitted',$7,now()+interval '10 seconds')")
            .bind(r.customer).bind(&r.key).bind(r.id()).bind(r.fingerprint()?).bind(r.hold).bind(r.price).bind(serde_json::to_value(r)?).execute(op.as_executor()).await?;
        let tx = engine::id(&format!("reserve/{}", r.id()));
        engine::post(
            &self.ledger,
            &mut op,
            r.customer,
            tx,
            "reserve-v1",
            r.hold,
            0,
        )
        .await?;
        append_receipt(&mut op, r, tx, "reserve", None, 0, 0, &self.signing).await?;
        if fault("reserve_rollback") {
            anyhow::bail!("injected reserve rollback");
        }
        stop_at("reserve_uncommitted").await?;
        op.commit().await?;
        stop_at("admitted").await?;
        Ok(Outcome {
            id: r.id(),
            state: "admitted".into(),
            charge: None,
        })
    }
    pub(crate) async fn execute(&self, r: &Request) -> Result<Outcome> {
        let existing = self.reserve(r).await?;
        if existing.state == "closed" {
            return self.confirm(r).await;
        }
        let won=sqlx::query("UPDATE cf_operations SET state='dispatched',lease_until=now()+interval '10 seconds' WHERE id=$1 AND state='admitted'")
            .bind(r.id()).execute(self.ledger.pool()).await?.rows_affected();
        if won == 0 {
            return self.confirm(r).await;
        }
        stop_at("dispatched").await?;
        // The mock receipt commits independently, as an external service would.
        sqlx::query("INSERT INTO cf_provider_receipts(operation,quantity) VALUES ($1,$2)")
            .bind(r.id())
            .bind(r.quantity)
            .execute(self.ledger.pool())
            .await?;
        stop_at("provider").await?;
        sqlx::query("UPDATE cf_operations SET state='checkpoint',usage=$2 WHERE id=$1 AND state='dispatched'")
            .bind(r.id()).bind(r.quantity).execute(self.ledger.pool()).await?;
        stop_at("checkpoint").await?;
        let result = self.close(r, "usage").await;
        // A database error is not evidence that COMMIT failed. Confirmation never calls a provider.
        match self.confirm(r).await {
            Ok(outcome) => Ok(outcome),
            Err(error) => Err(error.context(format!("settlement attempt: {result:?}"))),
        }
    }
    pub(crate) async fn close(&self, r: &Request, kind: &str) -> Result<Outcome> {
        let mut op = self.ledger.begin_operation().await?;
        lock_customer(&mut op, r.customer).await?;
        let row=sqlx::query("SELECT fingerprint, state, usage, charge, (lease_until IS NULL OR lease_until<=now()) AS expired FROM cf_operations WHERE id=$1 AND customer=$2 FOR UPDATE")
            .bind(r.id()).bind(r.customer).fetch_one(op.as_executor()).await?;
        ensure!(
            row.get::<String, _>("fingerprint") == r.fingerprint()?,
            "idempotency conflict"
        );
        if row.get::<String, _>("state") == "closed" {
            return Ok(Outcome {
                id: r.id(),
                state: "closed".into(),
                charge: row.get("charge"),
            });
        }
        let kind = if kind == "recover" {
            ensure!(row.get::<bool, _>("expired"), "live dispatch lease");
            if row.get::<String, _>("state") == "checkpoint" {
                "usage"
            } else {
                "unknown_zero"
            }
        } else {
            kind
        };
        let quantity: Option<i64> = row.get("usage");
        let charge = if kind == "usage" {
            let usage = quantity.context("no durable usage checkpoint")?;
            i64::try_from((i128::from(usage) * i128::from(r.price)).min(i128::from(r.hold)))?
        } else {
            ensure!(
                ["release", "unknown_zero"].contains(&kind),
                "invalid closure"
            );
            0
        };
        let tx = engine::id(&format!("close/{}", r.id()));
        engine::post(
            &self.ledger,
            &mut op,
            r.customer,
            tx,
            "close-v1",
            r.hold,
            charge,
        )
        .await?;
        stop_at("posted_uncommitted").await?;
        sqlx::query("INSERT INTO cf_usage(operation,quantity,charge,kind) VALUES ($1,$2,$3,$4)")
            .bind(r.id())
            .bind(quantity)
            .bind(charge)
            .bind(kind)
            .execute(op.as_executor())
            .await?;
        append_receipt(
            &mut op,
            r,
            tx,
            kind,
            quantity,
            charge,
            r.hold,
            &self.signing,
        )
        .await?;
        sqlx::query(
            "UPDATE cf_operations SET state='closed',charge=$2,closed_at=now() WHERE id=$1",
        )
        .bind(r.id())
        .bind(charge)
        .execute(op.as_executor())
        .await?;
        sqlx::query("INSERT INTO cf_outbox(id,operation) VALUES ($1,$1)")
            .bind(r.id())
            .execute(op.as_executor())
            .await?;
        if fault("close_rollback") {
            anyhow::bail!("injected closure rollback");
        }
        stop_at("closure_uncommitted").await?;
        sqlx::query("/* CALA_CLOSE_COMMIT */ SELECT 1")
            .execute(op.as_executor())
            .await?;
        op.commit().await?;
        stop_at("closed").await?;
        Ok(Outcome {
            id: r.id(),
            state: "closed".into(),
            charge: Some(charge),
        })
    }
    pub(crate) async fn confirm(&self, r: &Request) -> Result<Outcome> {
        let row=sqlx::query("SELECT o.state,o.charge,o.fingerprint FROM cf_operations o JOIN cf_usage u ON u.operation=o.id AND u.charge=o.charge JOIN cf_outbox b ON b.operation=o.id WHERE o.id=$1 AND o.customer=$2 AND o.state='closed' AND EXISTS(SELECT 1 FROM cf_evidence e WHERE e.operation=o.id AND e.receipt->'body'->>'kind' IN ('usage','release','unknown_zero'))")
            .bind(r.id()).bind(r.customer).fetch_optional(self.ledger.pool()).await?.context("SETTLEMENT_UNCONFIRMED")?;
        ensure!(
            row.get::<String, _>("fingerprint") == r.fingerprint()?,
            "idempotency conflict"
        );
        Ok(Outcome {
            id: r.id(),
            state: row.get("state"),
            charge: row.get("charge"),
        })
    }
    pub(crate) async fn refund(&self, r: &Request, key: &str, amount: i64) -> Result<()> {
        ensure!(amount > 0, "invalid refund");
        let mut op = self.ledger.begin_operation().await?;
        lock_customer(&mut op, r.customer).await?;
        if let Some((source, prior)) = sqlx::query_as::<_, (Uuid, i64)>(
            "SELECT operation,amount FROM cf_refunds WHERE customer=$1 AND key=$2",
        )
        .bind(r.customer)
        .bind(key)
        .fetch_optional(op.as_executor())
        .await?
        {
            ensure!(source == r.id() && prior == amount, "refund conflict");
            return Ok(());
        }
        let changed=sqlx::query("UPDATE cf_operations SET refunded=refunded+$2 WHERE id=$1 AND customer=$3 AND state='closed' AND refunded+$2<=charge")
            .bind(r.id()).bind(amount).bind(r.customer).execute(op.as_executor()).await?.rows_affected();
        ensure!(changed == 1, "refund exceeds original charge");
        let tx = engine::id(&format!("refund/{}/{key}", r.customer));
        engine::post(
            &self.ledger,
            &mut op,
            r.customer,
            tx,
            "refund-v1",
            amount,
            0,
        )
        .await?;
        sqlx::query("INSERT INTO cf_refunds(customer,key,operation,amount) VALUES ($1,$2,$3,$4)")
            .bind(r.customer)
            .bind(key)
            .bind(r.id())
            .bind(amount)
            .execute(op.as_executor())
            .await?;
        append_receipt(&mut op, r, tx, "refund", None, amount, 0, &self.signing).await?;
        op.commit().await?;
        Ok(())
    }
}
async fn lock_customer(op: &mut impl AtomicOperation, customer: Uuid) -> Result<()> {
    sqlx::query("SELECT id FROM cf_customers WHERE id=$1 FOR UPDATE")
        .bind(customer)
        .fetch_one(op.as_executor())
        .await?;
    Ok(())
}
#[allow(clippy::too_many_arguments)]
pub(crate) async fn append_receipt(
    op: &mut impl AtomicOperation,
    r: &Request,
    tx: Uuid,
    kind: &str,
    quantity: Option<i64>,
    charge: i64,
    released: i64,
    signing: &SigningKey,
) -> Result<proof::Receipt> {
    let rows=sqlx::query("SELECT ev.event->'values' AS v FROM cala_entries e JOIN cala_entry_events ev ON ev.id=e.id AND ev.sequence=1 WHERE e.transaction_id=$1 ORDER BY (ev.event->'values'->>'sequence')::integer")
        .bind(tx).fetch_all(op.as_executor()).await?;
    let mut lines = Vec::new();
    for row in rows {
        let v: serde_json::Value = row.get("v");
        let s = |key: &str| -> Result<&str> {
            v[key]
                .as_str()
                .with_context(|| format!("missing {key}: {v}"))
        };
        lines.push(proof::Line {
            entry: s("id")?.parse()?,
            transaction: s("transaction_id")?.parse()?,
            journal: s("journal_id")?.parse()?,
            account: s("account_id")?.parse()?,
            currency: s("currency")?.into(),
            layer: s("layer")?.to_ascii_lowercase(),
            direction: s("direction")?.into(),
            minor: engine::minor(s("units")?.parse()?)?,
        });
    }
    let (previous, sequence): (String, i64) =
        sqlx::query_as("SELECT head,sequence FROM cf_customers WHERE id=$1")
            .bind(r.customer)
            .fetch_one(op.as_executor())
            .await?;
    let receipt = proof::sign(
        proof::Body {
            version: 1,
            business: engine::business(),
            customer: r.customer,
            journal: engine::journal(),
            wallet: engine::account(r.customer, "wallet"),
            revenue: engine::account(r.customer, "revenue"),
            operation: r.id(),
            transaction: if lines.is_empty() { None } else { Some(tx) },
            fingerprint: r.fingerprint()?,
            kind: kind.into(),
            quantity,
            price: r.price,
            hold: r.hold,
            charge,
            released,
            lines,
            sequence: sequence + 1,
            previous,
        },
        signing,
    )?;
    sqlx::query(
        "INSERT INTO cf_evidence(customer,sequence,operation,hash,receipt) VALUES ($1,$2,$3,$4,$5)",
    )
    .bind(r.customer)
    .bind(sequence + 1)
    .bind(r.id())
    .bind(&receipt.hash)
    .bind(serde_json::to_value(&receipt)?)
    .execute(op.as_executor())
    .await?;
    sqlx::query("UPDATE cf_customers SET head=$2,sequence=$3 WHERE id=$1")
        .bind(r.customer)
        .bind(&receipt.hash)
        .bind(sequence + 1)
        .execute(op.as_executor())
        .await?;
    Ok(receipt)
}
fn fault(name: &str) -> bool {
    std::env::var("CALA_FAULT").is_ok_and(|v| v == name)
}
async fn stop_at(stage: &str) -> Result<()> {
    if std::env::var("CALA_STOP_AT").is_ok_and(|v| v == stage) {
        let marker = std::env::var("CALA_MARKER")?;
        std::fs::write(marker, stage)?;
        std::future::pending::<()>().await;
    }
    Ok(())
}
