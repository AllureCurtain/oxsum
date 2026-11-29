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

#[test]
fn commercial_facts_bind_attribution_and_actual_charges() {
    use super::BusinessFacts;
    let mut record: Record = serde_json::from_str(include_str!(
        "../../tests/fixtures/accounting/settlement-v1.json"
    ))
    .unwrap();
    let mut facts = BusinessFacts::new("req-test:hold".into(),
        r#"{"v":15,"request":"test","channel":"fixture","model":"fixture","servedModel":"fixture","priceVersion":1,"kind":"usage","usage":{"inputTokens":30,"outputTokens":0},"lines":[["input",30,1000000],["output",0,0]],"upstreamAttempts":1,"charged":30,"freeze":80}"#.into());
    facts.actor = Some("original-key".into());
    record.payload = facts.payload().unwrap();
    // The independent settlement fixture charges 30 across its original pools.
    facts.verify(&record).unwrap();
    let mut tampered = facts.clone();
    tampered.actor = Some("other-key".into());
    assert_eq!(tampered.verify(&record), Err(Error::Digest));
    let mut wrong_amount = record.clone();
    for entry in &mut wrong_amount.transactions[0].entries {
        if entry.layer == Layer::Settled {
            entry.minor += 1;
        }
    }
    assert_eq!(facts.verify(&wrong_amount), Err(Error::Conservation));
    facts.description = facts.description.replace("\"v\":15", "\"v\":99");
    assert_eq!(facts.payload(), Err(Error::Unsupported));
}

#[test]
fn explicit_event_envelope_binds_documents_and_rejects_legacy_decoding() {
    use super::{BusinessFacts, EvidenceEvent};
    let mut record = record();
    let mut facts = BusinessFacts::new("fixture-source".into(), "immutable marker".into());
    facts.document = Some("fixture/document/v1".into());
    facts.document_hash = Some(Hash::from_bytes([7; 32]));
    record.payload = facts.payload().unwrap();
    let event = EvidenceEvent::try_new(record, facts).unwrap();
    let hash = event.content_hash().unwrap();
    let wire = serde_json::to_string(&event).unwrap();
    assert!(serde_json::from_str::<doubleentry::Entry<doubleentry::Draft, 6>>(&wire).is_err());
    let mut tampered: EvidenceEvent = serde_json::from_str(&wire).unwrap();
    tampered.facts.document_hash = Some(Hash::from_bytes([8; 32]));
    assert_eq!(tampered.content_hash(), Err(Error::Digest));
    let mut unsupported = event.clone();
    unsupported.protocol.push_str("-future");
    assert_eq!(unsupported.content_hash(), Err(Error::Unsupported));
    assert_eq!(event.content_hash().unwrap(), hash);
    assert!(event.record.transactions.is_empty());
}
