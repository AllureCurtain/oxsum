//! Wire values and fixed discriminants for accounting evidence version 1.
use doubleentry::Hash;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Fixed version-1 EventKind tags, numbered from zero in declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[non_exhaustive]
#[repr(u8)]
pub enum EventKind {
    /// `financial` (canonical tag 0).
    #[serde(rename = "financial")]
    Financial = 0,
    /// `zeroClosure` (canonical tag 1).
    #[serde(rename = "zeroClosure")]
    ZeroClosure = 1,
    /// `usageAnchor` (canonical tag 2).
    #[serde(rename = "usageAnchor")]
    UsageAnchor = 2,
    /// `reportMarker` (canonical tag 3).
    #[serde(rename = "reportMarker")]
    ReportMarker = 3,
    /// `statementMarker` (canonical tag 4).
    #[serde(rename = "statementMarker")]
    StatementMarker = 4,
    /// `manifestMarker` (canonical tag 5).
    #[serde(rename = "manifestMarker")]
    ManifestMarker = 5,
    /// `periodSeal` (canonical tag 6).
    #[serde(rename = "periodSeal")]
    PeriodSeal = 6,
    /// `zeroAdmission` (canonical tag 7).
    #[serde(rename = "zeroAdmission")]
    ZeroAdmission = 7,
}

/// Fixed version-1 Purpose tags, numbered from zero in declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[non_exhaustive]
#[repr(u8)]
pub enum Purpose {
    /// `Liabilities:Wallet` (canonical tag 0).
    #[serde(rename = "Liabilities:Wallet")]
    Wallet = 0,
    /// `Equity:Bonus` (canonical tag 1).
    #[serde(rename = "Equity:Bonus")]
    Bonus = 1,
    /// `Equity:Promo` (canonical tag 2).
    #[serde(rename = "Equity:Promo")]
    Promo = 2,
    /// `Equity:PromoExpiry` (canonical tag 3).
    #[serde(rename = "Equity:PromoExpiry")]
    PromoExpiry = 3,
    /// `Liabilities:CreditLine` (canonical tag 4).
    #[serde(rename = "Liabilities:CreditLine")]
    CreditLine = 4,
    /// `Assets:CreditFacility` (canonical tag 5).
    #[serde(rename = "Assets:CreditFacility")]
    Facility = 5,
    /// `Assets:Cash` (canonical tag 6).
    #[serde(rename = "Assets:Cash")]
    Cash = 6,
    /// `Income:Usage` (canonical tag 7).
    #[serde(rename = "Income:Usage")]
    Usage = 7,
    /// `Equity:Adjustments` (canonical tag 8).
    #[serde(rename = "Equity:Adjustments")]
    Adjustments = 8,
    /// `Assets:Receivables` (canonical tag 9).
    #[serde(rename = "Assets:Receivables")]
    Receivables = 9,
    /// `Income:PlanFees` (canonical tag 10).
    #[serde(rename = "Income:PlanFees")]
    PlanFees = 10,
    /// `Income:Discounts` (canonical tag 11).
    #[serde(rename = "Income:Discounts")]
    Discounts = 11,
    /// `Liabilities:UnearnedPlanFees` (canonical tag 12).
    #[serde(rename = "Liabilities:UnearnedPlanFees")]
    UnearnedPlanFees = 12,
    /// `Liabilities:RefundPayable` (canonical tag 13).
    #[serde(rename = "Liabilities:RefundPayable")]
    RefundPayable = 13,
}

/// Fixed version-1 Owner tags, numbered from zero in declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[non_exhaustive]
#[repr(u8)]
pub enum Owner {
    /// `customer` (canonical tag 0).
    #[serde(rename = "customer")]
    Customer = 0,
    /// `business` (canonical tag 1).
    #[serde(rename = "business")]
    Business = 1,
}

/// Fixed version-1 Layer tags, numbered from zero in declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[non_exhaustive]
#[repr(u8)]
pub enum Layer {
    /// `settled` (canonical tag 0).
    #[serde(rename = "settled")]
    Settled = 0,
    /// `pending` (canonical tag 1).
    #[serde(rename = "pending")]
    Pending = 1,
    /// `encumbrance` (canonical tag 2).
    #[serde(rename = "encumbrance")]
    Encumbrance = 2,
}

/// Fixed version-1 Direction tags, numbered from zero in declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[non_exhaustive]
#[repr(u8)]
pub enum Direction {
    /// `debit` (canonical tag 0).
    #[serde(rename = "debit")]
    Debit = 0,
    /// `credit` (canonical tag 1).
    #[serde(rename = "credit")]
    Credit = 1,
}

