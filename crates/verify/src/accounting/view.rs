//! Validated convenience projections for domain readers of actual evidence.
//!
//! These projections never serialize as old ledger entries. Their wire form is
//! the explicit `EvidenceEvent`, including every actual Cala identity and binding.

use doubleentry::{
    AccountId, Amount, Description, Dimensions, Direction, DocumentRef, EntryId, Hash,
    IdempotencyKey, Label, Layer, Provenance,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use time::Date;

use super::{Error, EvidenceEvent, UNIT};

/// A read-only purpose projection of one actual Cala entry. The authoritative
/// UUID and purpose remain in `EventView::event`; this local handle only lets
/// existing domain readers select one of the fixed fourteen purposes.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct PostingView {
    /// Local purpose ordinal, not a Cala account UUID or authorization token.
    pub account: AccountId,
    /// Actual recorded debit or credit.
    pub direction: Direction,
    /// Exact integer minor units, displayed at the existing six-decimal scale.
    pub amount: Amount<{ crate::SCALE }>,
    /// Explicit credits unit; never an ISO alias.
    pub currency: &'static str,
    /// Actual recorded balance layer.
    pub layer: Layer,
    /// No accounting dimensions are added by this projection.
    pub dimensions: Dimensions,
}

/// Verified event with convenient read-only business and posting accessors.
/// Serialization always emits `EvidenceEvent`, never a doubleentry `Entry`.
#[derive(Clone, Debug)]
pub struct EventView {
    event: EvidenceEvent,
    hash: Hash,
    key: IdempotencyKey,
    description: Description,
    booking_date: Date,
    value_date: Date,
    original_booking_date: Option<Date>,
    provenance: Provenance,
    kind: Option<Label>,
    document: Option<DocumentRef>,
    postings: Vec<PostingView>,
}

fn date(day: i32) -> Result<Date, Error> {
    Date::from_julian_day(2_440_588i32.checked_add(day).ok_or(Error::Overflow)?)
        .map_err(|_| Error::Shape)
}

impl EventView {
    /// Validate the envelope and build projections from actual entries only.
    pub fn try_new(event: EvidenceEvent) -> Result<Self, Error> {
        let hash = event.content_hash()?;
        let facts = &event.facts;
        let key =
            IdempotencyKey::new(facts.source_key.as_bytes().to_vec()).map_err(|_| Error::Shape)?;
        let description = Description::new(facts.description.clone()).map_err(|_| Error::Shape)?;
        let booking_date = date(event.record.context.booking_day)?;
        let value_date = facts
            .value_day
            .map(date)
            .transpose()?
            .unwrap_or(booking_date);
        let original_booking_date = facts.original_booking_day.map(date).transpose()?;
        let mut provenance = Provenance::none();
        if let Some(actor) = &facts.actor {
            provenance = provenance.with_actor(actor).map_err(|_| Error::Shape)?;
        }
        if let Some(source) = &facts.source {
            provenance = provenance.with_source(source).map_err(|_| Error::Shape)?;
        }
        if let Some(correlation) = &facts.correlation {
            provenance = provenance
                .with_correlation(correlation)
                .map_err(|_| Error::Shape)?;
        }
        let kind = facts
            .kind
            .as_ref()
            .map(|kind| Label::new(kind.clone()).map_err(|_| Error::Shape))
            .transpose()?;
        let document = facts
            .document
            .as_ref()
            .map(|id| match facts.document_hash {
                Some(hash) => DocumentRef::new(id, hash),
                None => DocumentRef::unverified(id),
            })
            .transpose()
            .map_err(|_| Error::Shape)?;
        let postings = event
            .record
            .transactions
            .iter()
            .flat_map(|tx| &tx.entries)
            .map(|entry| {
                Ok(PostingView {
                    account: AccountId::from_index(u32::from(entry.purpose as u8)),
                    direction: match entry.direction {
                        super::Direction::Debit => Direction::Debit,
                        super::Direction::Credit => Direction::Credit,
                    },
                    amount: Amount::from_minor(entry.minor),
                    currency: UNIT,
                    layer: match entry.layer {
                        super::Layer::Settled => Layer::Settled,
                        super::Layer::Pending => Layer::Pending,
                        super::Layer::Encumbrance => return Err(Error::Unsupported),
                    },
                    dimensions: Dimensions::none(),
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(Self {
            event,
            hash,
            key,
            description,
            booking_date,
            value_date,
            original_booking_date,
            provenance,
            kind,
            document,
            postings,
        })
    }
    /// Full explicit event with actual engine identities.
    pub fn event(&self) -> &EvidenceEvent {
        &self.event
    }
    /// Evidence event UUID in the facade's opaque UUID handle; not an engine entry.
    pub fn id(&self) -> EntryId {
        EntryId::from_uuid(self.event.record.context.event_id)
    }
    /// Original scoped domain replay key.
    pub fn idempotency_key(&self) -> &IdempotencyKey {
        &self.key
    }
    /// Event booking date.
    pub fn booking_date(&self) -> Date {
        self.booking_date
    }
    /// Recorded value date, defaulting to booking date.
    pub fn value_date(&self) -> Date {
        self.value_date
    }
    /// Exact committed description.
    pub fn description(&self) -> &Description {
        &self.description
    }
    /// Each actual engine entry, retaining order and zero-entry events.
    pub fn postings(&self) -> &[PostingView] {
        &self.postings
    }
    /// Committed domain kind.
    pub fn kind(&self) -> Option<&Label> {
        self.kind.as_ref()
    }
    /// Committed actor/source/correlation.
    pub fn provenance(&self) -> &Provenance {
        &self.provenance
    }
    /// Original document identifier and digest.
    pub fn document(&self) -> Option<&DocumentRef> {
        self.document.as_ref()
    }
    /// Original evidence event explicitly reversed, if present.
    pub fn reverses(&self) -> Option<EntryId> {
        self.event.facts.reverses.map(EntryId::from_uuid)
    }
    /// Original booking date of an explicit reversal.
    pub fn original_booking_date(&self) -> Option<Date> {
        self.original_booking_date
    }
    /// Validated accounting-domain digest, never a legacy entry digest.
    pub fn content_hash(&self) -> Hash {
        self.hash
    }
}

impl Serialize for EventView {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.event.serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for EventView {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::try_new(EvidenceEvent::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}
