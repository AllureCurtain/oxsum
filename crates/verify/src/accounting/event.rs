//! Explicit wire envelope for an evidence event and its committed facts.

use doubleentry::Hash;
use serde::{Deserialize, Serialize};

use super::{BusinessFacts, Error, PROTOCOL, Record};

/// A customer evidence event. Engine identities occur only in the record's
/// transactions; a zero-money event has none. This cannot decode as a legacy
/// doubleentry entry and does not synthesize one for verification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct EvidenceEvent {
    /// Explicit protocol identifier; unknown identifiers fail verification.
    pub protocol: String,
    /// Actual scoped engine effects and source references.
    pub record: Record,
    /// Immutable facts whose canonical digest is bound by `record.payload`.
    pub facts: BusinessFacts,
}

impl EvidenceEvent {
    /// Validate the facts and canonical record before exposing the envelope.
    pub fn try_new(record: Record, facts: BusinessFacts) -> Result<Self, Error> {
        let event = Self {
            protocol: PROTOCOL.into(),
            record,
            facts,
        };
        event.content_hash()?;
        Ok(event)
    }

    /// Recompute the record hash after checking the exact facts commitment.
    pub fn content_hash(&self) -> Result<Hash, Error> {
        if self.protocol != PROTOCOL {
            return Err(Error::Unsupported);
        }
        self.facts.verify(&self.record)?;
        self.record.content_hash()
    }
}