/// Fixed version-1 ReferenceKind tags, numbered from zero in declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[non_exhaustive]
#[repr(u8)]
pub enum ReferenceKind {
    /// `hold` (canonical tag 0).
    #[serde(rename = "hold")]
    Hold = 0,
    /// `promoLot` (canonical tag 1).
    #[serde(rename = "promoLot")]
    PromoLot = 1,
    /// `subscription` (canonical tag 2).
    #[serde(rename = "subscription")]
    Subscription = 2,
    /// `operation` (canonical tag 3).
    #[serde(rename = "operation")]
    Operation = 3,
    /// `attempt` (canonical tag 4).
    #[serde(rename = "attempt")]
    Attempt = 4,
    /// `terms` (canonical tag 5).
    #[serde(rename = "terms")]
    Terms = 5,
    /// `usage` (canonical tag 6).
    #[serde(rename = "usage")]
    Usage = 6,
    /// `correction` (canonical tag 7).
    #[serde(rename = "correction")]
    Correction = 7,
    /// `artifact` (canonical tag 8).
    #[serde(rename = "artifact")]
    Artifact = 8,
}

/// Fixed version-1 PayloadSchema tags, numbered from zero in declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[non_exhaustive]
#[repr(u8)]
pub enum PayloadSchema {
    /// `settlement` (canonical tag 0).
    #[serde(rename = "settlement")]
    Settlement = 0,
    /// `financialSource` (canonical tag 1).
    #[serde(rename = "financialSource")]
    FinancialSource = 1,
    /// `usageAnchor` (canonical tag 2).
    #[serde(rename = "usageAnchor")]
    UsageAnchor = 2,
    /// `usageReport` (canonical tag 3).
    #[serde(rename = "usageReport")]
    UsageReport = 3,
    /// `statement` (canonical tag 4).
    #[serde(rename = "statement")]
    Statement = 4,
    /// `evidenceManifest` (canonical tag 5).
    #[serde(rename = "evidenceManifest")]
    EvidenceManifest = 5,
    /// `periodSeal` (canonical tag 6).
    #[serde(rename = "periodSeal")]
    PeriodSeal = 6,
}

/// Version-1 context data; full semantic validation occurs at record verification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct Context {
    /// Fresh deployment identity.
    pub deployment_id: Uuid,
    /// Seller identity.
    pub business_id: Uuid,
    /// Personal or team Organization identity.
    pub customer_id: Uuid,
    /// Positive proof generation.
    pub generation: u64,
    /// Evidence identity, never an invented engine entry.
    pub event_id: Uuid,
    /// Dense zero-based position in the customer stream.
    pub position: u64,
    /// Explicit monetary or evidence-only event kind.
    pub event_kind: EventKind,
    /// Days since 1970-01-01.
    pub booking_day: i32,
    /// Unix microseconds of the recorded database time.
    pub recorded_micros: i64,
}

impl Context {
    /// Construct wire facts; the record validator checks their combined semantics.
    #[allow(clippy::too_many_arguments)] // One explicit argument per frozen wire field.
    pub fn new(
        deployment_id: Uuid,
        business_id: Uuid,
        customer_id: Uuid,
        generation: u64,
        event_id: Uuid,
        position: u64,
        event_kind: EventKind,
        booking_day: i32,
        recorded_micros: i64,
    ) -> Self {
        Self {
            deployment_id,
            business_id,
            customer_id,
            generation,
            event_id,
            position,
            event_kind,
            booking_day,
            recorded_micros,
        }
    }
}

/// Version-1 source data; full semantic validation occurs at record verification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct Source {
    /// Durable domain source kind.
    pub kind: String,
    /// Original source identity.
    pub id: Uuid,
    /// Intentional action on that source.
    pub action: String,
    /// Immutable source revision.
    pub revision: u64,
    /// SHA-256 of normalized immutable intent.
    pub fingerprint: Hash,
}

impl Source {
    /// Construct wire facts; the record validator checks their combined semantics.
    pub fn new(kind: String, id: Uuid, action: String, revision: u64, fingerprint: Hash) -> Self {
        Self {
            kind,
            id,
            action,
            revision,
            fingerprint,
        }
    }
}

/// Version-1 payload data; full semantic validation occurs at record verification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct Payload {
    /// Typed immutable artifact schema.
    pub schema: PayloadSchema,
    /// Supported schema version.
    pub version: u16,
    /// SHA-256 of exact retained canonical artifact bytes.
    pub digest: Hash,
}

