//! Atomic actual-entry projection and durable effect/evidence identity.

use std::collections::BTreeMap;

use cala_ledger::entry::EntryValues;
use cala_ledger::es_entity::errlanes::Fail;
use cala_ledger::posting::{ApplyPostingRejection, PostingRejection};
use cala_ledger::transaction::TransactionValues;
use cala_ledger::tx_template::Params;
use cala_ledger::velocity::error::EnforceVelocityRejection;
use doubleentry::Hash;
use oxsum_verify::accounting::{
    BusinessFacts, Context, Direction, Entry, EventKind, Layer, Record, Reference, Source,
    Transaction,
};
use sqlx::PgConnection;
use time::Date;
use uuid::Uuid;

use super::runtime::{self, Accounting};
use super::templates::Action;
use super::{AccountingScope, FinancialOp, chart, from_decimal, to_decimal};
use crate::{WalletError, financial_evidence};

/// Immutable receipt projected from stored actual facts, including a replay.
pub(crate) struct EffectReceipt {
    pub(crate) record: Record,
    pub(crate) is_new: bool,
}

impl Accounting {
    pub(crate) async fn replay_in(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        source: &Source,
    ) -> Result<Option<EffectReceipt>, WalletError> {
        op.lock_customer(scope).await?;
        let event: Option<Uuid> = sqlx::query_scalar(
            "SELECT event_id FROM oxsum.financial_evidence_records WHERE business_id=$1 \
             AND customer_id=$2 AND source_kind=$3 AND source_id=$4 AND action=$5 AND revision=$6",
        )
        .bind(scope.business)
        .bind(scope.customer)
        .bind(&source.kind)
        .bind(source.id)
        .bind(&source.action)
        .bind(i64::try_from(source.revision).map_err(runtime::fault)?)
        .fetch_optional(op.connection())
        .await?;
        let Some(event) = event else {
            return Ok(None);
        };
        let stored = Self::event_in(op.connection(), scope, event)
            .await?
            .ok_or_else(|| runtime::fault("source event disappeared"))?;
        if stored.record.source != *source {
            return Err(WalletError::Conflict(
                "financial source was reused with different intent".into(),
            ));
        }
        Ok(Some(EffectReceipt {
            record: stored.record,
            is_new: false,
        }))
    }

    /// Read every persisted entry, using the posting connection and no pool checkout.
    pub(super) async fn actual_in(
        connection: &mut PgConnection,
        scope: AccountingScope,
        id: Uuid,
        code: &str,
        digest: Hash,
        on: Date,
    ) -> Result<Transaction, WalletError> {
        let values:serde_json::Value=sqlx::query_scalar("SELECT event->'values' FROM public.cala_transaction_events WHERE id=$1 AND sequence=1 AND event_type='initialized'").bind(id).fetch_one(&mut *connection).await?;
        let values: TransactionValues = serde_json::from_value(values).map_err(runtime::fault)?;
        let template_id: Uuid =
            sqlx::query_scalar("SELECT id FROM public.cala_tx_templates WHERE code=$1")
                .bind(code)
                .fetch_one(&mut *connection)
                .await?;
        if Uuid::from(values.id) != id
            || Uuid::from(values.journal_id) != scope.journal
            || Uuid::from(values.tx_template_id) != template_id
            || values.effective.to_string() != on.to_string()
        {
            return Err(runtime::fault("actual transaction binding mismatch"));
        }
        let rows:Vec<(Uuid,Uuid,Uuid,serde_json::Value,Option<String>)>=sqlx::query_as("SELECT e.id,e.account_id,e.journal_id,v.event->'values',a.purpose FROM public.cala_entries e JOIN public.cala_entry_events v ON v.id=e.id AND v.sequence=1 AND v.event_type='initialized' LEFT JOIN oxsum.accounting_accounts a ON a.account_id=e.account_id AND a.business_id=$2 AND a.customer_id=$3 AND a.journal_id=e.journal_id WHERE e.transaction_id=$1")
            .bind(id).bind(scope.business).bind(scope.customer).fetch_all(&mut *connection).await?;
        let total: i64 =
            sqlx::query_scalar("SELECT count(*) FROM public.cala_entries WHERE transaction_id=$1")
                .bind(id)
                .fetch_one(&mut *connection)
                .await?;
        if total != rows.len() as i64 || rows.len() != values.entry_ids.len() {
            return Err(runtime::fault("actual entry membership is incomplete"));
        }
        let mut entries = Vec::new();
        for (entry_id, account, journal, json, purpose) in rows {
            let actual: EntryValues = serde_json::from_value(json).map_err(runtime::fault)?;
            let purpose = chart::CHART
                .iter()
                .find(|definition| Some(definition.code) == purpose.as_deref())
                .ok_or_else(|| runtime::fault("foreign actual account"))?
                .purpose;
            if Uuid::from(actual.id) != entry_id
                || Uuid::from(actual.account_id) != account
                || Uuid::from(actual.journal_id) != journal
                || journal != scope.journal
                || account != Self::account(scope, purpose)
                || Uuid::from(actual.transaction_id) != id
                || actual.currency != super::UNIT
            {
                return Err(runtime::fault("actual entry identity mismatch"));
            }
            let minor = from_decimal(actual.units)?;
            if minor <= 0 {
                return Err(runtime::fault("actual entry is not a positive integer"));
            }
            entries.push(Entry::new(
                entry_id,
                actual.sequence,
                account,
                purpose,
                purpose.owner(),
                super::UNIT.code().into(),
                match actual.layer {
                    cala_ledger::Layer::Settled => Layer::Settled,
                    cala_ledger::Layer::Pending => Layer::Pending,
                    cala_ledger::Layer::Encumbrance => Layer::Encumbrance,
                },
                match actual.direction {
                    cala_ledger::DebitOrCredit::Debit => Direction::Debit,
                    cala_ledger::DebitOrCredit::Credit => Direction::Credit,
                },
                minor,
            ));
        }
        entries.sort_by_key(|entry| entry.ordinal);
        if entries
            .iter()
            .map(|entry| entry.entry_id)
            .collect::<Vec<_>>()
            != values
                .entry_ids
                .iter()
                .copied()
                .map(Uuid::from)
                .collect::<Vec<_>>()
        {
            return Err(runtime::fault(
                "transaction entry order differs from recorded membership",
            ));
        }
        Ok(Transaction::new(
            scope.journal,
            id,
            code.into(),
            digest,
            entries,
        ))
    }

