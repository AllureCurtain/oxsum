//! Non-default integration fixtures for retained and deliberately orphaned effects.
//!
//! No route or worker uses these functions. They exercise production posting and
//! evidence without inventing a public arbitrary-posting financial operation.

use doubleentry::{EntryId, Hash, IdempotencyKey};
use oxsum_verify::accounting::{Direction, EventView, Layer, Purpose};
use sqlx::PgPool;
use time::Date;

use super::{
    AccountingScope, Action, FinancialOp, Intent, IntentLeg, ProcessAccounting, runtime, templates,
};
use crate::WalletError;

/// Post an allowed template's exact legs on the caller's hook-capable operation.
/// This intentionally omits commercial source rows to test orphan detection.
#[allow(clippy::too_many_arguments)]
pub async fn post_in(
    pool: &PgPool,
    op: &mut FinancialOp,
    tenant: &str,
    key: &str,
    on: Date,
    legs: &[(Purpose, Layer, Direction, i64)],
    reverses: Option<EntryId>,
) -> Result<(EntryId, Hash), WalletError> {
    let runtime = ProcessAccounting::existing(pool).await?;
    let scope = AccountingScope::for_tenant_in(op.connection(), tenant).await?;
    let id = EntryId::from_uuid(scope.event_id(key));
    let mut intent = Intent::new(
        id,
        IdempotencyKey::new(key.as_bytes().to_vec()).map_err(runtime::fault)?,
        on,
    );
    if let Some(original) = reverses {
        let record = super::Accounting::event_in(op.connection(), scope, *original.as_uuid())
            .await?
            .ok_or_else(|| runtime::fault("fixture original absent"))?;
        intent.facts.reverses = Some(*original.as_uuid());
        intent.facts.original_booking_day = Some(record.record.context.booking_day);
    }
    intent.legs = legs
        .iter()
        .map(|&(purpose, layer, direction, minor)| IntentLeg {
            purpose,
            valid_binding: true,
            layer,
            direction,
            minor,
        })
        .collect();
    let action = templates::ACTIONS
        .into_iter()
        .filter(|action| {
            !matches!(
                action,
                Action::Reserve | Action::Settle | Action::RequestCorrection
            )
        })
        .find(|action| intent.amounts(*action).is_ok())
        .ok_or_else(|| runtime::fault("fixture does not match a permitted template"))?;
    intent.action = Some(action);
    let effect = runtime.accounting.post_intent_in(op, scope, intent).await?;
    Ok((id, effect.record.content_hash().map_err(runtime::fault)?))
}

/// Reverse an existing verified effect with a new scoped source and actual entries.
/// Only source shapes expressible by the fixed production templates are supported.
pub async fn reverse(
    pool: &PgPool,
    tenant: &str,
    original: EntryId,
    key: &str,
    on: Date,
) -> Result<EntryId, WalletError> {
    let mut op = FinancialOp::begin(pool).await?;
    let scope = AccountingScope::for_tenant_in(op.connection(), tenant).await?;
    op.lock_customer(scope).await?;
    let event = super::Accounting::event_in(op.connection(), scope, *original.as_uuid())
        .await?
        .ok_or_else(|| runtime::fault("fixture original absent"))?;
    let view = EventView::try_new(event).map_err(runtime::fault)?;
    let legs = view
        .event()
        .record
        .transactions
        .iter()
        .flat_map(|tx| &tx.entries)
        .map(|entry| {
            Ok((
                entry.purpose,
                entry.layer,
                match entry.direction {
                    Direction::Debit => Direction::Credit,
                    Direction::Credit => Direction::Debit,
                    _ => return Err(runtime::fault("unknown direction")),
                },
                entry.minor,
            ))
        })
        .collect::<Result<Vec<_>, WalletError>>()?;
    let (id, _) = post_in(pool, &mut op, tenant, key, on, &legs, Some(original)).await?;
    op.commit().await?;
    Ok(id)
}

/// Record a real zero-money admission for a closure-focused fixture.
/// The production reservation adapter still supplies source identity and evidence.
pub async fn reserve_zero(
    pool: &PgPool,
    tenant: &str,
    key: &str,
    actor: Option<&str>,
    on: Date,
) -> Result<(), WalletError> {
    let runtime = ProcessAccounting::existing(pool).await?;
    let scope = AccountingScope::for_tenant_in(&mut *pool.acquire().await?, tenant).await?;
    let mut op = FinancialOp::for_customer(pool, scope.customer).await?;
    let mut intent = Intent::new(
        EntryId::from_uuid(scope.event_id(key)),
        IdempotencyKey::new(key.as_bytes().to_vec()).map_err(runtime::fault)?,
        on,
    )
    .for_action(Action::Reserve);
    intent.facts.actor = actor.map(str::to_owned);
    runtime
        .accounting
        .post_intent_in(&mut op, scope, intent)
        .await?;
    op.commit().await?;
    Ok(())
}
