//! Scoped actual-effect reads on the caller's connection or snapshot.

use oxsum_verify::accounting::{EvidenceEvent, Record};
use sqlx::PgConnection;
use uuid::Uuid;

use super::runtime::{self, Accounting};
use super::{AccountingScope, templates};
use crate::WalletError;

impl Accounting {
    /// Read a complete event, rejecting changed canonical bytes, missing facts,
    /// missing entry links and any discrepancy with authoritative Cala entries.
    /// No pool checkout and no mutation can occur on this path.
    pub(crate) async fn event_in(
        connection: &mut PgConnection,
        scope: AccountingScope,
        event: Uuid,
    ) -> Result<Option<EvidenceEvent>, WalletError> {
        let row: Option<(serde_json::Value, Vec<u8>, Vec<u8>)> = sqlx::query_as(
            "SELECT record_json,canonical_record,digest FROM oxsum.financial_evidence_records \
             WHERE business_id=$1 AND customer_id=$2 AND event_id=$3",
        )
        .bind(scope.business)
        .bind(scope.customer)
        .bind(event)
        .fetch_optional(&mut *connection)
        .await?;
        let Some((json, canonical, digest)) = row else {
            return Ok(None);
        };
        let record: Record = serde_json::from_value(json).map_err(runtime::fault)?;
        if record.context.event_id != event
            || record.context.deployment_id != scope.deployment
            || record.context.business_id != scope.business
            || record.context.customer_id != scope.customer
            || record.context.generation != scope.generation as u64
            || record.canonical_bytes().map_err(runtime::fault)? != canonical
            || record
                .content_hash()
                .map_err(runtime::fault)?
                .as_bytes()
                .as_slice()
                != digest
        {
            return Err(runtime::fault(
                "stored event scope, identity or canonical bytes differ",
            ));
        }
        let linked: Vec<Uuid> = sqlx::query_scalar(
            "SELECT effect_id FROM oxsum.financial_evidence_effects \
             WHERE business_id=$1 AND customer_id=$2 AND event_id=$3 ORDER BY ordinal",
        )
        .bind(scope.business)
        .bind(scope.customer)
        .bind(event)
        .fetch_all(&mut *connection)
        .await?;
        if linked
            != record
                .transactions
                .iter()
                .map(|tx| tx.transaction_id)
                .collect::<Vec<_>>()
            || record.transactions.len() > 1
        {
            return Err(runtime::fault("event effect membership differs"));
        }
        let effect_id = scope.effect_id(
            &record.source.kind,
            record.source.id,
            &record.source.action,
            i64::try_from(record.source.revision).map_err(runtime::fault)?,
        );
        let on = time::Date::from_julian_day(
            2_440_588i32
                .checked_add(record.context.booking_day)
                .ok_or_else(|| runtime::fault("event date overflow"))?,
        )
        .map_err(runtime::fault)?;
        for transaction in &record.transactions {
            let action = templates::ACTIONS
                .into_iter()
                .find(|action| action.code() == transaction.template_code)
                .ok_or_else(|| runtime::fault("unknown event template"))?;
            if transaction.template_digest != action.digest()
                || transaction.transaction_id != effect_id
            {
                return Err(runtime::fault(
                    "event template or transaction identity differs",
                ));
            }
            let matches: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM oxsum.accounting_effects WHERE business_id=$1 \
                 AND customer_id=$2 AND effect_id=$3 AND transaction_id=$3 AND journal_id=$4 \
                 AND source_kind=$5 AND source_id=$6 AND action=$7 AND revision=$8 \
                 AND fingerprint=$9 AND template_code=$10 AND template_digest=$11 AND booking_date=$12)",
            ).bind(scope.business).bind(scope.customer).bind(effect_id).bind(scope.journal)
                .bind(&record.source.kind).bind(record.source.id).bind(&record.source.action)
                .bind(i64::try_from(record.source.revision).map_err(runtime::fault)?)
                .bind(record.source.fingerprint.as_bytes().as_slice()).bind(action.code())
                .bind(action.digest().as_bytes().as_slice()).bind(on)
                .fetch_one(&mut *connection).await?;
            if !matches {
                return Err(runtime::fault("event source effect differs"));
            }
            let actual = Self::actual_in(
                connection,
                scope,
                effect_id,
                action.code(),
                action.digest(),
                on,
            )
            .await?;
            if actual != *transaction {
                return Err(runtime::fault("event differs from actual Cala entries"));
            }
            let entries: Vec<(Uuid, i32, Uuid)> = sqlx::query_as(
                "SELECT entry_id,ordinal,account_id FROM oxsum.accounting_effect_entries \
                 WHERE business_id=$1 AND customer_id=$2 AND effect_id=$3 ORDER BY ordinal",
            )
            .bind(scope.business)
            .bind(scope.customer)
            .bind(effect_id)
            .fetch_all(&mut *connection)
            .await?;
            let expected = actual
                .entries
                .iter()
                .map(|entry| {
                    Ok((
                        entry.entry_id,
                        i32::try_from(entry.ordinal).map_err(runtime::fault)?,
                        entry.account_id,
                    ))
                })
                .collect::<Result<Vec<_>, WalletError>>()?;
            if entries != expected {
                return Err(runtime::fault("event entry links differ"));
            }
        }
        if record.transactions.is_empty() {
            let orphan: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM public.cala_transactions WHERE id=$1) \
                 OR EXISTS(SELECT 1 FROM oxsum.accounting_effects WHERE effect_id=$1)",
            )
            .bind(effect_id)
            .fetch_one(&mut *connection)
            .await?;
            if orphan {
                return Err(runtime::fault("evidence-only event has an engine effect"));
            }
        }
        let facts = Self::facts_on(connection, scope, &record).await?;
        if event != scope.event_id(&facts.source_key) {
            return Err(runtime::fault("event identity differs from its scoped key"));
        }
        Ok(Some(
            EvidenceEvent::try_new(record, facts).map_err(runtime::fault)?,
        ))
    }
}
