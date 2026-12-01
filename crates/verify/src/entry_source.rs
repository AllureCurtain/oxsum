//! Explicit protocol dispatch for pure readers of new and retained artifacts.

use doubleentry::{Description, DocumentRef, EntryId, Hash, InclusionProof, TreeHead};
use serde::{Deserialize, Deserializer};
use time::Date;

use crate::accounting::{EventView, PROTOCOL};
use crate::legacy;

#[derive(Clone)]
pub(crate) enum Source {
    Accounting(Box<EventView>),
    Legacy(Box<legacy::Source>),
}
impl<'de> Deserialize<'de> for Source {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        match value.get("protocol") {
            Some(protocol) if protocol.as_str() == Some(PROTOCOL) => serde_json::from_value(value)
                .map(Self::Accounting)
                .map_err(serde::de::Error::custom),
            Some(_) => Err(serde::de::Error::custom(
                "unsupported accounting evidence protocol",
            )),
            None => serde_json::from_value(value)
                .map(Self::Legacy)
                .map_err(serde::de::Error::custom),
        }
    }
}
impl Source {
    pub(crate) fn adopt_verified(&self, hash: Hash) -> Result<Verified, ()> {
        match self {
            Self::Accounting(event) if event.content_hash() == hash => {
                Ok(Verified::Accounting(event.clone()))
            }
            Self::Accounting(_) => Err(()),
            Self::Legacy(source) => legacy::verify(source, hash)
                .map(Box::new)
                .map(Verified::Legacy),
        }
    }
    pub(crate) fn id(&self) -> EntryId {
        match self {
            Self::Accounting(entry) => entry.id(),
            Self::Legacy(entry) => entry.id(),
        }
    }
}

pub(crate) enum Verified {
    Accounting(Box<EventView>),
    Legacy(Box<legacy::Verified>),
}
impl Verified {
    pub(crate) fn content_hash(&self) -> Hash {
        match self {
            Self::Accounting(e) => e.content_hash(),
            Self::Legacy(e) => e.content_hash(),
        }
    }
    pub(crate) fn description(&self) -> &Description {
        match self {
            Self::Accounting(e) => e.description(),
            Self::Legacy(e) => e.description(),
        }
    }
    pub(crate) fn document(&self) -> Option<&DocumentRef> {
        match self {
            Self::Accounting(e) => e.document(),
            Self::Legacy(e) => e.document(),
        }
    }
    pub(crate) fn booking_date(&self) -> Date {
        match self {
            Self::Accounting(e) => e.booking_date(),
            Self::Legacy(e) => e.booking_date(),
        }
    }
    pub(crate) fn includes(&self, proof: &InclusionProof, head: &TreeHead) -> bool {
        let position_matches = match self {
            Self::Accounting(e) => e.event().record.context.position == proof.leaf_index,
            Self::Legacy(_) => true,
        };
        position_matches && proof.verify(&self.content_hash(), head)
    }
    pub(crate) fn matches_scope(&self, origin: &str, customer: Option<&str>) -> bool {
        match self {
            Self::Accounting(e) => {
                e.event().record.origin() == origin
                    && customer
                        .is_none_or(|id| e.event().record.context.customer_id.to_string() == id)
            }
            Self::Legacy(_) => true,
        }
    }
}

/// Protocol-aware description access after the enclosing verifier checks its hash.
pub(crate) fn description(value: &serde_json::Value) -> Option<&str> {
    match value.get("protocol") {
        Some(protocol) if protocol.as_str() == Some(PROTOCOL) => {
            value.get("facts")?.get("description")?.as_str()
        }
        Some(_) => None,
        None => value.get("description")?.as_str(),
    }
}
