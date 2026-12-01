//! Server-owned template shapes, frozen digests and typed integer parameters.

use std::collections::{BTreeMap, BTreeSet};

use cala_ledger::tx_template::{
    NewParamDefinition, NewTxTemplate, NewTxTemplateEntry, NewTxTemplateTransaction, ParamDataType,
    TxTemplateValues,
};
use doubleentry::Hash;
use doubleentry::canonical::CanonicalWriter;
use oxsum_verify::accounting::{Direction, Layer, Purpose};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::runtime;
use crate::WalletError;

/// A domain-selected action; clients cannot name arbitrary engine templates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Fund,
    BonusGrant,
    Deduct,
    CreditNote,
    DepositReversal,
    CreditGrant,
    CreditShrink,
    CreditRepay,
    PromoGrant,
    PromoExpiry,
    Reserve,
    Settle,
    RequestCorrection,
    NonplanRefund,
    NonplanRestitution,
    NonplanDispute,
    NonplanChargebackCorrection,
    PlanAccrual,
    PlanPrepay,
    PlanPrepaySettle,
    PlanRecognition,
    InvoiceCorrection,
    PlanDailyVoid,
    PlanUsageCorrection,
    PlanDispute,
    StatementInflow,
    StatementOutflow,
    PlanVoidPaid,
    PlanVoidOpen,
    PlanRefund,
}

pub(crate) const ACTIONS: [Action; 30] = [
    Action::Fund,
    Action::BonusGrant,
    Action::Deduct,
    Action::CreditNote,
    Action::DepositReversal,
    Action::CreditGrant,
    Action::CreditShrink,
    Action::CreditRepay,
    Action::PromoGrant,
    Action::PromoExpiry,
    Action::Reserve,
    Action::Settle,
    Action::RequestCorrection,
    Action::NonplanRefund,
    Action::NonplanRestitution,
    Action::NonplanDispute,
    Action::NonplanChargebackCorrection,
    Action::PlanAccrual,
    Action::PlanPrepay,
    Action::PlanPrepaySettle,
    Action::PlanRecognition,
    Action::InvoiceCorrection,
    Action::PlanDailyVoid,
    Action::PlanUsageCorrection,
    Action::PlanDispute,
    Action::StatementInflow,
    Action::StatementOutflow,
    Action::PlanVoidPaid,
    Action::PlanVoidOpen,
    Action::PlanRefund,
];

/// One fixed template leg; its value is a validated, nonnegative minor amount.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Leg {
    pub(crate) purpose: Purpose,
    pub(crate) layer: Layer,
    pub(crate) direction: Direction,
    pub(crate) amount: &'static str,
}

fn leg(purpose: Purpose, layer: Layer, direction: Direction, amount: &'static str) -> Leg {
    Leg {
        purpose,
        layer,
        direction,
        amount,
    }
}

