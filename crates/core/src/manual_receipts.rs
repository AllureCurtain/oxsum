//! Authorized out-of-band receipts: terms, audit, funds and fulfillment commit together.

use serde::Deserialize;
use sqlx::Row;
use uuid::Uuid;

use crate::audit_action::MANUAL_RECEIPT_AUTHORIZED;
use crate::{Db, Receipt, Tenants, WalletError};

/// The trusted caller, supplied only after deployment authentication. Customer
/// principals have no conversion into this authority. Staff capabilities will
/// extend this type when the business authority surface is introduced.
#[derive(Clone, Copy)]
pub enum FundingAuthority {
    /// The deployment itself, authenticated out of band by the operator.
    Deployment,
}

/// Recorded money, denominated in existing credit minor units. This is not a
/// currency conversion API; merchant orders pin that conversion separately.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManualReceiptRequest {
    /// The caller's idempotency key; a replay with the same key recovers the
    /// original receipt instead of crediting twice.
    pub idempotency_key: String,
    /// The credit to record, in minor units; must be positive.
    pub amount_minor: i64,
    /// The payment reference an operator uses to trace the money to its rail.
    pub reference: String,
    /// Why the receipt was recorded, in the operator's own words.
    pub reason: String,
}

/// Map the shared reference constraint without disclosing another source.
pub(crate) fn payment_reference_error(error: sqlx::Error) -> WalletError {
    if error
        .as_database_error()
        .is_some_and(|db| db.constraint() == Some("payment_receipt_references_pkey"))
    {
        WalletError::Conflict("payment reference is already recorded".into())
    } else {
        error.into()
    }
}

impl Db {
    /// Records a verified payment under trusted authority, preserving its terms
    /// across retries. A crash after authorization is recovered by the identical
    /// request; a crash after the ledger append replays the same entry. Audit is
    /// durable before money moves, including interrupted fulfillment attempts.
    pub async fn manual_receipt(
        &self,
        _authority: FundingAuthority,
        tenants: &Tenants,
        organization_id: Uuid,
        request: &ManualReceiptRequest,
    ) -> Result<Receipt, WalletError> {
        for (name, value, max) in [
            ("idempotencyKey", request.idempotency_key.as_str(), 200),
            ("reference", request.reference.as_str(), 200),
            ("reason", request.reason.as_str(), 1000),
        ] {
            if value.trim().is_empty() || value.chars().count() > max {
                return Err(WalletError::InvalidInput(format!(
                    "{name} must contain 1 to {max} characters"
                )));
            }
        }
        if request.amount_minor <= 0 {
            return Err(WalletError::InvalidInput(
                "amountMinor must be positive".into(),
            ));
        }
        let org = self.organization_by_id(organization_id).await?;
        let wallet = tenants.get(&org.tenant_id).await?;
        let mut tx = wallet.begin_financial().await?;
        wallet.require_customer(organization_id)?;
        wallet.lock_append_in(&mut tx).await?;
        sqlx::query(
            "INSERT INTO oxsum.manual_receipts \
             (receipt_id, organization_id, idempotency_key, reference, reason, amount_minor) \
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(organization_id)
        .bind(&request.idempotency_key)
        .bind(&request.reference)
        .bind(&request.reason)
        .bind(request.amount_minor)
        .execute(tx.connection())
        .await
        .map_err(payment_reference_error)?;
        let row = sqlx::query(
            "SELECT receipt_id, reference, reason, amount_minor FROM oxsum.manual_receipts \
             WHERE organization_id = $1 AND idempotency_key = $2",
        )
        .bind(organization_id)
        .bind(&request.idempotency_key)
        .fetch_optional(tx.connection())
        .await?
        .ok_or_else(|| WalletError::Conflict("payment reference is already recorded".into()))?;
        if row.try_get::<String, _>("reference")? != request.reference
            || row.try_get::<String, _>("reason")? != request.reason
            || row.try_get::<i64, _>("amount_minor")? != request.amount_minor
        {
            return Err(WalletError::Conflict(
                "manual receipt terms do not match".into(),
            ));
        }
        let id: Uuid = row.try_get("receipt_id")?;
        let key = format!("manual-receipt:{id}");
        sqlx::query(
            "INSERT INTO oxsum.admin_audit (action, target, detail, idempotency_key) \
             VALUES ($4, $1, $2, $3) ON CONFLICT DO NOTHING",
        )
        .bind(organization_id.to_string())
        .bind(serde_json::json!({
            "receiptId": id, "reference": request.reference, "reason": request.reason,
            "amountMinor": request.amount_minor,
        }))
        .bind(&key)
        .bind(MANUAL_RECEIPT_AUTHORIZED)
        .execute(tx.connection())
        .await?;
        let today = time::OffsetDateTime::now_utc().date();
        let receipt = wallet
            .top_up_in(&mut tx, &key, request.amount_minor, today)
            .await?;
        let available = wallet.available_in(tx.connection()).await?;
        self.record_manual_deposit_in(
            &mut tx,
            organization_id,
            &key,
            request.amount_minor,
            *receipt.entry_id.as_uuid(),
            Some(available),
        )
        .await?;
        self.reconcile_statements_in(&mut tx, organization_id, &wallet, today)
            .await?;
        tx.commit().await?;
        Ok(receipt)
    }
}
