//! Immutable business artifacts on the effect's own operation connection.

use oxsum_verify::accounting::{BusinessFacts, Record};

use super::runtime::{self, Accounting};
use super::{AccountingScope, FinancialOp};
use crate::WalletError;

impl Accounting {
    /// Persist after actual-effect projection, before the sole final COMMIT.
    pub(crate) async fn bind_facts_in(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        record: &Record,
        facts: &BusinessFacts,
    ) -> Result<(), WalletError> {
        let result = self.bind_facts_inner(op, scope, record, facts).await;
        if result.is_err() {
            op.poison();
        }
        result
    }

    async fn bind_facts_inner(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        record: &Record,
        facts: &BusinessFacts,
    ) -> Result<(), WalletError> {
        op.lock_customer(scope).await?;
        if record.context.customer_id != scope.customer
            || record.context.business_id != scope.business
        {
            return Err(runtime::fault("foreign business artifact"));
        }
        facts.verify(record).map_err(runtime::fault)?;
        let digest = facts.digest().map_err(runtime::fault)?;
        // RETURNING answers whether this statement inserted its own row. An
        // inserted row within the same transaction reads back exactly what was
        // written, so the verification re-read only pays its round trip in the
        // conflicting case it exists to detect (screening v9).
        let inserted: Option<uuid::Uuid> = sqlx::query_scalar("INSERT INTO oxsum.financial_evidence_facts (business_id,customer_id,event_id,version,facts_json,digest) VALUES ($1,$2,$3,1,$4,$5) ON CONFLICT (business_id,customer_id,event_id) DO NOTHING RETURNING event_id")
            .bind(scope.business).bind(scope.customer).bind(record.context.event_id)
            .bind(serde_json::to_value(facts).map_err(runtime::fault)?).bind(digest.as_bytes().as_slice())
            .fetch_optional(op.connection()).await?;
        if inserted.is_none() {
            let stored = self.facts_in(op, scope, record).await?;
            if stored != *facts {
                return Err(runtime::fault("stored business artifact changed"));
            }
        }
        Ok(())
    }

    /// Read exact stored facts and verify their commitment and actual charge.
    pub(crate) async fn facts_in(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        record: &Record,
    ) -> Result<BusinessFacts, WalletError> {
        Self::facts_on(op.connection(), scope, record).await
    }

    pub(super) async fn facts_on(
        connection: &mut sqlx::PgConnection,
        scope: AccountingScope,
        record: &Record,
    ) -> Result<BusinessFacts, WalletError> {
        if record.context.customer_id != scope.customer
            || record.context.business_id != scope.business
        {
            return Err(runtime::fault("foreign business artifact"));
        }
        let (json,digest):(serde_json::Value,Vec<u8>) = sqlx::query_as("SELECT facts_json,digest FROM oxsum.financial_evidence_facts WHERE business_id=$1 AND customer_id=$2 AND event_id=$3 AND version=1")
            .bind(scope.business).bind(scope.customer).bind(record.context.event_id)
            .fetch_one(connection).await?;
        let facts: BusinessFacts = serde_json::from_value(json).map_err(runtime::fault)?;
        facts.verify(record).map_err(runtime::fault)?;
        if facts
            .digest()
            .map_err(runtime::fault)?
            .as_bytes()
            .as_slice()
            != digest
        {
            return Err(runtime::fault("business artifact digest mismatch"));
        }
        Ok(facts)
    }
}
