//! Cala-independent customer accounting evidence, protocol version 1.
//!
//! Encoding and inclusion establish recorded facts. They do not establish
//! provider truth, external payment finality, or a complete account history.
//! Balance recomputation requires all covered records or a trusted checkpoint.

mod encoding;
mod event;
mod export;
mod facts;
mod inclusion;
mod record;
mod seal;
mod types;
mod validation;
mod view;

pub use event::EvidenceEvent;
pub use export::{EventInclusion, EventPage, PeriodExport};
pub use facts::BusinessFacts;
pub use inclusion::Inclusion;
pub use record::verify_record;
pub use seal::{BalanceCheckpoint, PeriodSeal, UsageDayCheckpoint};
pub use types::{
    Context, Direction, Entry, EventKind, Layer, Owner, Payload, PayloadSchema, Purpose, Record,
    Reference, ReferenceKind, Source, Transaction,
};
pub use validation::Error;
pub use view::{EventView, PostingView};

/// Distinct protocol identifier and SHA-256 domain.
pub const PROTOCOL: &str = "oxsum/accounting-evidence/v1";
/// One engine unit is one integer credit minor unit.
pub const UNIT: &str = "OXSUM_CREDIT_MINOR";

#[cfg(test)]
mod tests;

mod wire;
