//! Independent protocol vectors and tamper cases.
#![allow(clippy::unwrap_used)]
use super::{
    Direction, Entry, Error, EventKind, Layer, Owner, Purpose, Record, Transaction, UNIT,
    record as verification,
};
use doubleentry::Hash;
use doubleentry::merkle::MerkleLog;
use uuid::Uuid;

fn record() -> Record {
    serde_json::from_str(include_str!("../../tests/fixtures/accounting/zero-v1.json")).unwrap()
}

#[test]
fn independent_golden_vector_and_inclusion() {
    let record = record();
    let hex: String = record
        .canonical_bytes()
        .unwrap()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        hex,
        include_str!("../../tests/fixtures/accounting/zero-v1.hex").trim()
    );
    let hash = record.content_hash().unwrap();
    assert_eq!(
        hash.to_string(),
        include_str!("../../tests/fixtures/accounting/zero-v1.sha256").trim()
    );
    let mut log = MerkleLog::new();
    log.append(hash);
    let proof = log.inclusion_proof(0).unwrap();
    assert_eq!(
        verification::verify_record(
            &record,
            &record.origin(),
            record.context.customer_id,
            hash,
            &proof,
            &log.head()
        ),
        Ok(())
    );
    let mut altered = record.clone();
    altered.payload.digest = Hash::from_bytes([9; 32]);
    assert_eq!(
        verification::verify_record(
            &altered,
            &record.origin(),
            record.context.customer_id,
            hash,
            &proof,
            &log.head()
        ),
        Err(Error::Digest)
    );
    assert_eq!(
        verification::verify_record(
            &record,
            "foreign",
            record.context.customer_id,
            hash,
            &proof,
            &log.head()
        ),
        Err(Error::WrongScope)
    );
}

#[test]
fn unknown_versions_and_fake_zero_transactions_are_refused() {
    let mut r = record();
    r.protocol.push_str("-unknown");
    assert_eq!(r.content_hash(), Err(Error::Unsupported));
    r = record();
    r.payload.version = 999;
    assert_eq!(r.content_hash(), Err(Error::Unsupported));
    r = record();
    r.transactions.push(Transaction::new(
        Uuid::from_u128(9),
        Uuid::from_u128(10),
        "fund/v1".into(),
        Hash::from_bytes([1; 32]),
        vec![],
    ));
    assert_eq!(r.content_hash(), Err(Error::Shape));
}

#[test]
fn independent_settlement_vector_retains_each_original_pool() {
    let mut record: Record = serde_json::from_str(include_str!(
        "../../tests/fixtures/accounting/settlement-v1.json"
    ))
    .unwrap();
    let hex: String = record
        .canonical_bytes()
        .unwrap()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        hex,
        include_str!("../../tests/fixtures/accounting/settlement-v1.hex").trim()
    );
    assert_eq!(
        record.content_hash().unwrap().to_string(),
        include_str!("../../tests/fixtures/accounting/settlement-v1.sha256").trim()
    );
    assert_eq!(record.references[0].id, record.references[1].id);
    record.references[1].purpose = record.references[0].purpose;
    assert_eq!(record.content_hash(), Err(Error::Ordering));
}

#[test]
fn effects_require_complete_ordered_balanced_integer_entries() {
    let mut r = record();
    r.context.event_kind = EventKind::Financial;
    let debit = Entry::new(
        Uuid::from_u128(21),
        1,
        Uuid::from_u128(31),
        Purpose::Cash,
        Owner::Business,
        UNIT.into(),
        Layer::Settled,
        Direction::Debit,
        100,
    );
    let credit = Entry::new(
        Uuid::from_u128(22),
        2,
        Uuid::from_u128(32),
        Purpose::Wallet,
        Owner::Customer,
        UNIT.into(),
        Layer::Settled,
        Direction::Credit,
        100,
    );
    r.transactions.push(Transaction::new(
        Uuid::from_u128(9),
        Uuid::from_u128(10),
        "fund/v1".into(),
        Hash::from_bytes([1; 32]),
        vec![debit, credit],
    ));
    assert!(r.content_hash().is_ok());
    let mut bad = r.clone();
    bad.transactions[0].entries[1].minor = 99;
    assert_eq!(bad.content_hash(), Err(Error::Conservation));
    let mut bad = r.clone();
    bad.transactions[0].entries[1].ordinal = 1;
    assert_eq!(bad.content_hash(), Err(Error::Ordering));
    let mut bad = r.clone();
    bad.transactions[0].entries[1].entry_id = Uuid::from_u128(21);
    assert_eq!(bad.content_hash(), Err(Error::Ordering));
    let mut bad = r.clone();
    bad.transactions[0].entries[1].unit = "USD".into();
    assert_eq!(bad.content_hash(), Err(Error::Shape));
    let mut bad = r.clone();
    bad.transactions[0].entries[1].owner = Owner::Business;
    assert_eq!(bad.content_hash(), Err(Error::Shape));
    let mut bad = r;
    bad.transactions[0].entries.remove(1);
    assert_eq!(bad.content_hash(), Err(Error::Shape));
}
