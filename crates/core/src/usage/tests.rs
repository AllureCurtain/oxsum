//! Unit tests for usage record validation and serialization.

// The tests may unwrap: a panic here is a failing test, which is what a test is for.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

#[test]
fn a_token_only_record_defaults_the_rest() {
    let record = UsageRecord::tokens(11, 7).unwrap();
    assert_eq!(record.input_tokens, 11);
    assert_eq!(record.output_tokens, 7);
    assert_eq!(record.cached_tokens, 0);
    assert_eq!(record.tags, BTreeMap::new());
    assert_eq!(record.usage_details, None);
}

#[test]
fn counts_cannot_be_negative() {
    assert!(UsageRecord::tokens(-1, 0).is_err());
    let record = UsageRecord {
        cached_tokens: -1,
        ..UsageRecord::default()
    };
    assert!(record.validate().is_err());
}

#[test]
fn subsets_cannot_exceed_their_totals() {
    let mut record = UsageRecord::tokens(10, 5).unwrap();
    record.cached_tokens = 10;
    record.reasoning_tokens = 5;
    record.validate().unwrap();
    record.cached_tokens = 11;
    assert!(record.validate().is_err());
    record.cached_tokens = 10;
    record.reasoning_tokens = 6;
    assert!(record.validate().is_err());
}

#[test]
fn clamping_bounds_subsets_into_their_totals() {
    let mut record = UsageRecord::tokens(10, 5).unwrap();
    record.cached_tokens = 40;
    record.reasoning_tokens = 9;
    let record = record.clamped();
    assert_eq!(record.cached_tokens, 10);
    assert_eq!(record.reasoning_tokens, 5);
    record.validate().unwrap();
}

#[test]
fn attribution_is_bounded() {
    let mut record = UsageRecord::tokens(1, 1).unwrap();
    record.end_user = Some("u".repeat(MAX_END_USER + 1));
    assert!(record.validate().is_err());
    record.end_user = Some("u_123".into());
    record.service_tier = Some("s".repeat(MAX_CONTEXT_NAME + 1));
    assert!(record.validate().is_err());
    record.service_tier = Some("flex".into());
    record.event_type = Some("e".repeat(MAX_CONTEXT_NAME + 1));
    assert!(record.validate().is_err());
    record.event_type = Some("inference".into());
    for i in 0..MAX_TAGS + 1 {
        record.tags.insert(format!("k{i}"), "v".into());
    }
    assert!(record.validate().is_err());
    record.tags.clear();
    record.tags.insert(String::new(), "v".into());
    assert!(record.validate().is_err());
    record.tags.insert("k".into(), "v".repeat(MAX_TAG + 1));
    assert!(record.validate().is_err());
    record.tags.clear();
    record.tags.insert("cost-centre".into(), "eng".into());
    record.validate().unwrap();
}

#[test]
fn the_record_round_trips_through_json() {
    let mut record = UsageRecord::tokens(11_000, 1_500).unwrap();
    record.cached_tokens = 8_000;
    record.cache_write_5m_tokens = 1_000;
    record.reasoning_tokens = 300;
    record.end_user = Some("u_42".into());
    record.service_tier = Some("priority".into());
    record.tags.insert("team".into(), "search".into());
    record.usage_details = Some(serde_json::json!({"provider_raw": {"x": 1}}));
    let json = serde_json::to_string(&record).unwrap();
    assert!(json.contains("\"cacheWrite5mTokens\":1000"), "{json}");
    assert!(json.contains("\"endUser\":\"u_42\""), "{json}");
    let back: UsageRecord = serde_json::from_str(&json).unwrap();
    assert_eq!(back, record);
    // An absent field deserializes as its default, so a partial payload parses.
    let sparse: UsageRecord =
        serde_json::from_str(r#"{"inputTokens": 3, "outputTokens": 2}"#).unwrap();
    assert_eq!(sparse, UsageRecord::tokens(3, 2).unwrap());
}
