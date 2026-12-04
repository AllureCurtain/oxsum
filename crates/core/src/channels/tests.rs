//! Tests for channels.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::secrets::SecretKey;
use super::validation::last_chars;

// The tests may unwrap: a panic here is a failing test, which is what a test is for.

fn key(byte: u8) -> SecretKey {
    SecretKey::from_bytes([byte; 32])
}

#[test]
fn a_secret_round_trips_and_a_wrong_key_does_not() {
    let sealed = key(7).seal("sk-upstream-secret").unwrap();
    assert_eq!(key(7).open(&sealed).unwrap(), "sk-upstream-secret");
    // Another key, and a record changed after it was written: AES-GCM authenticates, so both
    // are refusals rather than plausible wrong credentials.
    assert!(key(8).open(&sealed).is_err());
    let mut tampered = sealed.clone();
    tampered.pop();
    tampered.push(if sealed.ends_with('A') { 'B' } else { 'A' });
    assert!(key(7).open(&tampered).is_err());
}

#[test]
fn sealing_twice_produces_two_records() {
    let first = key(7).seal("sk-upstream-secret").unwrap();
    let second = key(7).seal("sk-upstream-secret").unwrap();
    assert_ne!(first, second, "a fresh nonce per value");
}

#[test]
fn a_key_parses_from_base64_and_nothing_else() {
    let text = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [3u8; 32]);
    assert_eq!(
        SecretKey::parse(&text)
            .unwrap()
            .open(&key(3).seal("x").unwrap())
            .unwrap(),
        "x"
    );
    assert!(SecretKey::parse("not base64!").is_err());
    assert!(SecretKey::parse("c2hvcnQ=").is_err());
}

#[test]
fn only_the_tail_of_a_secret_is_kept_readable() {
    assert_eq!(last_chars("sk-12345678", 4), "5678");
    assert_eq!(last_chars("ab", 4), "ab");
    assert_eq!(last_chars("", 4), "");
}

#[test]
fn the_debug_form_never_carries_the_key() {
    assert_eq!(format!("{:?}", key(9)), "SecretKey(…)");
}
