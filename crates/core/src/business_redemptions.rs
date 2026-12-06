//! Business-scoped redemption code batch minting and status inspection.
//!
//! Plaintext `oxr-` codes are returned only on initial mint (`replayed: false`)
//! and never stored; the database holds only SHA-256 hashes alongside batch metadata.

use serde::{Deserialize, Serialize};
use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::deposits::{MAX_BATCH, generate_code, hash_code};
use crate::{BusinessCapability, Db, WalletError, business_staff as authority};

const ACTION_MINT: &str = "business.redemptions.mint";
const DEFAULT_LIST_LIMIT: i64 = 50;
const MAX_LIST_LIMIT: i64 = 200;

/// Request to mint a Business-scoped batch of redemption codes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusinessMintRedemptionRequest {
    /// Required idempotency key scoping this mint operation to the acting staff user.
    pub idempotency_key: String,
    /// Required human-readable audit reason.
    pub reason: String,
    /// Number of codes to generate (`1..=1000`).
    pub count: i64,
    /// Credit amount each code grants in minor units (`1 credit = 1_000_000`).
    pub amount_minor: i64,
    /// Optional expiration instant in UTC (must be in the future when set).
    #[serde(default)]
    pub expires_at: Option<OffsetDateTime>,
    /// Optional human label for card-shop / campaign tracking (1..=120 chars).
    #[serde(default)]
    pub label: Option<String>,
}

/// Result of minting a Business-scoped batch of redemption codes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BusinessMintRedemptionResult {
    /// Audit mutation identifier.
    pub mutation_id: Uuid,
    /// Created batch identifier.
    pub batch_id: Uuid,
    /// True when replayed under an existing idempotency key (`codes` will be empty).
    pub replayed: bool,
    /// Number of codes in the batch.
    pub count: i64,
    /// Value per code in minor units.
    pub amount_minor: i64,
    /// Optional expiry timestamp.
    #[serde(with = "time::serde::rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,
    /// Optional batch label.
    pub label: Option<String>,
    /// Plaintext `oxr-` codes on initial mint only; empty on replay.
    pub codes: Vec<String>,
}

/// Filters for listing Business redemption batches and individual code statuses.
#[derive(Debug, Clone, Default)]
pub struct BusinessRedemptionListQuery {
    /// Filter code rows to a specific batch.
    pub batch_id: Option<Uuid>,
    /// Filter code rows by lifecycle status.
    pub status: Option<RedemptionCodeStatus>,
    /// Page size for code rows (`1..=200`, default `50`).
    pub limit: Option<i64>,
    /// Row offset (`>= 0`, default `0`).
    pub offset: Option<i64>,
}

/// Lifecycle state of an individual redemption code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RedemptionCodeStatus {
    /// Unredeemed and not expired.
    Active,
    /// Claimed by a customer organization.
    Redeemed,
    /// Past `expires_at` without being redeemed.
    Expired,
}

/// Batch summary including aggregate active/redeemed/expired counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BusinessRedemptionBatchSummary {
    /// Batch identifier.
    pub batch_id: Uuid,
    /// Optional operator label.
    pub label: Option<String>,
    /// Total codes minted in the batch.
    pub count: i64,
    /// Value per code in minor units.
    pub amount_minor: i64,
    /// Count of still-redeemable codes.
    pub active_count: i64,
    /// Count of redeemed codes.
    pub redeemed_count: i64,
    /// Count of unredeemed expired codes.
    pub expired_count: i64,
    /// Batch expiration timestamp, if any.
    #[serde(with = "time::serde::rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,
    /// Batch creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// Redacted individual redemption code record (never contains plaintext or hash).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BusinessRedemptionCodeItem {
    /// Internal code identifier.
    pub code_id: Uuid,
    /// Owning batch identifier.
    pub batch_id: Uuid,
    /// Value in minor units.
    pub amount_minor: i64,
    /// Current lifecycle state.
    pub status: RedemptionCodeStatus,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// Expiration timestamp, if set.
    #[serde(with = "time::serde::rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,
    /// Redemption timestamp, if claimed.
    #[serde(with = "time::serde::rfc3339::option")]
    pub redeemed_at: Option<OffsetDateTime>,
    /// Redeeming customer organization ID, if claimed.
    pub redeemed_by_organization_id: Option<Uuid>,
}

/// Paginated response for `GET /api/v1/business/redemption-codes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BusinessRedemptionList {
    /// Business-owned batches sorted newest first.
    pub batches: Vec<BusinessRedemptionBatchSummary>,
    /// Redacted code status rows matching the filter.
    pub codes: Vec<BusinessRedemptionCodeItem>,
    /// Total matching code rows before pagination.
    pub total_codes: i64,
}

fn validate_label(label: Option<&str>) -> Result<Option<String>, WalletError> {
    let Some(raw) = label else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 120 || trimmed.chars().any(char::is_control)
    {
        return Err(WalletError::InvalidInput(
            "label must contain 1 to 120 non-control characters".into(),
        ));
    }
    Ok(Some(trimmed.to_owned()))
}

