//! Downloadable period markers and bounded pages of complete customer history.

use doubleentry::{ConsistencyProof, Hash, InclusionProof, TreeHead};
use serde::{Deserialize, Serialize};

use super::{Error, EvidenceEvent, PeriodSeal};

/// One complete event and inclusion at the export's fixed head.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct EventInclusion {
    /// Canonical record and committed commercial facts.
    pub entry: EvidenceEvent,
    /// Retained record digest.
    pub content_hash: Hash,
    /// Exact dense position in the customer stream.
    #[serde(with = "super::wire::inclusion")]
    pub proof: InclusionProof,
}
impl EventInclusion {
    /// Construct a checked proof row at a specific committed prefix.
    pub fn try_new(
        entry: EvidenceEvent,
        proof: InclusionProof,
        head: &TreeHead,
    ) -> Result<Self, Error> {
        let content_hash = entry.content_hash()?;
        let value = Self {
            entry,
            content_hash,
            proof,
        };
        value.verify(head)?;
        Ok(value)
    }
    /// Verify the complete facts, record hash and position-bound membership.
    pub fn verify(&self, head: &TreeHead) -> Result<(), Error> {
        if self.entry.content_hash()? != self.content_hash {
            return Err(Error::Digest);
        }
        if self.proof.leaf_index != self.entry.record.context.position
            || !self.proof.verify(&self.content_hash, head)
        {
            return Err(Error::Inclusion);
        }
        Ok(())
    }
}

/// Immutable period checkpoint and its evidence-only closure marker.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct PeriodExport {
    /// Exact frozen seal artifact.
    pub seal: PeriodSeal,
    /// The next event after the covered prefix.
    pub marker: EventInclusion,
    /// Empty genesis requires no consistency proof; every other prefix does.
    #[serde(with = "super::wire::optional_consistency")]
    pub prefix: Option<ConsistencyProof>,
    /// Committed head including the marker; independently retain or authenticate it.
    pub head: TreeHead,
}
impl PeriodExport {
    /// Construct a checked immutable closure export.
    pub fn try_new(
        seal: PeriodSeal,
        marker: EventInclusion,
        prefix: Option<ConsistencyProof>,
        head: TreeHead,
    ) -> Result<Self, Error> {
        let value = Self {
            seal,
            marker,
            prefix,
            head,
        };
        value.verify(&value.seal.ledger, &value.head)?;
        Ok(value)
    }
    /// Check against explicit external trust inputs. This establishes checkpoint
    /// attestation; full balance recomputation additionally needs covered history.
    pub fn verify(&self, expected_origin: &str, expected_head: &TreeHead) -> Result<(), Error> {
        if self.seal.ledger != expected_origin {
            return Err(Error::WrongScope);
        }
        if &self.head != expected_head {
            return Err(Error::Inclusion);
        }
        self.marker.verify(&self.head)?;
        self.seal.verify_marker(
            &self.marker.entry,
            &self.marker.proof,
            self.prefix.as_ref(),
            &self.head,
        )
    }
}

/// A contiguous bounded page from a retained customer prefix.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct EventPage {
    /// Deployment, Business, customer and generation identity.
    pub origin: String,
    /// Fixed prefix shared by every page in this export.
    pub head: TreeHead,
    /// First included dense position.
    pub start: u64,
    /// First position for the next page; absent only at the end of the prefix.
    pub next: Option<u64>,
    /// Complete events in dense order with their inclusion proofs.
    pub entries: Vec<EventInclusion>,
}
impl EventPage {
    /// Construct a contiguous page and check its complete membership.
    pub fn try_new(
        origin: String,
        head: TreeHead,
        start: u64,
        entries: Vec<EventInclusion>,
    ) -> Result<Self, Error> {
        let end = start
            .checked_add(entries.len() as u64)
            .ok_or(Error::Overflow)?;
        let value = Self {
            origin,
            head,
            start,
            next: (end < head.size).then_some(end),
            entries,
        };
        value.verify(&value.origin, &head)?;
        Ok(value)
    }
    /// Validate page continuity, scope and proof membership at a retained head.
    pub fn verify(&self, origin: &str, head: &TreeHead) -> Result<(), Error> {
        if self.origin != origin || &self.head != head {
            return Err(Error::WrongScope);
        }
        let end = self
            .start
            .checked_add(self.entries.len() as u64)
            .ok_or(Error::Overflow)?;
        if self.entries.len() > 256
            || end > head.size
            || self.next != (end < head.size).then_some(end)
            || (end < head.size && self.entries.is_empty())
        {
            return Err(Error::Shape);
        }
        for (offset, event) in self.entries.iter().enumerate() {
            if event.entry.record.origin() != origin
                || event.entry.record.context.position != self.start + offset as u64
            {
                return Err(Error::WrongScope);
            }
            event.verify(head)?;
        }
        Ok(())
    }
}
