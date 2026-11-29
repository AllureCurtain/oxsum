//! Frozen field order. No JSON serializer participates in record hashing.
use doubleentry::Hash;
use doubleentry::canonical::CanonicalWriter;
use sha2::{Digest, Sha256};

use super::{Error, PROTOCOL, Record};

pub(super) fn encode(record: &Record) -> Vec<u8> {
    let mut w = CanonicalWriter::new();
    let c = &record.context;
    w.str(&record.protocol)
        .u16(1)
        .fixed(c.deployment_id.as_bytes())
        .fixed(c.business_id.as_bytes())
        .fixed(c.customer_id.as_bytes())
        .u64(c.generation)
        .fixed(c.event_id.as_bytes())
        .u64(c.position)
        .u8(c.event_kind as u8)
        .i32(c.booking_day)
        .i64(c.recorded_micros);
    let s = &record.source;
    w.str(&s.kind)
        .fixed(s.id.as_bytes())
        .str(&s.action)
        .u64(s.revision)
        .fixed(s.fingerprint.as_bytes());
    w.u8(record.payload.schema as u8)
        .u16(record.payload.version)
        .fixed(record.payload.digest.as_bytes());
    w.seq(record.transactions.iter(), |w, tx| {
        w.fixed(tx.journal_id.as_bytes())
            .fixed(tx.transaction_id.as_bytes())
            .str(&tx.template_code)
            .fixed(tx.template_digest.as_bytes());
        w.seq(tx.entries.iter(), |w, e| {
            w.fixed(e.entry_id.as_bytes())
                .u32(e.ordinal)
                .fixed(e.account_id.as_bytes())
                .u8(e.purpose as u8)
                .u8(e.owner as u8)
                .str(&e.unit)
                .u8(e.layer as u8)
                .u8(e.direction as u8)
                .i64(e.minor);
        });
    });
    w.seq(record.references.iter(), |w, r| {
        w.u8(r.kind as u8)
            .fixed(r.id.as_bytes())
            .fixed(r.digest.as_bytes())
            .i64(r.reserved_minor)
            .i64(r.released_minor)
            .i64(r.charged_minor)
            .option(r.purpose.as_ref(), |w, purpose| {
                w.u8(*purpose as u8);
            });
    });
    w.finish()
}

pub(super) fn digest(record: &Record) -> Result<Hash, Error> {
    let bytes = record.canonical_bytes()?;
    let mut hash = Sha256::new();
    hash.update((PROTOCOL.len() as u64).to_le_bytes());
    hash.update(PROTOCOL.as_bytes());
    hash.update(bytes);
    Ok(Hash::from_bytes(hash.finalize().into()))
}