impl Db {
    /// Atomically mints a Business-scoped batch of SHA-256 hashed redemption codes.
    ///
    /// Returns plaintext `oxr-` codes only on the initial write (`replayed: false`);
    /// idempotent replays return batch metadata with an empty `codes` vector.
    ///
    /// # Errors
    ///
    /// [`WalletError::Forbidden`] if lacking [`BusinessCapability::FundsWrite`],
    /// [`WalletError::Conflict`] if `idempotency_key` is reused with different parameters,
    /// [`WalletError::InvalidInput`] on out-of-range inputs, or storage errors.
    pub async fn business_mint_redemption_codes(
        &self,
        token: &str,
        request: &BusinessMintRedemptionRequest,
    ) -> Result<BusinessMintRedemptionResult, WalletError> {
        authority::validate(&request.idempotency_key, Some(&request.reason))?;
        if !(1..=MAX_BATCH).contains(&request.count) {
            return Err(WalletError::InvalidInput(format!(
                "count must be 1..={MAX_BATCH}"
            )));
        }
        if request.amount_minor <= 0 {
            return Err(WalletError::InvalidInput(
                "amountMinor must be positive".into(),
            ));
        }
        let label = validate_label(request.label.as_deref())?;

        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        let actor =
            authority::require_capability(&mut tx, business, token, BusinessCapability::FundsWrite)
                .await?;
        let now: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(tx.connection())
            .await?;

        let fingerprint = serde_json::json!({
            "reason": request.reason.trim(),
            "count": request.count,
            "amountMinor": request.amount_minor,
            "expiresAt": request.expires_at,
            "label": label,
        });

        if let Some(mutation_id) = authority::replay(
            &mut tx,
            business,
            actor.user_id,
            &request.idempotency_key,
            ACTION_MINT,
            &fingerprint,
        )
        .await?
        {
            let row = sqlx::query(
                "SELECT batch_id, code_count, amount_minor, expires_at, label \
                 FROM oxsum.redemption_code_batches \
                 WHERE business_id = $1 AND mutation_id = $2",
            )
            .bind(business)
            .bind(mutation_id)
            .fetch_one(tx.connection())
            .await?;
            tx.commit().await?;
            return Ok(BusinessMintRedemptionResult {
                mutation_id,
                batch_id: row.try_get("batch_id")?,
                replayed: true,
                count: row.try_get("code_count")?,
                amount_minor: row.try_get("amount_minor")?,
                expires_at: row.try_get("expires_at")?,
                label: row.try_get("label")?,
                codes: Vec::new(),
            });
        }

        if request.expires_at.is_some_and(|at| at <= now) {
            return Err(WalletError::InvalidInput(
                "expiresAt must be in the future".into(),
            ));
        }

        let receipt = authority::record(
            &mut tx,
            business,
            actor.user_id,
            &request.idempotency_key,
            ACTION_MINT,
            &fingerprint,
        )
        .await?;
        let batch_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO oxsum.redemption_code_batches \
             (batch_id, business_id, mutation_id, label, code_count, amount_minor, expires_at, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(batch_id)
        .bind(business)
        .bind(receipt.id)
        .bind(&label)
        .bind(request.count)
        .bind(request.amount_minor)
        .bind(request.expires_at)
        .bind(actor.user_id)
        .execute(tx.connection())
        .await?;

        let count_usize = usize::try_from(request.count)
            .map_err(|_| WalletError::InvalidInput("count exceeds supported batch size".into()))?;
        let mut codes = Vec::with_capacity(count_usize);
        for _ in 0..count_usize {
            let code = generate_code();
            let digest = hash_code(&code);
            sqlx::query(
                "INSERT INTO oxsum.redemption_codes \
                 (code_id, code_hash, batch_id, amount_minor, expires_at) \
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(Uuid::new_v4())
            .bind(digest.as_slice())
            .bind(batch_id)
            .bind(request.amount_minor)
            .bind(request.expires_at)
            .execute(tx.connection())
            .await?;
            codes.push(code);
        }

        tx.commit().await?;
        Ok(BusinessMintRedemptionResult {
            mutation_id: receipt.id,
            batch_id,
            replayed: false,
            count: request.count,
            amount_minor: request.amount_minor,
            expires_at: request.expires_at,
            label,
            codes,
        })
    }

    /// Lists Business redemption batches and redacted code statuses.
    ///
    /// # Errors
    ///
    /// [`WalletError::Forbidden`] if lacking [`BusinessCapability::ReportsRead`],
    /// [`WalletError::InvalidInput`] on invalid pagination, or storage errors.
    pub async fn business_list_redemption_codes(
        &self,
        token: &str,
        query: &BusinessRedemptionListQuery,
    ) -> Result<BusinessRedemptionList, WalletError> {
        let limit = query.limit.unwrap_or(DEFAULT_LIST_LIMIT);
        if !(1..=MAX_LIST_LIMIT).contains(&limit) {
            return Err(WalletError::InvalidInput(format!(
                "limit must be 1..={MAX_LIST_LIMIT}"
            )));
        }
        let offset = query.offset.unwrap_or(0);
        if offset < 0 {
            return Err(WalletError::InvalidInput(
                "offset must be non-negative".into(),
            ));
        }

        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        let now: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(tx.connection())
            .await?;

        let batch_rows = sqlx::query(
            "SELECT \
                b.batch_id, b.label, b.code_count, b.amount_minor, b.expires_at, b.created_at, \
                COUNT(c.code_id) FILTER (WHERE c.redeemed_at IS NULL AND (c.expires_at IS NULL OR c.expires_at > $2)) AS active_count, \
                COUNT(c.code_id) FILTER (WHERE c.redeemed_at IS NOT NULL) AS redeemed_count, \
                COUNT(c.code_id) FILTER (WHERE c.redeemed_at IS NULL AND c.expires_at IS NOT NULL AND c.expires_at <= $2) AS expired_count \
             FROM oxsum.redemption_code_batches b \
             LEFT JOIN oxsum.redemption_codes c ON c.batch_id = b.batch_id \
             WHERE b.business_id = $1 \
             GROUP BY b.batch_id, b.label, b.code_count, b.amount_minor, b.expires_at, b.created_at \
             ORDER BY b.created_at DESC, b.batch_id DESC \
             LIMIT 100",
        )
        .bind(business)
        .bind(now)
        .fetch_all(tx.connection())
        .await?;

        let mut batches = Vec::with_capacity(batch_rows.len());
        for row in batch_rows {
            batches.push(BusinessRedemptionBatchSummary {
                batch_id: row.try_get("batch_id")?,
                label: row.try_get("label")?,
                count: row.try_get("code_count")?,
                amount_minor: row.try_get("amount_minor")?,
                active_count: row.try_get("active_count")?,
                redeemed_count: row.try_get("redeemed_count")?,
                expired_count: row.try_get("expired_count")?,
                expires_at: row.try_get("expires_at")?,
                created_at: row.try_get("created_at")?,
            });
        }

        let status_filter = query.status.map(|s| match s {
            RedemptionCodeStatus::Active => "active",
            RedemptionCodeStatus::Redeemed => "redeemed",
            RedemptionCodeStatus::Expired => "expired",
        });

        let total_codes: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) \
             FROM oxsum.redemption_codes c \
             JOIN oxsum.redemption_code_batches b ON b.batch_id = c.batch_id \
             WHERE b.business_id = $1 \
               AND ($2::uuid IS NULL OR c.batch_id = $2) \
               AND ($3::text IS NULL OR \
                   CASE \
                       WHEN c.redeemed_at IS NOT NULL THEN 'redeemed' \
                       WHEN c.expires_at IS NOT NULL AND c.expires_at <= $4 THEN 'expired' \
                       ELSE 'active' \
                   END = $3)",
        )
        .bind(business)
        .bind(query.batch_id)
        .bind(status_filter)
        .bind(now)
        .fetch_one(tx.connection())
        .await?;

        let code_rows = sqlx::query(
            "SELECT c.code_id, c.batch_id, c.amount_minor, c.created_at, c.expires_at, c.redeemed_at, c.redeemed_by \
             FROM oxsum.redemption_codes c \
             JOIN oxsum.redemption_code_batches b ON b.batch_id = c.batch_id \
             WHERE b.business_id = $1 \
               AND ($2::uuid IS NULL OR c.batch_id = $2) \
               AND ($3::text IS NULL OR \
                   CASE \
                       WHEN c.redeemed_at IS NOT NULL THEN 'redeemed' \
                       WHEN c.expires_at IS NOT NULL AND c.expires_at <= $4 THEN 'expired' \
                       ELSE 'active' \
                   END = $3) \
             ORDER BY c.created_at DESC, c.code_id DESC \
             LIMIT $5 OFFSET $6",
        )
        .bind(business)
        .bind(query.batch_id)
        .bind(status_filter)
        .bind(now)
        .bind(limit)
        .bind(offset)
        .fetch_all(tx.connection())
        .await?;

        let mut codes = Vec::with_capacity(code_rows.len());
        for row in code_rows {
            let expires_at: Option<OffsetDateTime> = row.try_get("expires_at")?;
            let redeemed_at: Option<OffsetDateTime> = row.try_get("redeemed_at")?;
            let status = if redeemed_at.is_some() {
                RedemptionCodeStatus::Redeemed
            } else if expires_at.is_some_and(|at| at <= now) {
                RedemptionCodeStatus::Expired
            } else {
                RedemptionCodeStatus::Active
            };
            codes.push(BusinessRedemptionCodeItem {
                code_id: row.try_get("code_id")?,
                batch_id: row.try_get("batch_id")?,
                amount_minor: row.try_get("amount_minor")?,
                status,
                created_at: row.try_get("created_at")?,
                expires_at,
                redeemed_at,
                redeemed_by_organization_id: row.try_get("redeemed_by")?,
            });
        }

        tx.commit().await?;
        Ok(BusinessRedemptionList {
            batches,
            codes,
            total_codes,
        })
    }
}