    /// Only the typed reservation helpers may invoke reserve or settle templates.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn post_in(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        source: &Source,
        action: Action,
        amounts: &BTreeMap<String, i64>,
        on: Date,
        facts: &BusinessFacts,
        references: Vec<Reference>,
    ) -> Result<EffectReceipt, WalletError> {
        if matches!(
            action,
            Action::Reserve | Action::Settle | Action::RequestCorrection
        ) {
            op.poison();
            return Err(runtime::fault(
                "reservation requires original-source validation",
            ));
        }
        self.post_checked_in(op, scope, source, action, amounts, on, facts, references)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn post_checked_in(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        source: &Source,
        action: Action,
        amounts: &BTreeMap<String, i64>,
        on: Date,
        facts: &BusinessFacts,
        references: Vec<Reference>,
    ) -> Result<EffectReceipt, WalletError> {
        let result = self
            .post_inner(op, scope, source, action, amounts, on, facts, references)
            .await;
        if result.is_err() {
            op.poison();
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn post_inner(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        source: &Source,
        action: Action,
        amounts: &BTreeMap<String, i64>,
        on: Date,
        facts: &BusinessFacts,
        references: Vec<Reference>,
    ) -> Result<EffectReceipt, WalletError> {
        op.lock_customer(scope).await?;
        let payload = facts.payload().map_err(runtime::fault)?;
        action.validate(amounts)?;
        if let Some(receipt) = self.replay_in(op, scope, source).await? {
            let expected = action
                .legs()
                .into_iter()
                .filter(|leg| amounts[leg.amount] > 0)
                .collect::<Vec<_>>();
            let entries = receipt
                .record
                .transactions
                .iter()
                .flat_map(|transaction| &transaction.entries)
                .collect::<Vec<_>>();
            if receipt.record.payload != payload
                || receipt.record.references != references
                || receipt.record.transactions.iter().any(|tx| {
                    tx.template_code != action.code() || tx.template_digest != action.digest()
                })
                || entries.len() != expected.len()
                || entries.iter().zip(expected).any(|(entry, leg)| {
                    entry.purpose != leg.purpose
                        || entry.layer != leg.layer
                        || entry.direction != leg.direction
                        || entry.minor != amounts[leg.amount]
                })
            {
                return Err(WalletError::Conflict(
                    "financial payload changed on replay".into(),
                ));
            }
            if self.facts_in(op, scope, &receipt.record).await? != *facts {
                return Err(WalletError::Conflict(
                    "business facts changed on replay".into(),
                ));
            }
            return Ok(receipt);
        }
        if on < time::macros::date!(2026 - 01 - 01) {
            return Err(WalletError::InvalidInput(
                "booking date precedes account opening".into(),
            ));
        }
        let id = scope.effect_id(
            &source.kind,
            source.id,
            &source.action,
            i64::try_from(source.revision).map_err(runtime::fault)?,
        );
        let event_id = scope.event_id(&facts.source_key);
        // The two identity probes and the transaction timestamp share one
        // round trip: the timestamp is fixed at transaction start, so it is
        // the same value here as after the posting (screening v9).
        let (reused, orphan, recorded): (bool, bool, time::OffsetDateTime) = sqlx::query_as(
            "SELECT \
             EXISTS(SELECT 1 FROM oxsum.financial_evidence_records WHERE business_id=$1 AND customer_id=$2 AND event_id=$3), \
             (EXISTS(SELECT 1 FROM public.cala_transactions WHERE id=$4) OR EXISTS(SELECT 1 FROM oxsum.accounting_effects WHERE transaction_id=$4)), \
             transaction_timestamp()",
        )
        .bind(scope.business)
        .bind(scope.customer)
        .bind(event_id)
        .bind(id)
        .fetch_one(op.connection())
        .await?;
        if reused {
            return Err(WalletError::Conflict(
                "evidence key is already bound to another source".into(),
            ));
        }
        if orphan {
            return Err(runtime::fault(
                "effect exists without complete durable evidence",
            ));
        }
        let head = financial_evidence::head_in(op, scope).await?;
        let mut transactions = Vec::new();
        if amounts.values().any(|amount| *amount > 0) {
            let mut params = Params::new();
            params.insert("journal", scope.journal);
            params.insert(
                "on",
                chrono::NaiveDate::from_ymd_opt(
                    on.year(),
                    u32::from(u8::from(on.month())),
                    u32::from(on.day()),
                )
                .ok_or_else(|| runtime::fault("invalid booking date"))?,
            );
            for definition in &chart::CHART {
                params.insert(
                    format!("account_{}", definition.purpose as u8),
                    Self::account(scope, definition.purpose),
                );
            }
            for (name, minor) in amounts {
                params.insert(name.clone(), to_decimal(*minor));
            }
            self.ledger
                .post_transaction_in_op(op.engine_op(), id.into(), action.code(), params)
                .await
                .map_err(|error| match error {
                    Fail::Rejected(PostingRejection::Apply(ApplyPostingRejection::Velocity(
                        EnforceVelocityRejection::LimitExceeded(_),
                    ))) => WalletError::InsufficientFunds,
                    Fail::Transient(_) => WalletError::PoolBusy,
                    other => runtime::fault(other),
                })?;
            let actual = Self::actual_in(
                op.connection(),
                scope,
                id,
                action.code(),
                action.digest(),
                on,
            )
            .await?;
            let expected = action
                .legs()
                .into_iter()
                .filter(|leg| amounts[leg.amount] > 0)
                .collect::<Vec<_>>();
            if actual.entries.len() != expected.len()
                || actual.entries.iter().zip(&expected).any(|(entry, leg)| {
                    entry.purpose != leg.purpose
                        || entry.layer != leg.layer
                        || entry.direction != leg.direction
                        || entry.minor != amounts[leg.amount]
                })
            {
                return Err(runtime::fault(
                    "actual Cala entries differ from the permitted template effect",
                ));
            }
            self.assert_invariants_in(op.connection(), scope).await?;
            sqlx::query("INSERT INTO oxsum.accounting_effects (business_id,customer_id,effect_id,source_kind,source_id,action,revision,fingerprint,template_code,template_digest,transaction_id,journal_id,booking_date) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$3,$11,$12)")
                .bind(scope.business).bind(scope.customer).bind(id).bind(&source.kind).bind(source.id).bind(&source.action).bind(i64::try_from(source.revision).map_err(runtime::fault)?).bind(source.fingerprint.as_bytes().as_slice()).bind(action.code()).bind(action.digest().as_bytes().as_slice()).bind(scope.journal).bind(on).execute(op.connection()).await?;
            // One array insert for every entry row: a round trip per ledger
            // entry was measurable queue time under a hot customer's
            // serialized guard (screening v9).
            let entry_ids: Vec<uuid::Uuid> =
                actual.entries.iter().map(|entry| entry.entry_id).collect();
            let ordinals: Vec<i32> = actual
                .entries
                .iter()
                .map(|entry| i32::try_from(entry.ordinal).map_err(runtime::fault))
                .collect::<Result<_, _>>()?;
            let entry_accounts: Vec<uuid::Uuid> = actual
                .entries
                .iter()
                .map(|entry| entry.account_id)
                .collect();
            sqlx::query("INSERT INTO oxsum.accounting_effect_entries (business_id,customer_id,effect_id,entry_id,ordinal,account_id) \
                SELECT $1,$2,$3,entry_id,ordinal,account_id FROM unnest($4::uuid[], $5::int[], $6::uuid[]) AS u(entry_id, ordinal, account_id)")
                .bind(scope.business).bind(scope.customer).bind(id).bind(&entry_ids).bind(&ordinals).bind(&entry_accounts).execute(op.connection()).await?;
            transactions.push(actual);
        }
        // The admission counters move in the same commit as the entries they
        // project, so a budget or concurrency read can never observe totals
        // the books do not already contain (screening v9).
        self.project_admission_in(
            op.connection(),
            scope,
            &transactions,
            facts.actor.as_deref(),
            on,
        )
        .await?;
        let record = Record::new(
            Context::new(
                scope.deployment,
                scope.business,
                scope.customer,
                scope.generation as u64,
                event_id,
                head.size,
                if transactions.is_empty() && action == Action::Reserve {
                    EventKind::ZeroAdmission
                } else if transactions.is_empty() {
                    EventKind::ZeroClosure
                } else {
                    EventKind::Financial
                },
                on.to_julian_day() - 2_440_588,
                i64::try_from(recorded.unix_timestamp_nanos() / 1000).map_err(runtime::fault)?,
            ),
            source.clone(),
            payload.clone(),
            transactions,
            references,
        );
        financial_evidence::append_in(op, scope, &record).await?;
        self.bind_facts_in(op, scope, &record, facts).await?;
        Ok(EffectReceipt {
            record,
            is_new: true,
        })
    }
}