impl Payload {
    /// Construct wire facts; the record validator checks their combined semantics.
    pub fn new(schema: PayloadSchema, version: u16, digest: Hash) -> Self {
        Self {
            schema,
            version,
            digest,
        }
    }
}

/// Version-1 entry data; full semantic validation occurs at record verification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct Entry {
    /// Actual Cala entry UUID.
    pub entry_id: Uuid,
    /// Actual dense one-based engine sequence.
    pub ordinal: u32,
    /// Actual Cala account UUID.
    pub account_id: Uuid,
    /// Immutable scoped account purpose.
    pub purpose: Purpose,
    /// Customer or attributed Business ownership.
    pub owner: Owner,
    /// Must be OXSUM_CREDIT_MINOR.
    pub unit: String,
    /// Actual accounting layer.
    pub layer: Layer,
    /// Actual debit or credit direction.
    pub direction: Direction,
    /// Strictly positive exact scale-zero magnitude.
    pub minor: i64,
}

impl Entry {
    /// Construct wire facts; the record validator checks their combined semantics.
    #[allow(clippy::too_many_arguments)] // One explicit argument per frozen wire field.
    pub fn new(
        entry_id: Uuid,
        ordinal: u32,
        account_id: Uuid,
        purpose: Purpose,
        owner: Owner,
        unit: String,
        layer: Layer,
        direction: Direction,
        minor: i64,
    ) -> Self {
        Self {
            entry_id,
            ordinal,
            account_id,
            purpose,
            owner,
            unit,
            layer,
            direction,
            minor,
        }
    }
}

/// Version-1 transaction data; full semantic validation occurs at record verification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct Transaction {
    /// Actual Business journal.
    pub journal_id: Uuid,
    /// Actual Cala transaction UUID.
    pub transaction_id: Uuid,
    /// Server-owned versioned template code.
    pub template_code: String,
    /// Frozen canonical template digest.
    pub template_digest: Hash,
    /// Complete actual entries in engine ordinal order.
    pub entries: Vec<Entry>,
}

impl Transaction {
    /// Construct wire facts; the record validator checks their combined semantics.
    pub fn new(
        journal_id: Uuid,
        transaction_id: Uuid,
        template_code: String,
        template_digest: Hash,
        entries: Vec<Entry>,
    ) -> Self {
        Self {
            journal_id,
            transaction_id,
            template_code,
            template_digest,
            entries,
        }
    }
}

/// Version-1 reference data; full semantic validation occurs at record verification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct Reference {
    /// Reference type.
    pub kind: ReferenceKind,
    /// Original durable identity.
    pub id: Uuid,
    /// Digest of original immutable facts.
    pub digest: Hash,
    /// Original reserved magnitude, zero for nonmonetary references.
    pub reserved_minor: i64,
    /// Released magnitude in this effect.
    pub released_minor: i64,
    /// Settled magnitude in this effect.
    pub charged_minor: i64,
    /// Original pool for a monetary allocation.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub purpose: Option<Purpose>,
}

impl Reference {
    /// Construct wire facts; the record validator checks their combined semantics.
    pub fn new(
        kind: ReferenceKind,
        id: Uuid,
        digest: Hash,
        reserved_minor: i64,
        released_minor: i64,
        charged_minor: i64,
        purpose: Option<Purpose>,
    ) -> Self {
        Self {
            kind,
            id,
            digest,
            reserved_minor,
            released_minor,
            charged_minor,
            purpose,
        }
    }
}

/// Complete canonical event in one customer's evidence stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct Record {
    /// Protocol identifier; unknown protocols fail closed.
    pub protocol: String,
    /// Fixed scope, time and event metadata.
    #[serde(flatten)]
    pub context: Context,
    /// Original durable financial source.
    pub source: Source,
    /// Immutable typed business facts.
    pub payload: Payload,
    /// Complete actual transactions, sorted by transaction UUID bytes.
    pub transactions: Vec<Transaction>,
    /// Original allocations, sorted by kind, UUID bytes and optional purpose.
    pub references: Vec<Reference>,
}

impl Record {
    /// Construct a version-1 record; encoding and verification validate it.
    pub fn new(
        context: Context,
        source: Source,
        payload: Payload,
        transactions: Vec<Transaction>,
        references: Vec<Reference>,
    ) -> Self {
        Self {
            protocol: super::PROTOCOL.into(),
            context,
            source,
            payload,
            transactions,
            references,
        }
    }
}
