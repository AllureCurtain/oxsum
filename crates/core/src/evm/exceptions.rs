//! Staff crypto exception queue and CSV reconciliation reads across `solana`
//! and `crypto-evm`.

use super::types::{CryptoExceptionRow, CryptoReconciliationRow, RAIL_CRYPTO_EVM};
use crate::db::Db;
use crate::error::WalletError;
use crate::solana::RAIL_SOLANA;
use crate::{BusinessCapability, business_staff as authority};
use sqlx::Row;

fn rfc3339(ts: time::OffsetDateTime) -> String {
    ts.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

impl Db {
    /// Lists exception deposits (`underpaid`, `overpaid`, `late`, `flagged`) across
    /// `solana` and `crypto-evm` for the business operator.
    pub async fn business_crypto_exceptions(
        &self,
        token: &str,
        rail_filter: Option<&str>,
        status_filter: Option<&str>,
        limit: i64,
    ) -> Result<Vec<CryptoExceptionRow>, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        tx.commit().await?;

        let bounded = limit.clamp(1, 500);
        let rows = sqlx::query(
            "SELECT d.deposit_id, d.organization_id, o.name AS organization, d.rail, \
                    d.status, d.amount_minor, d.received_minor, d.facilitator_tx_hash, \
                    d.meta, d.created_at, d.updated_at \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             JOIN oxsum.customer_profiles c ON c.organization_id = d.organization_id \
             WHERE c.business_id = $1 \
               AND d.rail IN ($2, $3) \
               AND d.status IN ('underpaid', 'overpaid', 'late', 'flagged') \
               AND ($4::text IS NULL OR d.rail = $4) \
               AND ($5::text IS NULL OR d.status = $5) \
             ORDER BY d.created_at DESC, d.deposit_id DESC \
             LIMIT $6",
        )
        .bind(business)
        .bind(RAIL_CRYPTO_EVM)
        .bind(RAIL_SOLANA)
        .bind(rail_filter)
        .bind(status_filter)
        .bind(bounded)
        .fetch_all(self.pool())
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let meta: serde_json::Value = row.try_get("meta")?;
            let sender_address = meta["from"]
                .as_str()
                .or_else(|| meta["payerAddress"].as_str())
                .map(str::to_owned);
            let created_at: time::OffsetDateTime = row.try_get("created_at")?;
            let updated_at: time::OffsetDateTime = row.try_get("updated_at")?;
            out.push(CryptoExceptionRow {
                deposit_id: row.try_get("deposit_id")?,
                organization_id: row.try_get("organization_id")?,
                organization: row.try_get("organization")?,
                rail: row.try_get("rail")?,
                status: row.try_get("status")?,
                amount_minor: row.try_get("amount_minor")?,
                received_minor: row.try_get("received_minor")?,
                tx_hash: row.try_get("facilitator_tx_hash")?,
                sender_address,
                meta,
                created_at: rfc3339(created_at),
                updated_at: rfc3339(updated_at),
            });
        }
        Ok(out)
    }

    /// Exports crypto deposits (`solana` + `crypto-evm`) for business CSV reconciliation.
    pub async fn business_crypto_reconciliation_rows(
        &self,
        token: &str,
        limit: i64,
    ) -> Result<Vec<CryptoReconciliationRow>, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        tx.commit().await?;

        let bounded = limit.clamp(1, 5000);
        let rows = sqlx::query(
            "SELECT d.deposit_id, d.organization_id, o.name AS organization, d.rail, \
                    d.status, d.amount_minor, d.received_minor, d.facilitator_tx_hash, \
                    d.entry_id, d.meta, d.created_at \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             JOIN oxsum.customer_profiles c ON c.organization_id = d.organization_id \
             WHERE c.business_id = $1 \
               AND d.rail IN ($2, $3) \
             ORDER BY d.created_at DESC, d.deposit_id DESC \
             LIMIT $4",
        )
        .bind(business)
        .bind(RAIL_CRYPTO_EVM)
        .bind(RAIL_SOLANA)
        .bind(bounded)
        .fetch_all(self.pool())
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let meta: serde_json::Value = row.try_get("meta")?;
            let rail: String = row.try_get("rail")?;
            let chain = if rail == RAIL_CRYPTO_EVM {
                meta["chain"].as_str().unwrap_or("evm").to_owned()
            } else {
                "solana".to_owned()
            };
            let asset = meta["asset"].as_str().unwrap_or("").to_owned();
            let pay_to = meta["payTo"].as_str().unwrap_or("").to_owned();
            let sender_address = meta["from"]
                .as_str()
                .or_else(|| meta["payerAddress"].as_str())
                .unwrap_or("")
                .to_owned();
            let tx_hash = row
                .try_get::<Option<String>, _>("facilitator_tx_hash")?
                .unwrap_or_default();
            let created_at: time::OffsetDateTime = row.try_get("created_at")?;
            out.push(CryptoReconciliationRow {
                deposit_id: row.try_get("deposit_id")?,
                organization_id: row.try_get("organization_id")?,
                organization: row.try_get("organization")?,
                rail,
                chain,
                asset,
                status: row.try_get("status")?,
                amount_minor: row.try_get("amount_minor")?,
                received_minor: row.try_get("received_minor")?,
                pay_to,
                sender_address,
                tx_hash,
                entry_id: row.try_get("entry_id")?,
                created_at: rfc3339(created_at),
            });
        }
        Ok(out)
    }
}
