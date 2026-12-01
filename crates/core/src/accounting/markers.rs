//! Evidence-only business events: no fabricated accounting transaction or leg.

use oxsum_verify::accounting::{Context, EventKind, Record, Source};
use uuid::Uuid;

use super::effects::EffectReceipt;
use super::intent::Intent;
use super::{Accounting, AccountingScope, FinancialOp, runtime};
use crate::{WalletError, financial_evidence};

impl Accounting {
    pub(super) async fn marker_in(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        intent: Intent,
        kind: EventKind,
    ) -> Result<EffectReceipt, WalletError> {
        if kind == EventKind::Financial || !intent.legs.is_empty() {
            return Err(runtime::fault(
                "evidence-only event cannot contain money legs",
            ));
        }
        op.lock_customer(scope).await?;
        intent.validate()?;
        let source = Source::new(
            "marker".into(),
            Uuid::new_v5(&Uuid::NAMESPACE_URL, intent.facts.source_key.as_bytes()),
            format!("event/{}", kind as u8),
            0,
            intent.facts.digest().map_err(runtime::fault)?,
        );
        if let Some(receipt) = self.replay_in(op, scope, &source).await? {
            if receipt.record.context.event_kind != kind
                || self.facts_in(op, scope, &receipt.record).await? != intent.facts
            {
                return Err(WalletError::Conflict("marker source differs".into()));
            }
            return Ok(receipt);
        }
        let id = scope.event_id(&intent.facts.source_key);
        let head = financial_evidence::head_in(op, scope).await?;
        let at: time::OffsetDateTime = sqlx::query_scalar("SELECT transaction_timestamp()")
            .fetch_one(op.connection())
            .await?;
        let record = Record::new(
            Context::new(
                scope.deployment,
                scope.business,
                scope.customer,
                scope.generation as u64,
                id,
                head.size,
                kind,
                intent.on.to_julian_day() - 2_440_588,
                i64::try_from(at.unix_timestamp_nanos() / 1000).map_err(runtime::fault)?,
            ),
            source,
            intent.facts.payload().map_err(runtime::fault)?,
            vec![],
            vec![],
        );
        financial_evidence::append_in(op, scope, &record).await?;
        self.bind_facts_in(op, scope, &record, &intent.facts)
            .await?;
        Ok(EffectReceipt {
            record,
            is_new: true,
        })
    }
}