impl Action {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Fund => "oxsum/fund/v1",
            Self::BonusGrant => "oxsum/bonus-grant/v1",
            Self::Deduct => "oxsum/deduct/v1",
            Self::CreditNote => "oxsum/credit-note/v1",
            Self::DepositReversal => "oxsum/deposit-reversal/v1",
            Self::CreditGrant => "oxsum/credit-grant/v1",
            Self::CreditShrink => "oxsum/credit-shrink/v1",
            Self::CreditRepay => "oxsum/credit-repay/v1",
            Self::PromoGrant => "oxsum/promo-grant/v1",
            Self::PromoExpiry => "oxsum/promo-expiry/v1",
            Self::Reserve => "oxsum/reserve/v1",
            Self::Settle => "oxsum/settle/v1",
            Self::RequestCorrection => "oxsum/request-correction/v1",
            Self::NonplanRefund => "oxsum/nonplan-refund/v1",
            Self::NonplanRestitution => "oxsum/nonplan-restitution/v1",
            Self::NonplanDispute => "oxsum/nonplan-dispute/v1",
            Self::NonplanChargebackCorrection => "oxsum/nonplan-chargeback-correction/v1",
            Self::PlanAccrual => "oxsum/plan-accrual/v1",
            Self::PlanPrepay => "oxsum/plan-prepay/v1",
            Self::PlanPrepaySettle => "oxsum/plan-prepay-settle/v1",
            Self::PlanRecognition => "oxsum/plan-recognition/v1",
            Self::InvoiceCorrection => "oxsum/invoice-correction/v1",
            Self::PlanDailyVoid => "oxsum/plan-daily-void/v1",
            Self::PlanUsageCorrection => "oxsum/plan-usage-correction/v1",
            Self::PlanDispute => "oxsum/plan-dispute/v1",
            Self::StatementInflow => "oxsum/statement-inflow/v1",
            Self::StatementOutflow => "oxsum/statement-outflow/v1",
            Self::PlanVoidPaid => "oxsum/plan-void-paid/v1",
            Self::PlanVoidOpen => "oxsum/plan-void-open/v1",
            Self::PlanRefund => "oxsum/plan-refund/v1",
        }
    }
    pub(crate) fn id(self) -> Uuid {
        Uuid::new_v5(&Uuid::NAMESPACE_URL, self.code().as_bytes())
    }
    pub(crate) fn legs(self) -> Vec<Leg> {
        use Direction::{Credit, Debit};
        use Layer::{Pending, Settled};
        use Purpose::{
            Adjustments, Bonus, Cash, CreditLine, Discounts, Facility, PlanFees, Promo,
            PromoExpiry, Receivables, RefundPayable, UnearnedPlanFees, Usage, Wallet,
        };
        let pair = |debit, credit, amount| {
            vec![
                leg(debit, Settled, Debit, amount),
                leg(credit, Settled, Credit, amount),
            ]
        };
        match self {
            Self::NonplanRefund => [
                pair(Wallet, Cash, "wallet"),
                pair(Adjustments, Cash, "suspense"),
            ]
            .concat(),
            Self::NonplanRestitution => pair(Adjustments, Wallet, "minor"),
            Self::NonplanDispute => [
                pair(Wallet, Cash, "wallet"),
                pair(Adjustments, Cash, "suspense"),
            ]
            .concat(),
            Self::NonplanChargebackCorrection => [
                pair(Wallet, Cash, "wallet"),
                pair(Adjustments, Cash, "suspense"),
            ]
            .concat(),
            Self::PlanAccrual => [
                pair(Receivables, PlanFees, "charge"),
                pair(Discounts, Receivables, "discount"),
                pair(Promo, Receivables, "promo"),
            ]
            .concat(),
            Self::PlanPrepay => pair(Cash, UnearnedPlanFees, "minor"),
            Self::PlanPrepaySettle => pair(UnearnedPlanFees, Receivables, "minor"),
            Self::PlanRecognition => pair(UnearnedPlanFees, PlanFees, "minor"),
            Self::InvoiceCorrection => [
                pair(Receivables, PlanFees, "earned"),
                pair(Receivables, UnearnedPlanFees, "deferred"),
            ]
            .concat(),
            Self::PlanDailyVoid => vec![
                leg(Discounts, Settled, Debit, "earned"),
                leg(UnearnedPlanFees, Settled, Debit, "deferred"),
                leg(Receivables, Settled, Credit, "receivable"),
                leg(RefundPayable, Settled, Credit, "collected"),
            ],
            Self::PlanUsageCorrection => [
                pair(PlanFees, Receivables, "receivable"),
                pair(PlanFees, RefundPayable, "payable"),
            ]
            .concat(),
            Self::PlanDispute => [
                pair(Receivables, Cash, "receivable"),
                pair(RefundPayable, Cash, "payable"),
                pair(Adjustments, Cash, "suspense"),
            ]
            .concat(),
            Self::StatementInflow => [
                pair(Cash, Receivables, "receivable"),
                pair(Cash, RefundPayable, "payable"),
            ]
            .concat(),
            Self::StatementOutflow => [
                pair(Receivables, Cash, "receivable"),
                pair(RefundPayable, Cash, "payable"),
                pair(Adjustments, Cash, "suspense"),
            ]
            .concat(),
            Self::PlanVoidPaid => [
                pair(PlanFees, RefundPayable, "charge"),
                pair(RefundPayable, Discounts, "discount"),
                pair(RefundPayable, Promo, "promo"),
            ]
            .concat(),
            Self::PlanVoidOpen => [
                pair(PlanFees, Receivables, "charge"),
                pair(Receivables, Discounts, "discount"),
                pair(Receivables, Promo, "promo"),
                pair(Receivables, RefundPayable, "collected"),
            ]
            .concat(),
            Self::PlanRefund => vec![
                leg(UnearnedPlanFees, Settled, Debit, "deferred"),
                leg(Discounts, Settled, Debit, "discount_debit"),
                leg(Discounts, Settled, Credit, "discount_credit"),
                leg(RefundPayable, Settled, Debit, "payable"),
                leg(Adjustments, Settled, Debit, "suspense"),
                leg(Receivables, Settled, Debit, "receivable"),
                leg(Cash, Settled, Credit, "cash_credit"),
                leg(Cash, Settled, Debit, "cash_debit"),
            ],
            Self::Fund => [
                pair(Cash, Wallet, "wallet"),
                pair(Cash, CreditLine, "credit"),
            ]
            .concat(),
            Self::BonusGrant => pair(Adjustments, Bonus, "minor"),
            Self::Deduct => [
                pair(Bonus, Adjustments, "bonus"),
                pair(Wallet, Adjustments, "wallet"),
            ]
            .concat(),
            Self::CreditNote => pair(Usage, Wallet, "minor"),
            Self::DepositReversal => pair(Wallet, Cash, "minor"),
            Self::CreditGrant => pair(Facility, CreditLine, "minor"),
            Self::CreditShrink => pair(CreditLine, Facility, "minor"),
            Self::CreditRepay => pair(Cash, CreditLine, "minor"),
            Self::PromoGrant => pair(Adjustments, Promo, "minor"),
            Self::PromoExpiry => pair(Promo, PromoExpiry, "minor"),
            Self::Reserve => [
                (Promo, "promo"),
                (Bonus, "bonus"),
                (Wallet, "wallet"),
                (CreditLine, "credit"),
            ]
            .into_iter()
            .flat_map(|(pool, amount)| {
                [
                    leg(pool, Pending, Debit, amount),
                    leg(Usage, Pending, Credit, amount),
                ]
            })
            .collect(),
            Self::Settle => [
                (Promo, "promo_held", "promo_charged"),
                (Bonus, "bonus_held", "bonus_charged"),
                (Wallet, "wallet_held", "wallet_charged"),
                (CreditLine, "credit_held", "credit_charged"),
            ]
            .into_iter()
            .flat_map(|(pool, held, charged)| {
                [
                    leg(Usage, Pending, Debit, held),
                    leg(pool, Pending, Credit, held),
                    leg(pool, Settled, Debit, charged),
                    leg(Usage, Settled, Credit, charged),
                ]
            })
            .collect(),
            Self::RequestCorrection => [
                (Promo, "promo"),
                (Bonus, "bonus"),
                (Wallet, "wallet"),
                (CreditLine, "credit"),
                (PromoExpiry, "expired_promo"),
            ]
            .into_iter()
            .flat_map(|(pool, amount)| pair(Usage, pool, amount))
            .collect(),
        }
    }
    pub(crate) fn validate(self, amounts: &BTreeMap<String, i64>) -> Result<(), WalletError> {
        let names: BTreeSet<_> = self.legs().iter().map(|leg| leg.amount).collect();
        if names.len() != amounts.len()
            || amounts
                .iter()
                .any(|(name, value)| !names.contains(name.as_str()) || *value < 0)
        {
            return Err(WalletError::InvalidInput(
                "invalid accounting action amounts".into(),
            ));
        }
        for direction in [Direction::Debit, Direction::Credit] {
            self.legs()
                .iter()
                .filter(|leg| leg.direction == direction)
                .try_fold(0i64, |total, leg| total.checked_add(amounts[leg.amount]))
                .ok_or_else(|| {
                    WalletError::InvalidInput("accounting action amount overflow".into())
                })?;
        }
        Ok(())
    }
    pub(crate) fn digest(self) -> Hash {
        let mut writer = CanonicalWriter::new();
        writer
            .str("oxsum/accounting-template/v1")
            .str(self.code())
            .str("params.on")
            .str("params.journal")
            .str("OXSUM_CREDIT_MINOR")
            .u32(1)
            .str("nonzero-only")
            .str("params.amount != decimal('0')")
            .str("Uuid journal; Date on; Uuid account; Decimal amount");
        writer.seq(self.legs().iter(), |writer, leg| {
            writer
                .u8(leg.purpose as u8)
                .u8(leg.layer as u8)
                .u8(leg.direction as u8)
                .str(leg.amount);
        });
        Hash::from_bytes(Sha256::digest(writer.finish()).into())
    }
    pub(crate) fn build(self) -> Result<(NewTxTemplate, TxTemplateValues), WalletError> {
        let legs = self.legs();
        let purposes: BTreeSet<_> = legs.iter().map(|l| l.purpose).collect();
        let amounts: BTreeSet<_> = legs.iter().map(|l| l.amount).collect();
        let mut params = Vec::new();
        for (name, kind) in [
            ("journal", ParamDataType::Uuid),
            ("on", ParamDataType::Date),
        ] {
            params.push(
                NewParamDefinition::builder()
                    .name(name)
                    .r#type(kind)
                    .build()
                    .map_err(runtime::fault)?,
            );
        }
        for purpose in purposes {
            params.push(
                NewParamDefinition::builder()
                    .name(format!("account_{}", purpose as u8))
                    .r#type(ParamDataType::Uuid)
                    .build()
                    .map_err(runtime::fault)?,
            );
        }
        for name in amounts {
            params.push(
                NewParamDefinition::builder()
                    .name(name)
                    .r#type(ParamDataType::Decimal)
                    .build()
                    .map_err(runtime::fault)?,
            );
        }
        let transaction = NewTxTemplateTransaction::builder()
            .effective("params.on")
            .journal_id("params.journal")
            .build()
            .map_err(runtime::fault)?;
        let mut entries = Vec::new();
        for (i, leg) in legs.iter().enumerate() {
            entries.push(
                NewTxTemplateEntry::builder()
                    .entry_type(format!("'{}-{i}'", self.code()))
                    .account_id(format!("params.account_{}", leg.purpose as u8))
                    .layer(match leg.layer {
                        Layer::Settled => "SETTLED",
                        Layer::Pending => "PENDING",
                        _ => "ENCUMBRANCE",
                    })
                    .direction(match leg.direction {
                        Direction::Debit => "DEBIT",
                        _ => "CREDIT",
                    })
                    .units(format!("params.{}", leg.amount))
                    .currency("'OXSUM_CREDIT_MINOR'")
                    .condition(format!("params.{} != decimal('0')", leg.amount))
                    .build()
                    .map_err(runtime::fault)?,
            );
        }
        let values = TxTemplateValues {
            id: self.id().into(),
            version: 1,
            code: self.code().into(),
            params: Some(params.clone().into_iter().map(Into::into).collect()),
            transaction: transaction.clone().into(),
            entries: entries.clone().into_iter().map(Into::into).collect(),
            description: None,
            metadata: None,
        };
        Ok((
            NewTxTemplate::builder()
                .id(self.id())
                .code(self.code())
                .params(params)
                .transaction(transaction)
                .entries(entries)
                .build(),
            values,
        ))
    }
}
