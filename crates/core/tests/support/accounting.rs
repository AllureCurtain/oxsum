//! Shared-layout inspection and deliberate corruption for isolated test databases.

use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

/// Independently derive the documented customer financial guard for race tests.
pub async fn customer_guard(pool: &PgPool, customer: Uuid) -> i64 {
    let business: Uuid = sqlx::query_scalar(
        "SELECT business_id FROM oxsum.customer_profiles WHERE organization_id=$1",
    )
    .bind(customer)
    .fetch_one(pool)
    .await
    .unwrap();
    let mut hash = Sha256::new();
    hash.update(b"oxsum/customer-financial-lock/v1");
    hash.update(business.as_bytes());
    hash.update(customer.as_bytes());
    let digest = hash.finalize();
    i64::from_le_bytes(digest[..8].try_into().unwrap())
}

/// Simulate a database-owner alteration, restoring the immutable trigger at COMMIT.
pub async fn corrupt_digest(pool: &PgPool, customer: Uuid, event: Uuid) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("ALTER TABLE oxsum.financial_evidence_records DISABLE TRIGGER financial_evidence_records_immutable")
        .execute(&mut *tx).await.unwrap();
    let changed = sqlx::query("UPDATE oxsum.financial_evidence_records SET digest=decode(repeat('00',32),'hex') WHERE customer_id=$1 AND event_id=$2")
        .bind(customer).bind(event).execute(&mut *tx).await.unwrap();
    assert_eq!(changed.rows_affected(), 1);
    sqlx::query("ALTER TABLE oxsum.financial_evidence_records ENABLE TRIGGER financial_evidence_records_immutable")
        .execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
}

/// Inject an impossible reversal claim as a database-owner corruption fixture.
/// This deliberately does not forge a valid effect or extend permitted templates.
pub async fn inject_reversal_claim(pool: &PgPool, claim: Uuid, target: Uuid) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("ALTER TABLE oxsum.financial_evidence_facts DISABLE TRIGGER financial_evidence_facts_immutable")
        .execute(&mut *tx).await.unwrap();
    let changed = sqlx::query("UPDATE oxsum.financial_evidence_facts SET facts_json=jsonb_set(facts_json,'{reverses}',to_jsonb($2::uuid)) WHERE event_id=$1")
        .bind(claim).bind(target).execute(&mut *tx).await.unwrap();
    assert_eq!(changed.rows_affected(), 1);
    sqlx::query("ALTER TABLE oxsum.financial_evidence_facts ENABLE TRIGGER financial_evidence_facts_immutable")
        .execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
}
