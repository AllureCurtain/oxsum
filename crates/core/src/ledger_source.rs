//! Scoped actual Cala evidence reads on the caller's connection and snapshot.
//!
//! Every event verifies canonical bytes, immutable business facts, complete engine
//! membership and account/source bindings before a domain reader receives it.

#[cfg(test)]
#[path = "ledger_source/tests.rs"]
mod tests;

use crate::error::StorageError;
use doubleentry::EntryId;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::WalletError;
use crate::accounting::{Accounting, AccountingScope, StoredEvent};

const ENTRY_LIMIT: usize = 20_000;

/// One selected event, retaining an explicit integrity failure for reconciliation.
#[derive(Debug)]
pub(crate) struct SourceEntry {
    pub id: Uuid,
    pub verification: Result<StoredEvent, StorageError>,
}

/// Verify one scoped event without checking out another pool connection.
pub(crate) async fn entry_in(
    connection: &mut PgConnection,
    tenant: &str,
    id: EntryId,
) -> Result<Option<StoredEvent>, StorageError> {
    let scope = AccountingScope::for_tenant_in(connection, tenant)
        .await
        .map_err(storage_error)?;
    Accounting::event_in(connection, scope, *id.as_uuid())
        .await
        .map_err(storage_error)?
        .map(StoredEvent::try_new)
        .transpose()
        .map_err(storage_error)
}

/// Read selected official events. Missing IDs are omitted; corrupt records retain
/// their identity. A database failure aborts the snapshot instead of becoming an
/// apparent accounting exception.
pub(crate) async fn entries_in(
    connection: &mut PgConnection,
    tenant: &str,
    ids: &[Uuid],
) -> Result<Vec<SourceEntry>, StorageError> {
    if ids.len() > ENTRY_LIMIT {
        return Err(StorageError::Malformed(
            "source event limit exceeded".into(),
        ));
    }
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let scope = AccountingScope::for_tenant_in(connection, tenant)
        .await
        .map_err(storage_error)?;
    let present: Vec<Uuid> = sqlx::query_scalar("SELECT event_id FROM oxsum.financial_evidence_records WHERE business_id=$1 AND customer_id=$2 AND event_id=ANY($3) ORDER BY event_id")
        .bind(scope.business).bind(scope.customer).bind(ids).fetch_all(&mut *connection).await?;
    let mut result = Vec::with_capacity(present.len());
    for id in present {
        let verification = match Accounting::event_in(connection, scope, id).await {
            Ok(Some(event)) => StoredEvent::try_new(event).map_err(storage_error),
            Ok(None) => Err(StorageError::Malformed("selected event disappeared".into())),
            Err(error) => Err(storage_error(error)),
        };
        if let Err(StorageError::Database(error)) = verification {
            return Err(error.into());
        }
        result.push(SourceEntry { id, verification });
    }
    Ok(result)
}

fn storage_error(error: WalletError) -> StorageError {
    match error {
        WalletError::Storage(error) => error,
        other => StorageError::Malformed(other.to_string()),
    }
}
