//! Source-bound reservations and closure; aggregate pending balance is insufficient.

use std::collections::BTreeMap;

use oxsum_verify::accounting::{
    BusinessFacts, Direction, Layer, Purpose, Record, Reference, ReferenceKind, Source,
};
use time::Date;

use super::effects::EffectReceipt;
use super::runtime::{self, Accounting};
use super::templates::Action;
use super::{AccountingScope, FinancialOp};
use crate::WalletError;

/// Pinned admission amounts, in the existing promo/bonus/purchased/credit order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pools {
    pub(crate) promo: i64,
    pub(crate) bonus: i64,
    pub(crate) wallet: i64,
    pub(crate) credit: i64,
}

impl Pools {
    pub(crate) fn total(self) -> Result<i64, WalletError> {
        self.rows()
            .iter()
            .try_fold(0i64, |sum, (_, _, value)| {
                if *value < 0 {
                    None
                } else {
                    sum.checked_add(*value)
                }
            })
            .ok_or_else(|| WalletError::InvalidInput("invalid reservation amounts".into()))
    }
    pub(super) fn rows(self) -> [(Purpose, &'static str, i64); 4] {
        [
            (Purpose::Promo, "promo", self.promo),
            (Purpose::Bonus, "bonus", self.bonus),
            (Purpose::Wallet, "wallet", self.wallet),
            (Purpose::CreditLine, "credit", self.credit),
        ]
    }
    fn amounts(self) -> BTreeMap<String, i64> {
        self.rows()
            .into_iter()
            .map(|(_, name, value)| (name.into(), value))
            .collect()
    }
    pub(crate) fn charge(self, actual: i64) -> Result<Self, WalletError> {
        if actual < 0 || actual > self.total()? {
            return Err(WalletError::InvalidInput(
                "charge exceeds original reservation".into(),
            ));
        }
        let promo = actual.min(self.promo);
        let bonus = (actual - promo).min(self.bonus);
        let wallet = (actual - promo - bonus).min(self.wallet);
        let credit = actual - promo - bonus - wallet;
        Ok(Self {
            promo,
            bonus,
            wallet,
            credit,
        })
    }
}

impl Accounting {
    /// Resolve current engine availability; the domain still pins lot/quota eligibility.
    #[cfg(test)]
    pub(crate) async fn split_in(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        minor: i64,
    ) -> Result<Pools, WalletError> {
        if minor < 0 {
            return Err(WalletError::InvalidInput("negative reservation".into()));
        }
        op.lock_customer(scope).await?;
        let promo = self
            .balance_in(op.connection(), scope, Purpose::Promo)
            .await?
            .available
            .min(minor);
        let bonus = self
            .balance_in(op.connection(), scope, Purpose::Bonus)
            .await?
            .available
            .min(minor - promo);
        let wallet = self
            .balance_in(op.connection(), scope, Purpose::Wallet)
            .await?
            .available
            .min(minor - promo - bonus);
        let credit = minor - promo - bonus - wallet;
        if credit
            > self
                .balance_in(op.connection(), scope, Purpose::CreditLine)
                .await?
                .available
        {
            return Err(WalletError::InsufficientFunds);
        }
        let pools = Pools {
            promo,
            bonus,
            wallet,
            credit,
        };
        pools.total()?;
        Ok(pools)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn reserve_in(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        source: &Source,
        pools: Pools,
        on: Date,
        facts: &BusinessFacts,
        references: Vec<Reference>,
    ) -> Result<EffectReceipt, WalletError> {
        if source.action != "reserve" || source.revision != 0 {
            op.poison();
            return Err(runtime::fault(
                "reservation source action/revision mismatch",
            ));
        }
        if let Err(error) = pools.total() {
            op.poison();
            return Err(error);
        }
        self.post_checked_in(
            op,
            scope,
            source,
            Action::Reserve,
            &pools.amounts(),
            on,
            facts,
            references,
        )
        .await
    }

    pub(crate) async fn reservation_in(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        kind: &str,
        id: uuid::Uuid,
    ) -> Result<(Record, Pools), WalletError> {
        op.lock_customer(scope).await?;
        let json:Option<serde_json::Value>=sqlx::query_scalar("SELECT record_json FROM oxsum.financial_evidence_records WHERE business_id=$1 AND customer_id=$2 AND source_kind=$3 AND source_id=$4 AND action='reserve' AND revision=0")
            .bind(scope.business).bind(scope.customer).bind(kind).bind(id).fetch_optional(op.connection()).await?;
        let record: Record =
            serde_json::from_value(json.ok_or_else(|| {
                WalletError::HoldNotFound("original reservation is absent".into())
            })?)
            .map_err(runtime::fault)?;
        let receipt = self
            .replay_in(op, scope, &record.source)
            .await?
            .ok_or_else(|| runtime::fault("original reservation evidence disappeared"))?;
        let mut pools = Pools::default();
        for transaction in &receipt.record.transactions {
            if transaction.template_code != Action::Reserve.code() {
                return Err(runtime::fault(
                    "source is not an original reservation template",
                ));
            }
            for entry in &transaction.entries {
                if entry.layer != Layer::Pending {
                    return Err(runtime::fault("reservation contains settled effects"));
                }
                if entry.direction != Direction::Debit {
                    continue;
                }
                let total = match entry.purpose {
                    Purpose::Promo => &mut pools.promo,
                    Purpose::Bonus => &mut pools.bonus,
                    Purpose::Wallet => &mut pools.wallet,
                    Purpose::CreditLine => &mut pools.credit,
                    _ => return Err(runtime::fault("reservation debits a nonspendable account")),
                };
                *total = total
                    .checked_add(entry.minor)
                    .ok_or_else(|| runtime::fault("original reservation overflow"))?;
            }
        }
        pools.total()?;
        Ok((receipt.record, pools))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn settle_in(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        source: &Source,
        actual: i64,
        on: Date,
        facts: &BusinessFacts,
        references: Vec<Reference>,
    ) -> Result<EffectReceipt, WalletError> {
        let result = self
            .settle_inner(op, scope, source, actual, on, facts, references)
            .await;
        if result.is_err() {
            op.poison();
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn settle_inner(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        source: &Source,
        actual: i64,
        on: Date,
        facts: &BusinessFacts,
        mut references: Vec<Reference>,
    ) -> Result<EffectReceipt, WalletError> {
        if source.action != "settle" || source.revision != 0 {
            return Err(runtime::fault("closure source action/revision mismatch"));
        }
        let (original, held) = self
            .reservation_in(op, scope, &source.kind, source.id)
            .await?;
        let charged = held.charge(actual)?;
        let mut amounts = BTreeMap::new();
        for ((purpose, name, reserved), (_, _, charge)) in
            held.rows().into_iter().zip(charged.rows())
        {
            amounts.insert(format!("{name}_held"), reserved);
            amounts.insert(format!("{name}_charged"), charge);
            if reserved > 0 {
                references.push(Reference::new(
                    ReferenceKind::Hold,
                    original.context.event_id,
                    original.content_hash().map_err(runtime::fault)?,
                    reserved,
                    reserved,
                    charge,
                    Some(purpose),
                ));
            }
        }
        if held.total()? == 0 {
            references.push(Reference::new(
                ReferenceKind::Hold,
                original.context.event_id,
                original.content_hash().map_err(runtime::fault)?,
                0,
                0,
                0,
                None,
            ));
        }
        references.sort_by_key(|reference| (reference.kind, reference.id, reference.purpose));
        self.post_checked_in(
            op,
            scope,
            source,
            Action::Settle,
            &amounts,
            on,
            facts,
            references,
        )
        .await
    }
}
