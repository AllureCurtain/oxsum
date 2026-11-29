//! Read-only compatibility checks before accepting a stored engine binding.

use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::runtime::{self, Accounting, control_id, limit_id};
use super::{AccountingScope, chart, templates};
use crate::WalletError;

impl Accounting {
    /// Runtime credentials validate existing definitions without repairing them.
    pub(super) async fn validate_runtime_in(
        &self,
        conn: &mut PgConnection,
    ) -> Result<(), WalletError> {
        let valid: bool = sqlx::query_scalar(
            "SELECT count(*)=1 AND bool_and(engine_version='cala/0.37.0' AND \
             layout_version=1 AND binary_generation=1 AND unit='OXSUM_CREDIT_MINOR' \
             AND readiness='ready') FROM oxsum.accounting_runtime",
        )
        .fetch_one(&mut *conn)
        .await?;
        if !valid {
            return Err(runtime::fault("absent or incompatible accounting runtime"));
        }
        let legacy: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM pg_namespace WHERE left(nspname,7)='ledger_')",
        )
        .fetch_one(&mut *conn)
        .await?;
        if legacy {
            return Err(runtime::fault("legacy ledger layout is incompatible"));
        }
        for action in templates::ACTIONS {
            let stored: Option<serde_json::Value> = sqlx::query_scalar(
                "SELECT e.event->'values' FROM public.cala_tx_template_events e \
                 JOIN public.cala_tx_templates t ON t.id=e.id WHERE t.code=$1 \
                 ORDER BY e.sequence DESC LIMIT 1",
            )
            .bind(action.code())
            .fetch_optional(&mut *conn)
            .await?;
            let (_, expected) = action.build()?;
            if stored != Some(serde_json::to_value(expected).map_err(runtime::fault)?) {
                return Err(runtime::fault(
                    "installed template differs from the versioned code",
                ));
            }
        }
        let limit: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT event->'values' FROM public.cala_velocity_limit_events WHERE id=$1 \
             ORDER BY sequence DESC LIMIT 1",
        )
        .bind(limit_id())
        .fetch_optional(&mut *conn)
        .await?;
        let expected_limit = json!({
            "id": limit_id(), "name": "oxsum available credits v1",
            "description": "No negative settled plus pending credit; source reservation checks remain mandatory",
            "window": [], "condition": null, "currency": null, "params": null,
            "limit": { "timestamp_source": null, "balance": [{
                "limit_type": "available", "layer": "PENDING", "amount": "decimal('0')",
                "enforcement_direction": "DEBIT", "start": "timestamp('1970-01-01T00:00:00Z')", "end": null
            }] }
        });
        let control: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT event->'values' FROM public.cala_velocity_control_events WHERE id=$1 \
             ORDER BY sequence DESC LIMIT 1",
        )
        .bind(control_id())
        .fetch_optional(&mut *conn)
        .await?;
        let expected_control = json!({
            "id": control_id(), "name": "oxsum spendable pools v1",
            "description": "Installed before any funding", "condition": null,
            "enforcement": {"action": "reject"}
        });
        let limits: Vec<Uuid> = sqlx::query_scalar(
            "SELECT velocity_limit_id FROM public.cala_velocity_control_limits \
             WHERE velocity_control_id=$1 ORDER BY velocity_limit_id",
        )
        .bind(control_id())
        .fetch_all(&mut *conn)
        .await?;
        if limit != Some(expected_limit)
            || control != Some(expected_control)
            || limits != [limit_id()]
        {
            return Err(runtime::fault(
                "installed available control differs from versioned code",
            ));
        }
        Ok(())
    }

    pub(super) async fn validate_account_in(
        &self,
        conn: &mut PgConnection,
        scope: AccountingScope,
        definition: &chart::ChartAccount,
    ) -> Result<(), WalletError> {
        let account = Self::account(scope, definition.purpose);
        let stored: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT event->'values' FROM public.cala_account_events WHERE id=$1 \
             ORDER BY sequence DESC LIMIT 1",
        )
        .bind(account)
        .fetch_optional(&mut *conn)
        .await?;
        let expected = json!({
            "id": account, "version": 1,
            "code": format!("{}/{}/{}", scope.business, scope.customer, definition.code),
            "name": definition.code, "normal_balance_type": definition.normal,
            "status": "active", "external_id": null, "description": null, "metadata": null,
            "config": {"is_account_set": false, "eventually_consistent": false}
        });
        if stored != Some(expected) {
            return Err(runtime::fault(
                "engine account differs from its immutable binding",
            ));
        }
        if definition.spendable {
            let values: Vec<serde_json::Value> = sqlx::query_scalar(
                "SELECT values FROM public.cala_velocity_account_controls WHERE account_id=$1",
            )
            .bind(account)
            .fetch_all(conn)
            .await?;
            let expected = json!({
                "account_id": account, "control_id": control_id(), "condition": null,
                "enforcement": {"action": "reject"}, "velocity_limits": [{
                    "limit_id": limit_id(), "condition": null, "currency": null, "window": [],
                    "limit": {"timestamp_source": null, "balance": [{
                        "layer": "Pending", "amount": "0", "enforcement_direction": "debit",
                        "start": "1970-01-01T00:00:00Z", "end": null
                    }]}
                }]
            });
            if values != [expected] {
                return Err(runtime::fault(
                    "spendable account has incompatible native controls",
                ));
            }
        }
        Ok(())
    }
}
