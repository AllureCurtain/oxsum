//! Internal typed posting intent; only server-owned templates may execute it.

use doubleentry::{AccountId, Description, DocumentRef, EntryId, IdempotencyKey, Provenance};
use oxsum_verify::accounting::{BusinessFacts, Direction, EventKind, Layer, Purpose};
use time::Date;

use super::runtime;
use super::templates::Action;
use crate::{Credits, WalletError};

/// A desired monetary leg. It is never emitted as actual-effect evidence.
#[derive(Clone, Debug)]
pub(crate) struct IntentLeg {
    pub(crate) purpose: Purpose,
    pub(crate) valid_binding: bool,
    pub(crate) layer: Layer,
    pub(crate) direction: Direction,
    pub(crate) minor: i64,
}
impl IntentLeg {
    pub(crate) fn debit(account: AccountId, amount: Credits, unit: &str) -> Self {
        Self::new(account, amount, Direction::Debit, unit)
    }
    pub(crate) fn credit(account: AccountId, amount: Credits, unit: &str) -> Self {
        Self::new(account, amount, Direction::Credit, unit)
    }
    fn new(account: AccountId, amount: Credits, direction: Direction, unit: &str) -> Self {
        let binding = super::purpose_at(account.index());
        Self {
            // Invalid bindings are retained only to report a fallible validation
            // error before any template, source or SQL effect is executed.
            purpose: binding.unwrap_or(Purpose::Wallet),
            valid_binding: binding.is_some() && unit == oxsum_verify::accounting::UNIT,
            layer: Layer::Settled,
            direction,
            minor: amount.to_minor(),
        }
    }
    pub(crate) fn in_layer(mut self, layer: doubleentry::Layer) -> Self {
        self.layer = match layer {
            doubleentry::Layer::Settled => Layer::Settled,
            doubleentry::Layer::Pending => Layer::Pending,
        };
        self
    }
}

/// Non-authoritative domain input. Cala produces actual entries and the adapter
/// validates them before persisting the separate versioned evidence record.
pub(crate) struct Intent {
    pub(crate) event_id: EntryId,
    source_utf8: bool,
    pub(crate) on: Date,
    pub(crate) facts: BusinessFacts,
    pub(crate) legs: Vec<IntentLeg>,
    pub(crate) action: Option<Action>,
    pub(crate) reservation: Option<String>,
    pub(crate) marker: Option<EventKind>,
}
impl Intent {
    pub(crate) fn new(event_id: EntryId, key: IdempotencyKey, on: Date) -> Self {
        let source = std::str::from_utf8(key.as_bytes());
        Self {
            source_utf8: source.is_ok(),
            event_id,
            on,
            facts: BusinessFacts::new(source.unwrap_or_default().to_owned(), String::new()),
            legs: Vec::new(),
            action: None,
            reservation: None,
            marker: None,
        }
    }
    pub(crate) fn for_action(mut self, action: Action) -> Self {
        self.action = Some(action);
        self
    }
    pub(crate) fn reservation(mut self, key: &str) -> Self {
        self.reservation = Some(key.into());
        self
    }
    pub(crate) fn marker(mut self, kind: EventKind) -> Self {
        self.marker = Some(kind);
        self
    }
    pub(crate) fn with_description(mut self, description: Description) -> Self {
        self.facts.description = description.as_str().into();
        self
    }
    pub(crate) fn with_provenance(mut self, provenance: Provenance) -> Self {
        self.facts.actor = provenance.actor.map(|label| label.as_str().into());
        self.facts.correlation = provenance.correlation.map(|label| label.as_str().into());
        self.facts.source = provenance.source.map(|label| label.as_str().into());
        self
    }
    pub(crate) fn with_document(mut self, document: DocumentRef) -> Self {
        self.facts.document = Some(document.id.as_str().into());
        self.facts.document_hash = document.content_hash;
        self
    }
    pub(crate) fn debit(self, account: AccountId, amount: Credits, unit: &str) -> Self {
        self.post(IntentLeg::debit(account, amount, unit))
    }
    pub(crate) fn credit(self, account: AccountId, amount: Credits, unit: &str) -> Self {
        self.post(IntentLeg::credit(account, amount, unit))
    }
    pub(crate) fn post(mut self, leg: IntentLeg) -> Self {
        self.legs.push(leg);
        self
    }
    pub(crate) fn validate(&self) -> Result<(), WalletError> {
        if self.on < time::macros::date!(2026 - 01 - 01) {
            return Err(WalletError::InvalidInput(
                "booking date precedes account opening".into(),
            ));
        }
        if !self.source_utf8 || self.legs.iter().any(|leg| !leg.valid_binding) {
            return Err(runtime::fault("invalid intent source, account or unit"));
        }
        self.facts.digest().map_err(runtime::fault)?;
        if self.legs.iter().any(|leg| leg.minor <= 0) {
            return Err(runtime::fault("intent magnitudes must be positive"));
        }
        for layer in [Layer::Settled, Layer::Pending, Layer::Encumbrance] {
            let sum =
                self.legs
                    .iter()
                    .filter(|leg| leg.layer == layer)
                    .try_fold(0i64, |sum, leg| {
                        sum.checked_add(if leg.direction == Direction::Credit {
                            leg.minor
                        } else {
                            -leg.minor
                        })
                    });
            if sum != Some(0) {
                return Err(runtime::fault("unbalanced intent"));
            }
        }
        Ok(())
    }
}
