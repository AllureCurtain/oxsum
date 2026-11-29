//! Bounded request credits preserve the original purchased-credit eligibility.

use std::collections::BTreeMap;

use oxsum_verify::accounting::{
    BusinessFacts, Direction, Layer, Purpose, Record, Reference, ReferenceKind, Source,
};
use time::Date;
use uuid::Uuid;

use super::effects::EffectReceipt;
use super::runtime::{self, Accounting};
use super::templates::Action;
use super::{AccountingScope, FinancialOp};
use crate::WalletError;

impl Accounting {
    /// Only an original fully purchased-credit charge is eligible in this workflow.
    /// Promo, subscription and debt corrections retain their dedicated workflows.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn correct_request_in(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        source: &Source,
        original_event: Uuid,
        original_hash: doubleentry::Hash,
        minor: i64,
        on: Date,
        facts: &BusinessFacts,
    ) -> Result<EffectReceipt, WalletError> {
        let result = self
            .correct_request_inner(
                op,
                scope,
                source,
                original_event,
                original_hash,
                minor,
                on,
                facts,
            )
            .await;
        if result.is_err() {
            op.poison();
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn correct_request_inner(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        source: &Source,
        original_event: Uuid,
        original_hash: doubleentry::Hash,
        minor: i64,
        on: Date,
        facts: &BusinessFacts,
    ) -> Result<EffectReceipt, WalletError> {
        op.lock_customer(scope).await?;
        if source.action != "correct-request" || minor <= 0 {
            return Err(WalletError::InvalidInput(
                "invalid request correction".into(),
            ));
        }
        let json: Option<serde_json::Value> = sqlx::query_scalar("SELECT record_json FROM oxsum.financial_evidence_records WHERE business_id=$1 AND customer_id=$2 AND event_id=$3")
            .bind(scope.business).bind(scope.customer).bind(original_event)
            .fetch_optional(op.connection()).await?;
        let original: Record = serde_json::from_value(
            json.ok_or_else(|| WalletError::NotFound("source charge not found".into()))?,
        )
        .map_err(runtime::fault)?;
        let original = self
            .replay_in(op, scope, &original.source)
            .await?
            .ok_or_else(|| runtime::fault("missing source charge"))?
            .record;
        if original.content_hash().map_err(runtime::fault)? != original_hash
            || original.transactions.len() != 1
            || original.transactions[0].template_code != Action::Settle.code()
        {
            return Err(WalletError::Conflict(
                "source is not the original charge".into(),
            ));
        }
        let original_facts = self.facts_in(op, scope, &original).await?;
        let billing = crate::SettlementRecord::parse(&original_facts.description)
            .ok_or_else(|| WalletError::Conflict("source must be a gateway settlement".into()))?;
        if billing.service.is_some()
            || original_facts.document.is_some()
            || billing
                .subscription
                .as_ref()
                .is_some_and(|s| s.charged_minor > 0)
        {
            return Err(WalletError::Conflict(
                "unsupported correction funding".into(),
            ));
        }
        let mut charged = 0i64;
        for entry in original
            .transactions
            .iter()
            .flat_map(|tx| &tx.entries)
            .filter(|entry| entry.layer == Layer::Settled)
        {
            match (entry.purpose, entry.direction) {
                (Purpose::Wallet, Direction::Debit) => {
                    charged = charged
                        .checked_add(entry.minor)
                        .ok_or_else(|| runtime::fault("source amount overflow"))?
                }
                (Purpose::Usage, Direction::Credit) => {}
                _ => {
                    return Err(WalletError::Conflict(
                        "only fully purchased-credit charges are eligible".into(),
                    ));
                }
            }
        }
        if charged <= 0 || charged != billing.charged {
            return Err(WalletError::Conflict(
                "source charge is not eligible".into(),
            ));
        }
        let reference = Reference::new(
            ReferenceKind::Correction,
            original_event,
            original_hash,
            charged,
            0,
            minor,
            Some(Purpose::Wallet),
        );
        if let Some(replay) = self.replay_in(op, scope, source).await? {
            if replay.record.references != [reference]
                || self.facts_in(op, scope, &replay.record).await? != *facts
            {
                return Err(WalletError::Conflict(
                    "correction intent changed on replay".into(),
                ));
            }
            return Ok(replay);
        }
        let records:Vec<serde_json::Value>=sqlx::query_scalar("SELECT record_json FROM oxsum.financial_evidence_records WHERE business_id=$1 AND customer_id=$2 AND action='correct-request' AND record_json->'references' @> $3::jsonb")
            .bind(scope.business).bind(scope.customer).bind(serde_json::json!([{"kind":"correction","id":original_event}]))
            .fetch_all(op.connection()).await?;
        let mut corrected = 0i64;
        for json in records {
            let record: Record = serde_json::from_value(json).map_err(runtime::fault)?;
            let record = self
                .replay_in(op, scope, &record.source)
                .await?
                .ok_or_else(|| runtime::fault("correction disappeared"))?
                .record;
            for reference in record
                .references
                .iter()
                .filter(|r| r.kind == ReferenceKind::Correction && r.id == original_event)
            {
                if reference.digest != original_hash
                    || reference.purpose != Some(Purpose::Wallet)
                    || reference.reserved_minor != charged
                {
                    return Err(runtime::fault("correction source binding changed"));
                }
                corrected = corrected
                    .checked_add(reference.charged_minor)
                    .ok_or_else(|| runtime::fault("correction overflow"))?;
            }
        }
        if corrected
            .checked_add(minor)
            .is_none_or(|total| total > charged)
        {
            return Err(WalletError::Conflict(
                "correction exceeds original remaining charge".into(),
            ));
        }
        self.post_checked_in(
            op,
            scope,
            source,
            Action::RequestCorrection,
            &BTreeMap::from([
                ("promo".into(), 0),
                ("bonus".into(), 0),
                ("wallet".into(), minor),
                ("credit".into(), 0),
                ("expired_promo".into(), 0),
            ]),
            on,
            facts,
            vec![reference],
        )
        .await
    }
}
