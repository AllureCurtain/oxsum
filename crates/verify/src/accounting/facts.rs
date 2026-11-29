//! Canonical commercial facts bound to actual accounting effects.

use doubleentry::Hash;
use doubleentry::canonical::CanonicalWriter;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{Direction, Error, Layer, Payload, PayloadSchema, Purpose, Record};

/// Immutable domain facts, separate from the engine's actual journal entries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct BusinessFacts {
    /// Canonical facts envelope version; currently one.
    pub version: u16,
    /// Original domain idempotency key, never used without customer scope.
    pub source_key: String,
    /// Exact existing versioned billing description or financial reason.
    pub description: String,
    /// Authenticated actor attribution; absent for an unattributed source.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub actor: Option<String>,
    /// Original mandate or other correlation identity.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub correlation: Option<String>,
    /// Source document identity, where the business workflow requires one.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub document: Option<String>,
    /// Digest of the exact source artifact named by `document`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub document_hash: Option<Hash>,
    /// Original source attribution.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub source: Option<String>,
    /// Domain classification, when explicitly recorded.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub kind: Option<String>,
    /// Optional value date, as days since 1970-01-01.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub value_day: Option<i32>,
    /// Evidence event explicitly reversed; never an arbitrary engine entry.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub reverses: Option<Uuid>,
    /// Original booking date required alongside a reversal.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub original_booking_day: Option<i32>,
}

impl BusinessFacts {
    /// Construct facts; `digest` and verification reject unsupported shapes.
    pub fn new(source_key: String, description: String) -> Self {
        Self {
            version: 1,
            source_key,
            description,
            actor: None,
            correlation: None,
            document: None,
            document_hash: None,
            source: None,
            kind: None,
            value_day: None,
            reverses: None,
            original_booking_day: None,
        }
    }

    /// Canonical SHA-256 commitment to exact immutable artifact bytes.
    pub fn digest(&self) -> Result<Hash, Error> {
        if self.version != 1 {
            return Err(Error::Unsupported);
        }
        if self.source_key.is_empty()
            || self.source_key.len() > 128
            || self.description.chars().count() > 16_384
            || [
                &self.actor,
                &self.correlation,
                &self.document,
                &self.source,
                &self.kind,
            ]
            .iter()
            .any(|value| value.as_ref().is_some_and(|value| value.len() > 1024))
        {
            return Err(Error::Shape);
        }
        if self.document_hash.is_some() && self.document.is_none()
            || self.reverses.is_some() != self.original_booking_day.is_some()
        {
            return Err(Error::Shape);
        }
        let mut writer = CanonicalWriter::new();
        writer
            .str("oxsum/accounting-business-facts/v1")
            .u16(self.version)
            .str(&self.source_key)
            .str(&self.description);
        for value in [
            &self.actor,
            &self.correlation,
            &self.document,
            &self.source,
            &self.kind,
        ] {
            match value {
                Some(value) => {
                    writer.u8(1).str(value);
                }
                None => {
                    writer.u8(0);
                }
            }
        }
        match self.document_hash {
            Some(hash) => {
                writer.u8(1).fixed(hash.as_bytes());
            }
            None => {
                writer.u8(0);
            }
        }
        for day in [self.value_day, self.original_booking_day] {
            match day {
                Some(day) => {
                    writer.u8(1).i64(i64::from(day));
                }
                None => {
                    writer.u8(0);
                }
            }
        }
        match self.reverses {
            Some(id) => {
                writer.u8(1).fixed(id.as_bytes());
            }
            None => {
                writer.u8(0);
            }
        }
        Ok(Hash::from_bytes(Sha256::digest(writer.finish()).into()))
    }

    /// Describe the supported billing schema without discarding existing fields.
    pub fn payload(&self) -> Result<Payload, Error> {
        let (schema, version) = match crate::verify_charge(&self.description) {
            crate::ChargeCheck::NotASettlement => (PayloadSchema::FinancialSource, 1),
            crate::ChargeCheck::Recomputed => {
                let value: serde_json::Value =
                    serde_json::from_str(&self.description).map_err(|_| Error::Shape)?;
                let version = value
                    .get("v")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|v| u16::try_from(v).ok())
                    .ok_or(Error::Unsupported)?;
                (PayloadSchema::Settlement, version)
            }
            crate::ChargeCheck::Mismatch => return Err(Error::Shape),
            _ => return Err(Error::Unsupported),
        };
        Ok(Payload::new(schema, version, self.digest()?))
    }

    /// Check billing arithmetic and its exact monetary share against actual effects.
    /// This proves recorded usage and prices, not provider truth or delivery.
    pub fn verify(&self, record: &Record) -> Result<(), Error> {
        if self.payload()? != record.payload {
            return Err(Error::Digest);
        }
        if record.payload.schema != PayloadSchema::Settlement {
            return Ok(());
        }
        let value: serde_json::Value =
            serde_json::from_str(&self.description).map_err(|_| Error::Shape)?;
        let charged = value
            .get("charged")
            .and_then(serde_json::Value::as_i64)
            .ok_or(Error::Shape)?;
        let subscription = match value.get("subscription") {
            None | Some(serde_json::Value::Null) => 0,
            Some(subscription) => subscription
                .get("chargedMinor")
                .and_then(serde_json::Value::as_i64)
                .ok_or(Error::Shape)?,
        };
        if charged < 0 || subscription < 0 || subscription > charged {
            return Err(Error::Shape);
        }
        let posted = record
            .transactions
            .iter()
            .flat_map(|tx| &tx.entries)
            .filter(|e| e.purpose == Purpose::Usage && e.layer == Layer::Settled)
            .try_fold(0i64, |total, entry| {
                let signed = if entry.direction == Direction::Credit {
                    entry.minor
                } else {
                    -entry.minor
                };
                total.checked_add(signed).ok_or(Error::Overflow)
            })?;
        if posted != charged - subscription {
            return Err(Error::Conservation);
        }
        Ok(())
    }
}
