//! Reject unknown versions, ambiguous ordering and malformed actual effects.
use std::collections::{BTreeMap, BTreeSet};

use super::{
    Direction, EventKind, Owner, PROTOCOL, PayloadSchema, Purpose, Record, ReferenceKind, UNIT,
};

/// A failed semantic, identity or inclusion check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// Unsupported record or business payload version.
    Unsupported,
    /// Invalid identity, unit, amount, ownership or event shape.
    Shape,
    /// Duplicate identity or noncanonical sequence order.
    Ordering,
    /// Exact per-layer debit and credit totals differ.
    Conservation,
    /// An integer total cannot be represented without overflow.
    Overflow,
    /// Record differs from the caller's retained scope or origin.
    WrongScope,
    /// Canonical hash differs from the independently retained hash.
    Digest,
    /// The leaf does not include at the committed position under this head.
    Inclusion,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "accounting evidence: {self:?}")
    }
}
impl std::error::Error for Error {}

impl Purpose {
    /// Stable account purpose path used by domain source readers.
    pub fn code(self) -> &'static str {
        match self {
            Self::Wallet => "Liabilities:Wallet",
            Self::Bonus => "Equity:Bonus",
            Self::Promo => "Equity:Promo",
            Self::PromoExpiry => "Equity:PromoExpiry",
            Self::CreditLine => "Liabilities:CreditLine",
            Self::Facility => "Assets:CreditFacility",
            Self::Cash => "Assets:Cash",
            Self::Usage => "Income:Usage",
            Self::Adjustments => "Equity:Adjustments",
            Self::Receivables => "Assets:Receivables",
            Self::PlanFees => "Income:PlanFees",
            Self::Discounts => "Income:Discounts",
            Self::UnearnedPlanFees => "Liabilities:UnearnedPlanFees",
            Self::RefundPayable => "Liabilities:RefundPayable",
        }
    }
    /// Ownership does not change when Business accounts are customer-attributed.
    pub fn owner(self) -> Owner {
        match self {
            Self::Wallet | Self::Bonus | Self::Promo | Self::CreditLine => Owner::Customer,
            _ => Owner::Business,
        }
    }
}

pub(super) fn validate(r: &Record) -> Result<(), Error> {
    if r.protocol != PROTOCOL {
        return Err(Error::Unsupported);
    }
    let p = &r.payload;
    let supported = match p.schema {
        PayloadSchema::Settlement => (2..=15).contains(&p.version),
        PayloadSchema::Statement | PayloadSchema::EvidenceManifest => (1..=2).contains(&p.version),
        _ => p.version == 1,
    };
    if !supported {
        return Err(Error::Unsupported);
    }
    let c = &r.context;
    if c.generation == 0
        || c.generation > i64::MAX as u64
        || c.position > i64::MAX as u64
        || [
            c.deployment_id,
            c.business_id,
            c.customer_id,
            c.event_id,
            r.source.id,
        ]
        .iter()
        .any(|id| id.is_nil())
        || r.source.revision > i64::MAX as u64
        || r.source.kind.is_empty()
        || r.source.action.is_empty()
        || r.source.kind.len() > 128
        || r.source.action.len() > 128
    {
        return Err(Error::Shape);
    }
    if (c.event_kind == EventKind::Financial) != !r.transactions.is_empty() {
        return Err(Error::Shape);
    }
    if r.transactions
        .windows(2)
        .any(|pair| pair[0].transaction_id >= pair[1].transaction_id)
    {
        return Err(Error::Ordering);
    }
    let mut entry_ids = BTreeSet::new();
    let mut accounts = BTreeMap::new();
    let journal = r.transactions.first().map(|tx| tx.journal_id);
    for tx in &r.transactions {
        if Some(tx.journal_id) != journal
            || tx.journal_id.is_nil()
            || tx.transaction_id.is_nil()
            || tx.template_code.is_empty()
            || tx.template_code.len() > 128
            || tx.entries.len() < 2
        {
            return Err(Error::Shape);
        }
        let mut totals = BTreeMap::new();
        for (index, e) in tx.entries.iter().enumerate() {
            if e.ordinal as usize != index + 1 || !entry_ids.insert(e.entry_id) {
                return Err(Error::Ordering);
            }
            if e.entry_id.is_nil()
                || e.account_id.is_nil()
                || e.unit != UNIT
                || e.minor <= 0
                || e.owner != e.purpose.owner()
            {
                return Err(Error::Shape);
            }
            if let Some(purpose) = accounts.insert(e.account_id, e.purpose)
                && purpose != e.purpose
            {
                return Err(Error::Shape);
            }
            let total = totals.entry((e.layer, e.direction)).or_insert(0i64);
            *total = total.checked_add(e.minor).ok_or(Error::Overflow)?;
        }
        for layer in [
            super::Layer::Settled,
            super::Layer::Pending,
            super::Layer::Encumbrance,
        ] {
            if totals.get(&(layer, Direction::Debit)).copied().unwrap_or(0)
                != totals
                    .get(&(layer, Direction::Credit))
                    .copied()
                    .unwrap_or(0)
            {
                return Err(Error::Conservation);
            }
        }
    }
    if r.references.windows(2).any(|pair| {
        (pair[0].kind, pair[0].id, pair[0].purpose) >= (pair[1].kind, pair[1].id, pair[1].purpose)
    }) {
        return Err(Error::Ordering);
    }
    for reference in &r.references {
        if reference.id.is_nil()
            || reference.reserved_minor < 0
            || reference.released_minor < 0
            || reference.charged_minor < 0
        {
            return Err(Error::Shape);
        }
        if reference.kind == ReferenceKind::Hold
            && (reference.released_minor > reference.reserved_minor
                || reference.charged_minor > reference.reserved_minor)
        {
            return Err(Error::Shape);
        }
        if (reference.reserved_minor != 0
            || reference.released_minor != 0
            || reference.charged_minor != 0)
            && reference.purpose.is_none()
        {
            return Err(Error::Shape);
        }
    }
    Ok(())
}
