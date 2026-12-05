//! External evidence share link creation, listing, revocation, and resolution.

use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    EvidenceShare, MintedEvidenceShare, ResolvedEvidenceShare, SHARE_DEFAULT_LIFETIME,
    SHARE_MAX_LABEL, SHARE_MAX_LIFETIME, generate_share_token, hash_share_token, invalid,
};
use crate::db::Db;
use crate::error::WalletError;

impl Db {
    /// Mints a share token for a bundle the organization owns. The token is
    /// answered once; only its SHA-256 is stored.
    ///
    /// # Errors
    ///
    /// [`WalletError::NotFound`] for a bundle the organization does not own;
    /// [`WalletError::InvalidInput`] for a label, expiry or download bound
    /// outside the limits.
    pub async fn create_evidence_share(
        &self,
        organization_id: Uuid,
        bundle_id: Uuid,
        label: Option<&str>,
        expires_at: Option<OffsetDateTime>,
        max_downloads: Option<i32>,
        created_by: Option<Uuid>,
    ) -> Result<MintedEvidenceShare, WalletError> {
        let label = label.map(str::trim).filter(|text| !text.is_empty());
        if let Some(label) = label
            && label.chars().count() > SHARE_MAX_LABEL
        {
            return Err(invalid("label must be at most 128 characters"));
        }
        let now = OffsetDateTime::now_utc();
        let expires_at = expires_at.unwrap_or(now + SHARE_DEFAULT_LIFETIME);
        if expires_at <= now {
            return Err(invalid("expiresAt must be in the future"));
        }
        if expires_at > now + SHARE_MAX_LIFETIME {
            return Err(invalid("expiresAt may not be more than 90 days out"));
        }
        if let Some(max) = max_downloads
            && max <= 0
        {
            return Err(invalid("maxDownloads must be positive"));
        }

        let share_id = Uuid::new_v4();
        let token = generate_share_token();
        let created_at: OffsetDateTime = sqlx::query_scalar(
            "INSERT INTO oxsum.evidence_share_tokens \
                 (share_id, bundle_id, organization_id, token_hash, label, \
                  expires_at, max_downloads, created_by) \
             SELECT $1, b.bundle_id, b.organization_id, $2, $3, $4, $5, $6 \
             FROM oxsum.evidence_bundles b \
             WHERE b.bundle_id = $7 AND b.organization_id = $8 \
             RETURNING created_at",
        )
        .bind(share_id)
        .bind(hash_share_token(&token).as_slice())
        .bind(label)
        .bind(expires_at)
        .bind(max_downloads)
        .bind(created_by)
        .bind(bundle_id)
        .bind(organization_id)
        .fetch_optional(self.pool())
        .await?
        .ok_or_else(|| WalletError::NotFound("the bundle does not exist".into()))?;

        Ok(MintedEvidenceShare {
            share: EvidenceShare {
                share_id,
                bundle_id,
                organization_id,
                label: label.map(str::to_owned),
                created_at,
                expires_at,
                max_downloads,
                download_count: 0,
                revoked_at: None,
                last_download_at: None,
            },
            token,
        })
    }

    /// The shares a bundle carries — descriptors only, newest first.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn evidence_shares_of(
        &self,
        organization_id: Uuid,
        bundle_id: Uuid,
    ) -> Result<Vec<EvidenceShare>, WalletError> {
        let rows = sqlx::query(
            "SELECT share_id, bundle_id, label, created_at, expires_at, max_downloads, \
                    download_count, revoked_at, last_download_at \
             FROM oxsum.evidence_share_tokens \
             WHERE organization_id = $1 AND bundle_id = $2 ORDER BY created_at DESC",
        )
        .bind(organization_id)
        .bind(bundle_id)
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|row| {
                Ok(EvidenceShare {
                    share_id: row.try_get("share_id")?,
                    bundle_id: row.try_get("bundle_id")?,
                    organization_id,
                    label: row.try_get("label")?,
                    created_at: row.try_get("created_at")?,
                    expires_at: row.try_get("expires_at")?,
                    max_downloads: row.try_get("max_downloads")?,
                    download_count: row.try_get("download_count")?,
                    revoked_at: row.try_get("revoked_at")?,
                    last_download_at: row.try_get("last_download_at")?,
                })
            })
            .collect()
    }

    /// Revokes every live share on a bundle — the `DELETE` the API maps; an
    /// already-revoked share is idempotent. Returns how many live shares the
    /// call revoked.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn revoke_evidence_shares(
        &self,
        organization_id: Uuid,
        bundle_id: Uuid,
    ) -> Result<u64, WalletError> {
        let result = sqlx::query(
            "UPDATE oxsum.evidence_share_tokens SET revoked_at = now() \
             WHERE organization_id = $1 AND bundle_id = $2 AND revoked_at IS NULL",
        )
        .bind(organization_id)
        .bind(bundle_id)
        .execute(self.pool())
        .await?;
        Ok(result.rows_affected())
    }

    /// Resolves a presented token, consuming one download of its budget.
    /// Expired, revoked, exhausted and unknown tokens all answer `None` —
    /// the caller cannot tell them apart, and a raced download cannot spend
    /// the same remaining budget twice because the check and the increment
    /// are one `UPDATE`.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn resolve_evidence_share(
        &self,
        token: &str,
    ) -> Result<Option<ResolvedEvidenceShare>, WalletError> {
        let row = sqlx::query(
            "UPDATE oxsum.evidence_share_tokens \
             SET download_count = download_count + 1, last_download_at = now() \
             WHERE token_hash = $1 AND revoked_at IS NULL AND expires_at > now() \
               AND (max_downloads IS NULL OR download_count < max_downloads) \
             RETURNING share_id, bundle_id, organization_id",
        )
        .bind(hash_share_token(token).as_slice())
        .fetch_optional(self.pool())
        .await?;
        row.map(|row| {
            Ok(ResolvedEvidenceShare {
                share_id: row.try_get("share_id")?,
                bundle_id: row.try_get("bundle_id")?,
                organization_id: row.try_get("organization_id")?,
            })
        })
        .transpose()
    }
}
