//! Complete customer-attributed chart, independent of individual actors and keys.
use cala_ledger::DebitOrCredit;
use oxsum_verify::accounting::Purpose;

/// Immutable chart attributes used before an account receives funds.
pub(crate) struct ChartAccount {
    pub(crate) purpose: Purpose,
    pub(crate) code: &'static str,
    pub(crate) normal: DebitOrCredit,
    pub(crate) spendable: bool,
}

pub(crate) const CHART: [ChartAccount; 14] = [
    ChartAccount {
        purpose: Purpose::Wallet,
        code: "Liabilities:Wallet",
        normal: DebitOrCredit::Credit,
        spendable: true,
    },
    ChartAccount {
        purpose: Purpose::Bonus,
        code: "Equity:Bonus",
        normal: DebitOrCredit::Credit,
        spendable: true,
    },
    ChartAccount {
        purpose: Purpose::Promo,
        code: "Equity:Promo",
        normal: DebitOrCredit::Credit,
        spendable: true,
    },
    ChartAccount {
        purpose: Purpose::PromoExpiry,
        code: "Equity:PromoExpiry",
        normal: DebitOrCredit::Credit,
        spendable: false,
    },
    ChartAccount {
        purpose: Purpose::CreditLine,
        code: "Liabilities:CreditLine",
        normal: DebitOrCredit::Credit,
        spendable: true,
    },
    ChartAccount {
        purpose: Purpose::Facility,
        code: "Assets:CreditFacility",
        normal: DebitOrCredit::Debit,
        spendable: false,
    },
    ChartAccount {
        purpose: Purpose::Cash,
        code: "Assets:Cash",
        normal: DebitOrCredit::Debit,
        spendable: false,
    },
    ChartAccount {
        purpose: Purpose::Usage,
        code: "Income:Usage",
        normal: DebitOrCredit::Credit,
        spendable: false,
    },
    ChartAccount {
        purpose: Purpose::Adjustments,
        code: "Equity:Adjustments",
        normal: DebitOrCredit::Credit,
        spendable: false,
    },
    ChartAccount {
        purpose: Purpose::Receivables,
        code: "Assets:Receivables",
        normal: DebitOrCredit::Debit,
        spendable: false,
    },
    ChartAccount {
        purpose: Purpose::PlanFees,
        code: "Income:PlanFees",
        normal: DebitOrCredit::Credit,
        spendable: false,
    },
    ChartAccount {
        purpose: Purpose::Discounts,
        code: "Income:Discounts",
        normal: DebitOrCredit::Credit,
        spendable: false,
    },
    ChartAccount {
        purpose: Purpose::UnearnedPlanFees,
        code: "Liabilities:UnearnedPlanFees",
        normal: DebitOrCredit::Credit,
        spendable: false,
    },
    ChartAccount {
        purpose: Purpose::RefundPayable,
        code: "Liabilities:RefundPayable",
        normal: DebitOrCredit::Credit,
        spendable: false,
    },
];
