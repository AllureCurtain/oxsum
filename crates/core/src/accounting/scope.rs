//! Immutable database identity after the domain has authorized a customer.

use sqlx::PgConnection;
use uuid::Uuid;

use crate::error::WalletError;

/// A bound scope, never constructed from caller-selected engine UUIDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AccountingScope {
    pub(crate) deployment: Uuid,
    pub(crate) business: Uuid,
    pub(crate) customer: Uuid,
    pub(crate) journal: Uuid,
    pub(crate) generation: i64,
}

impl AccountingScope {
    /// The caller must first acquire the existing organization authority guard.
    /// This resolves immutable accounting identity, not user permission.
    pub(crate) async fn resolve_in(
        conn: &mut PgConnection,
        business: Uuid,
        customer: Uuid,
    ) -> Result<Self, WalletError> {
        let row: Option<(Uuid, Uuid, i64)> = sqlx::query_as(
            "SELECT r.deployment_id, r.journal_id, r.generation \
             FROM oxsum.accounting_runtime r \
             JOIN oxsum.customer_profiles c ON c.business_id = r.business_id \
             WHERE r.business_id = $1 AND c.organization_id = $2 \
               AND r.engine_version = 'cala/0.37.0' AND r.layout_version = 1 \
               AND r.unit = 'OXSUM_CREDIT_MINOR' AND r.binary_generation = 1 AND r.readiness = 'ready'",
        )
        .bind(business)
        .bind(customer)
        .fetch_optional(conn)
        .await?;
        let (deployment, journal, generation) = row.ok_or_else(|| {
            WalletError::InvalidInput("accounting scope is absent or incompatible".into())
        })?;
        Ok(Self {
            deployment,
            business,
            customer,
            journal,
            generation,
        })
    }

    /// Domain-separated transaction identity includes the entire source scope.
    pub(crate) fn effect_id(&self, kind: &str, source: Uuid, action: &str, revision: i64) -> Uuid {
        let mut name = b"oxsum/accounting-effect/v1".to_vec();
        name.extend_from_slice(self.business.as_bytes());
        name.extend_from_slice(self.customer.as_bytes());
        name.extend_from_slice(&self.generation.to_le_bytes());
        name.extend_from_slice(&(kind.len() as u64).to_le_bytes());
        name.extend_from_slice(kind.as_bytes());
        name.extend_from_slice(source.as_bytes());
        name.extend_from_slice(&(action.len() as u64).to_le_bytes());
        name.extend_from_slice(action.as_bytes());
        name.extend_from_slice(&revision.to_le_bytes());
        Uuid::new_v5(&self.deployment, &name)
    }
}
