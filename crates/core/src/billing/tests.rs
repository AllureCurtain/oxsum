//! Tests for billing.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::PER_MESSAGE_OVERHEAD;
use super::book::{PriceBook, hold_description};
use super::estimation::{estimate_tokens, input_upper_bound};
use super::prices::{BillingMode, PriceSet, UpstreamPrices};
use super::records::SettlementRecord;
use super::rules::{ItemizedCharge, Price, PriceRule, RuleMatch};
use super::serialization::MeteredSettlement;
use super::settlement::{Settlement, SettlementKind};
use super::usage::{BillLine, MeteredUsage};
use crate::usage::UsageRecord;

// The tests may unwrap: a panic here is a failing test, which is what a test is for.

/// One credit per million input tokens, two per million output, eight
/// thousand tokens of output.
fn price() -> Price {
    Price {
        input_price_per_million: 1_000_000,
        output_price_per_million: 2_000_000,
        max_output_tokens: 8_000,
        cache_read_price_per_million: None,
        cache_write_5m_price_per_million: None,
        cache_write_1h_price_per_million: None,
        reasoning_price_per_million: None,
        cost_per_request: None,
        upstream: None,
        media: None,
        mode: BillingMode::Chat,
        rules: Vec::new(),
    }
}

/// The two lines an ordinary turn decomposes into.
fn lines(input: i64, output: i64) -> Vec<BillLine> {
    vec![
        BillLine {
            item: "input".into(),
            units: input,
            price_per_m: 1_000_000,
        },
        BillLine {
            item: "output".into(),
            units: output,
            price_per_m: 2_000_000,
        },
    ]
}

/// The itemized charge for a usage: the lines and the matched rule together.
fn itemize(price: &Price, usage: &UsageRecord) -> ItemizedCharge {
    price.itemize(usage, true).unwrap()
}

#[test]
fn the_input_bound_counts_bytes_and_message_overhead() {
    assert_eq!(input_upper_bound(&[]), 0);
    assert_eq!(input_upper_bound(&[""]), PER_MESSAGE_OVERHEAD);
    // "héllo" is six bytes in UTF-8, not five characters: bytes are what bounds tokens.
    assert_eq!(input_upper_bound(&["héllo"]), 6 + PER_MESSAGE_OVERHEAD);
    assert_eq!(input_upper_bound(&["a", "b"]), 2 + 2 * PER_MESSAGE_OVERHEAD);
}

#[test]
fn the_output_bound_is_the_callers_capped_at_the_models() {
    assert_eq!(price().output_upper_bound(None).unwrap(), 8_000);
    assert_eq!(price().output_upper_bound(Some(100)).unwrap(), 100);
    assert_eq!(price().output_upper_bound(Some(1_000_000)).unwrap(), 8_000);
    assert!(price().output_upper_bound(Some(0)).is_err());
    assert!(price().output_upper_bound(Some(-1)).is_err());
}

#[test]
fn the_freeze_rounds_up_and_covers_the_whole_turn() {
    // 84 bytes + overhead = 100 input tokens at 1 credit per million (one minor unit each),
    // 100 output tokens at 2 credits per million (two minor units each).
    let freeze = price()
        .freeze_minor(&["x".repeat(84).as_str()], Some(100), None)
        .unwrap();
    assert_eq!(freeze, 100 + 200);
}

#[test]
fn a_fraction_of_a_minor_unit_rounds_up() {
    let cheap = Price {
        input_price_per_million: 1,
        output_price_per_million: 0,
        max_output_tokens: 1,
        ..price()
    };
    // An empty message is still the per-message overhead in input tokens, which at one minor
    // unit per million tokens is a millionth of a minor unit — and that still rounds up to one.
    assert_eq!(cheap.freeze_minor(&[""], None, None).unwrap(), 1);
}

#[test]
fn the_estimate_is_the_freeze_arithmetic_on_a_declared_shape() {
    // 100 declared input tokens at 1 credit/mtok + 100 output at 2 credits/mtok,
    // the same number freeze_minor would compute for a request whose text bound
    // came to 100 input tokens.
    let price = price();
    assert_eq!(price.estimate_minor(100, Some(100), None).unwrap(), 300);
    assert_eq!(
        price.estimate_minor(100, Some(100), None).unwrap(),
        price.bound(100, Some(100), None).unwrap()
    );
    // The output clamps to the ceiling exactly like the freeze.
    assert_eq!(
        price.estimate_minor(0, Some(1_000_000), None).unwrap(),
        price.estimate_minor(0, Some(8_000), None).unwrap()
    );
    // A negative input is refused, not zero-priced.
    assert!(price.estimate_minor(-1, Some(1), None).is_err());
    assert!(price.estimate_minor(0, Some(0), None).is_err());
}

#[test]
fn usage_is_priced_with_the_same_rounding() {
    let usage = UsageRecord::tokens(1_000_000, 500_000).unwrap();
    assert_eq!(
        itemize(&price(), &usage).total_minor().unwrap(),
        1_000_000 + 1_000_000
    );
    assert!(UsageRecord::tokens(-1, 0).is_err());
    // A price high enough to overflow i64 once multiplied is refused, not wrapped.
    let absurd = Price {
        input_price_per_million: i64::MAX,
        output_price_per_million: i64::MAX,
        max_output_tokens: 1,
        ..price()
    };
    assert!(
        itemize(&absurd, &UsageRecord::tokens(i64::MAX, i64::MAX).unwrap())
            .total_minor()
            .is_err()
    );
}

#[test]
fn a_priced_cache_dimension_gets_its_own_line() {
    let priced = Price {
        cache_read_price_per_million: Some(100_000),
        reasoning_price_per_million: Some(8_000_000),
        ..price()
    };
    let mut usage = UsageRecord::tokens(100, 50).unwrap();
    usage.cached_tokens = 80;
    usage.reasoning_tokens = 20;
    let charge = itemize(&priced, &usage);
    // Input minus the cached part at the base rate, the cache at its own,
    // output minus reasoning at the base rate, reasoning at its own.
    assert_eq!(
        charge
            .lines
            .iter()
            .map(|line| (line.item.as_str(), line.units, line.price_per_m))
            .collect::<Vec<_>>(),
        vec![
            ("input", 20, 1_000_000),
            ("cache_read", 80, 100_000),
            ("output", 30, 2_000_000),
            ("reasoning", 20, 8_000_000),
        ]
    );
    // ceil((20·1e6 + 80·1e5 + 30·2e6 + 20·8e6)/1e6) = 20+8+60+160.
    assert_eq!(charge.total_minor().unwrap(), 248);
}

#[test]
fn an_unpriced_dimension_folds_into_the_base_line() {
    // No cache price configured: the cached part bills at the input rate —
    // one `input` line for the whole count.
    let mut usage = UsageRecord::tokens(100, 50).unwrap();
    usage.cached_tokens = 80;
    usage.reasoning_tokens = 20;
    let charge = itemize(&price(), &usage);
    assert_eq!(charge.lines.len(), 2);
    assert_eq!(charge.lines[0].units, 100);
    assert_eq!(charge.lines[1].units, 50);
}

#[test]
fn the_flat_fee_joins_the_lines_only_when_billed() {
    let flat = Price {
        cost_per_request: Some(500),
        ..price()
    };
    let usage = UsageRecord::tokens(0, 0).unwrap();
    let billed = flat.itemize(&usage, true).unwrap();
    // units 1 at the per-million-encoded flat rate: exactly `costPerRequest`.
    assert_eq!(billed.lines.last().unwrap().item, "request");
    assert_eq!(billed.lines.last().unwrap().units, 1);
    assert_eq!(billed.total_minor().unwrap(), 500);
    // A turn upstream never served owes nothing, and the record still says why.
    let not_billed = flat.itemize(&usage, false).unwrap();
    assert_eq!(not_billed.lines.last().unwrap().units, 0);
    assert_eq!(not_billed.total_minor().unwrap(), 0);
}

/// The fail-closed check names every metered dimension the book cannot
#[test]
fn aggregate_media_terms_require_counts_inside_totals() {
    let mut price = price();
    price.media = Some(super::MediaPricing {
        input_context_tokens: 4096,
        image_input: true,
        audio_input: true,
        document_input: true,
        image_output: true,
        audio_output: true,
    });
    let mut usage = UsageRecord::tokens(100, 50).unwrap();
    usage.image_input_tokens = 40;
    usage.audio_input_tokens = 60;
    usage.image_output_tokens = 50;
    assert!(price.unpriced_dimensions(&usage).is_empty());
    usage.audio_input_tokens = 61;
    usage.audio_output_tokens = 1;
    assert_eq!(
        price.unpriced_dimensions(&usage),
        vec![
            "imageInputTokens",
            "audioInputTokens",
            "imageOutputTokens",
            "audioOutputTokens"
        ]
    );
    usage.audio_input_tokens = i64::MAX;
    assert!(!price.unpriced_dimensions(&usage).is_empty());
}

/// cover, and only those (issue #110).
#[test]
fn unpriced_dimensions_are_named_never_billed_silently() {
    // Text usage is fully covered — including the cache and reasoning
    // counts, which are dimensions the book knows whether or not a rate
    // is configured for them.
    let mut usage = UsageRecord::tokens(100, 50).unwrap();
    usage.cached_tokens = 40;
    usage.reasoning_tokens = 10;
    usage.service_tier = Some("priority".into());
    assert!(price().unpriced_dimensions(&usage).is_empty());

    // A tool call, the media counts, a foreign event kind: each is named.
    let mut usage = UsageRecord::tokens(100, 50).unwrap();
    usage.tool_calls = 2;
    usage.audio_input_tokens = 300;
    usage.video_input_tokens = 7;
    usage.event_type = Some("response.created".into());
    assert_eq!(
        price().unpriced_dimensions(&usage),
        vec![
            "toolCalls",
            "audioInputTokens",
            "videoInputTokens",
            "eventType"
        ]
    );

    // A zero count is absent usage, not an unpriced dimension — and while a
    // dimension is flagged, the part the book covers still prices exactly.
    let mut usage = UsageRecord::tokens(100, 50).unwrap();
    usage.image_output_tokens = 4;
    assert_eq!(
        price().unpriced_dimensions(&usage),
        vec!["imageOutputTokens"]
    );
    assert_eq!(itemize(&price(), &usage).total_minor().unwrap(), 100 + 100);
}

/// The rules: a matched condition swaps the whole set, most specific wins,
/// and the charge's lines carry the swap's prices — which is what makes the
/// record recompute from its own fields alone.
#[test]
fn the_most_specific_matching_rule_prices_the_turn() {
    let mut ruled = price();
    ruled.rules = vec![
        // The base 128k-and-up tier: input at half price.
        PriceRule {
            cond: RuleMatch {
                min_input_tokens: Some(128_000),
                ..RuleMatch::default()
            },
            price: PriceSet {
                input_price_per_million: 500_000,
                ..price().set()
            },
        },
        // The same tier on the priority lane: a different input rate still.
        PriceRule {
            cond: RuleMatch {
                service_tier: Some("priority".into()),
                min_input_tokens: Some(128_000),
                ..RuleMatch::default()
            },
            price: PriceSet {
                input_price_per_million: 250_000,
                ..price().set()
            },
        },
    ];
    ruled.validate().unwrap();

    let mut long = UsageRecord::tokens(200_000, 10).unwrap();
    let charge = itemize(&ruled, &long);
    // One condition matched: the token tier.
    assert_eq!(charge.lines[0].price_per_m, 500_000);
    assert_eq!(
        charge.matched_rule,
        Some(RuleMatch {
            min_input_tokens: Some(128_000),
            ..RuleMatch::default()
        })
    );

    // Two conditions matched on the priority lane: the more specific rule wins.
    long.service_tier = Some("priority".into());
    let charge = itemize(&ruled, &long);
    assert_eq!(charge.lines[0].price_per_m, 250_000);
    assert_eq!(
        charge.matched_rule.unwrap().service_tier.as_deref(),
        Some("priority")
    );

    // Nothing matched: the base set, no rule named.
    let short = UsageRecord::tokens(100, 10).unwrap();
    let charge = itemize(&ruled, &short);
    assert_eq!(charge.lines[0].price_per_m, 1_000_000);
    assert_eq!(charge.matched_rule, None);
}

/// `upstream` set to the base rates the channel bills the platform at —
/// half the customer price here (issue #112).
fn upstream() -> UpstreamPrices {
    UpstreamPrices {
        input_price_per_million: Some(500_000),
        output_price_per_million: Some(1_000_000),
        ..UpstreamPrices::default()
    }
}

#[test]
fn upstream_cost_prices_the_same_usage_at_upstream_rates() {
    let mut tracked = price();
    tracked.upstream = Some(upstream());
    let usage = UsageRecord::tokens(1_000_000, 500_000).unwrap();
    assert_eq!(
        tracked.upstream_cost(&usage, true).unwrap(),
        Some(1_000_000)
    );
    // A price with no `upstream` block is untracked: `None`, not zero —
    // the margin view counts it separately, because zero would hide a
    // coverage gap inside a real cost.
    assert_eq!(price().upstream_cost(&usage, true).unwrap(), None);
}

#[test]
fn upstream_cost_follows_the_matched_rules_set() {
    let mut ruled = price();
    ruled.upstream = Some(upstream());
    ruled.rules = vec![PriceRule {
        cond: RuleMatch {
            service_tier: Some("priority".into()),
            ..RuleMatch::default()
        },
        price: PriceSet {
            // The priority lane costs upstream more.
            upstream: Some(UpstreamPrices {
                input_price_per_million: Some(2_000_000),
                output_price_per_million: Some(4_000_000),
                ..UpstreamPrices::default()
            }),
            ..price().set()
        },
    }];
    ruled.validate().unwrap();
    let mut usage = UsageRecord::tokens(1_000_000, 0).unwrap();
    assert_eq!(ruled.upstream_cost(&usage, true).unwrap(), Some(500_000));
    usage.service_tier = Some("priority".into());
    // The rule's set replaced the base — its `upstream` block came with it.
    assert_eq!(ruled.upstream_cost(&usage, true).unwrap(), Some(2_000_000));
}

#[test]
fn upstream_cost_separates_what_it_prices_and_folds_the_rest() {
    let mut tracked = price();
    tracked.upstream = Some(UpstreamPrices {
        cache_read_price_per_million: Some(50_000),
        reasoning_price_per_million: Some(4_000_000),
        cost_per_request: Some(400),
        ..upstream()
    });
    let mut usage = UsageRecord::tokens(100, 50).unwrap();
    usage.cached_tokens = 80;
    usage.cache_write_5m_tokens = 20;
    usage.reasoning_tokens = 10;
    // Only a dimension upstream prices leaves the base rate: the 80 cached
    // tokens bill at their own rate, the 20 cache writes fold back into
    // input. 20·0.5 + 80·0.05 + 40·1 + 10·4 + 400 flat = 10+4+40+40+400.
    assert_eq!(tracked.upstream_cost(&usage, true).unwrap(), Some(494));
    // An unbilled turn owes no flat fee.
    let unpaid = UsageRecord::tokens(0, 0).unwrap();
    let flat_only = Price {
        upstream: Some(UpstreamPrices {
            cost_per_request: Some(400),
            ..UpstreamPrices::default()
        }),
        ..price()
    };
    assert_eq!(flat_only.upstream_cost(&unpaid, false).unwrap(), Some(0));
    // Upstream's arithmetic is the same ceiling-over-numerator, and the
    // same overflow refusal — never a wrap.
    let absurd = Price {
        upstream: Some(UpstreamPrices {
            input_price_per_million: Some(i64::MAX),
            ..UpstreamPrices::default()
        }),
        ..price()
    };
    assert!(
        absurd
            .upstream_cost(&UsageRecord::tokens(i64::MAX, 0).unwrap(), true)
            .is_err()
    );
}

#[test]
fn an_ambiguous_rule_book_is_refused_when_written() {
    let mut ruled = price();
    ruled.rules = vec![
        // 64k–256k at one specificity…
        PriceRule {
            cond: RuleMatch {
                min_input_tokens: Some(64_000),
                max_input_tokens: Some(256_000),
                ..RuleMatch::default()
            },
            price: price().set(),
        },
        // …and 128k and up at the same specificity: 128k–256k matches both.
        PriceRule {
            cond: RuleMatch {
                min_input_tokens: Some(128_000),
                max_input_tokens: Some(512_000),
                ..RuleMatch::default()
            },
            price: price().set(),
        },
    ];
    assert!(ruled.validate().is_err());

    // A disjoint window does not overlap: different tiers never collide.
    ruled.rules[0].cond.service_tier = Some("batch".into());
    ruled.validate().unwrap();

    // A rule with no conditions, and one with an empty window, are malformed.
    ruled.rules[1].cond = RuleMatch::default();
    assert!(ruled.validate().is_err());
    ruled.rules[1].cond = RuleMatch {
        min_input_tokens: Some(200),
        max_input_tokens: Some(100),
        ..RuleMatch::default()
    };
    assert!(ruled.validate().is_err());
}

#[test]
fn the_freeze_prices_the_dearest_rule_that_could_match() {
    let mut ruled = price();
    ruled.rules = vec![
        // A dearer cache-write rate the caller cannot rule out: input bounds
        // stay unknowable until the turn runs.
        PriceRule {
            cond: RuleMatch {
                min_input_tokens: Some(1),
                ..RuleMatch::default()
            },
            price: PriceSet {
                cache_write_5m_price_per_million: Some(4_000_000),
                ..price().set()
            },
        },
        // A priority-lane rule at an even dearer input rate, made more
        // specific than the window rule so the two can coexist: a
        // standard-lane caller does not freeze for it, a priority caller
        // does.
        PriceRule {
            cond: RuleMatch {
                service_tier: Some("priority".into()),
                min_input_tokens: Some(1),
                ..RuleMatch::default()
            },
            price: PriceSet {
                input_price_per_million: 5_000_000,
                ..price().set()
            },
        },
    ];
    ruled.validate().unwrap();
    let text = "x".repeat(84);
    let texts = [text.as_str()];
    // Standard lane: input at the dearest possibly-matching rate — the
    // cache-write 4e6 beats the base 1e6.
    let freeze = ruled.freeze_minor(&texts, Some(100), None).unwrap();
    assert_eq!(freeze, 100 * 4 + 100 * 2);
    // Priority lane: the tier's 5e6 input is now the dearest candidate.
    let freeze = ruled
        .freeze_minor(&texts, Some(100), Some("priority"))
        .unwrap();
    assert_eq!(freeze, 100 * 5 + 100 * 2);
}

#[test]
fn the_description_carries_the_arithmetic() {
    let usage = UsageRecord::tokens(116, 100).unwrap();
    let lines = lines(116, 100);
    let settlement = Settlement {
        request: "abc",
        channel: "deepseek",
        model: "deepseek-chat",
        requested_model: "deepseek-chat",
        served_model: "deepseek-chat",
        upstream_model: None,
        price_version: 3,
        kind: SettlementKind::Usage,
        usage: &usage,
        lines: &lines,
        matched_rule: None,
        discount_percent: None,
        charged: 316,
        freeze: 400,
        upstream_attempts: 1,
        mandate: None,
        subscription: None,
        cache: None,
        guardrail: Vec::new(),
        reason: None,
        experiment: None,
        sale: None,
    };
    let json = settlement.description().unwrap();
    assert_eq!(
        json,
        r#"{"v":15,"request":"abc","channel":"deepseek","model":"deepseek-chat","servedModel":"deepseek-chat","priceVersion":3,"kind":"usage","usage":{"inputTokens":116,"outputTokens":100},"lines":[["input",116,1000000],["output",100,2000000]],"upstreamAttempts":1,"charged":316,"freeze":400}"#
    );
    // Within the ledger's limit, whatever the model is called.
    assert!(json.len() < 512);
    assert_eq!(json, settlement.description().unwrap());
}

/// The metering shape: v6 carries `service` instead of `upstreamAttempts`
/// — a metered event names its reporter and called no upstream
/// (issue #172). The record reads both fields back for what they are.
#[test]
fn the_metered_description_carries_its_reporter() {
    let usage = UsageRecord {
        input_tokens: 116,
        event_type: Some("mail.send".into()),
        ..UsageRecord::default()
    };
    let lines = [
        BillLine {
            item: "input".into(),
            units: 116,
            price_per_m: 1_000_000,
        },
        BillLine {
            item: "output".into(),
            units: 0,
            price_per_m: 0,
        },
    ];
    let settlement = MeteredSettlement {
        request: "evt-42",
        service: "mailer",
        channel: "internal",
        model: "mail.send",
        price_version: 2,
        kind: SettlementKind::Usage,
        usage: &usage,
        lines: &lines,
        matched_rule: None,
        discount_percent: None,
        charged: 116,
        freeze: 400,
    };
    let json = settlement.description().unwrap();
    assert_eq!(
        json,
        r#"{"v":6,"request":"evt-42","service":"mailer","channel":"internal","model":"mail.send","priceVersion":2,"kind":"usage","usage":{"inputTokens":116,"eventType":"mail.send"},"lines":[["input",116,1000000],["output",0,0]],"charged":116,"freeze":400}"#
    );
    assert!(json.len() < 512);
    // The record reads the reporter back, and the absent attempt count
    // reads as what a metered event is: no upstream call.
    let record = SettlementRecord::parse(&json).unwrap();
    assert_eq!(record.service.as_deref(), Some("mailer"));
    assert_eq!(record.upstream_attempts, 0);
    assert_eq!(record.kind, SettlementKind::Usage);
}

/// A released metering hold settles at zero: deliberate, where `swept` is
/// the sweeper's answer to a hold nobody closed. Its lines are zero units
/// at the pinned rates — the price the hold carried, nothing billed.
#[test]
fn a_released_metered_hold_records_zero() {
    let usage = UsageRecord::default();
    let lines = [
        BillLine {
            item: "input".into(),
            units: 0,
            price_per_m: 1_000_000,
        },
        BillLine {
            item: "output".into(),
            units: 0,
            price_per_m: 2_000_000,
        },
    ];
    let json = MeteredSettlement {
        request: "evt-7",
        service: "mailer",
        channel: "internal",
        model: "mail.send",
        price_version: 2,
        kind: SettlementKind::Released,
        usage: &usage,
        lines: &lines,
        matched_rule: None,
        discount_percent: None,
        charged: 0,
        freeze: 400,
    }
    .description()
    .unwrap();
    let record = SettlementRecord::parse(&json).unwrap();
    assert_eq!(record.kind, SettlementKind::Released);
    assert_eq!(record.charged, 0);
    assert_eq!(record.freeze, 400);
}

/// A rule hit lands in the record: `matchedRule` is the match itself, so
/// the bill names its tier without the reader needing the price history.
#[test]
fn a_matched_rule_is_named_in_the_description() {
    let usage = UsageRecord::tokens(116, 100).unwrap();
    let lines = lines(116, 100);
    let matched = RuleMatch {
        min_input_tokens: Some(100),
        ..RuleMatch::default()
    };
    let json = Settlement {
        request: "abc",
        channel: "c",
        model: "m",
        requested_model: "m",
        served_model: "m",
        upstream_model: None,
        price_version: 3,
        kind: SettlementKind::Usage,
        usage: &usage,
        lines: &lines,
        matched_rule: Some(&matched),
        discount_percent: None,
        charged: 316,
        freeze: 400,
        upstream_attempts: 1,
        mandate: None,
        subscription: None,
        cache: None,
        guardrail: Vec::new(),
        reason: None,
        experiment: None,
        sale: None,
    }
    .description()
    .unwrap();
    assert!(
        json.contains(r#""matchedRule":{"minInputTokens":100}"#),
        "{json}"
    );
    let record = SettlementRecord::parse(&json).unwrap();
    assert_eq!(record.matched_rule, Some(matched));
}

/// The description is the record a proof covers: the metered dimensions
/// only, because attribution and the provider's raw report may carry caller
/// or prompt data — they belong to the mutable usage row, not an immutable
/// ledger entry (docs/decisions.md, data retention).
#[test]
fn the_description_drops_attribution_and_the_raw_report() {
    let mut usage = UsageRecord::tokens(11, 7).unwrap();
    usage.cached_tokens = 8;
    usage.end_user = Some("u_42".into());
    usage.service_tier = Some("priority".into());
    usage.tags.insert("team".into(), "search".into());
    usage.usage_details = Some(serde_json::json!({"provider_raw": {"x": 1}}));
    let lines = [
        BillLine {
            item: "input".into(),
            units: 3,
            price_per_m: 1,
        },
        BillLine {
            item: "output".into(),
            units: 7,
            price_per_m: 1,
        },
    ];
    let json = Settlement {
        request: "abc",
        channel: "c",
        model: "m",
        requested_model: "m",
        served_model: "m",
        upstream_model: None,
        price_version: 1,
        kind: SettlementKind::Usage,
        usage: &usage,
        lines: &lines,
        matched_rule: None,
        discount_percent: None,
        charged: 1,
        freeze: 1,
        upstream_attempts: 1,
        mandate: None,
        subscription: None,
        cache: None,
        guardrail: Vec::new(),
        reason: None,
        experiment: None,
        sale: None,
    }
    .description()
    .unwrap();
    assert!(json.contains("\"cachedTokens\":8"), "{json}");
    assert!(json.contains("\"serviceTier\":\"priority\""), "{json}");
    for dropped in ["endUser", "tags", "usageDetails", "provider_raw"] {
        assert!(!json.contains(dropped), "{json} carries {dropped}");
    }
}

/// The reader and the writer are one shape: what `Settlement::description` writes is
/// what `SettlementRecord::parse` reads, field for field. A field renamed on one side
/// only would silently drop requests off the requests page (issue #55).
#[test]
fn a_settlement_description_reads_back() {
    let usage = UsageRecord::tokens(116, 100).unwrap();
    let lines = lines(116, 100);
    let settlement = Settlement {
        request: "abc",
        channel: "deepseek",
        model: "deepseek-chat",
        requested_model: "deepseek-chat",
        served_model: "deepseek-chat",
        upstream_model: None,
        price_version: 3,
        kind: SettlementKind::Usage,
        usage: &usage,
        lines: &lines,
        matched_rule: None,
        discount_percent: None,
        charged: 316,
        freeze: 400,
        upstream_attempts: 2,
        mandate: None,
        subscription: None,
        cache: None,
        experiment: None,
        sale: None,
        guardrail: Vec::new(),
        reason: None,
    };
    let record = SettlementRecord::parse(&settlement.description().unwrap()).unwrap();
    assert_eq!(record.request, "abc");
    assert_eq!(record.channel, "deepseek");
    assert_eq!(record.model, "deepseek-chat");
    assert_eq!(record.price_version, 3);
    assert_eq!(record.kind, SettlementKind::Usage);
    assert_eq!(record.input_tokens, 116);
    assert_eq!(record.output_tokens, 100);
    assert_eq!(record.input_price, 1_000_000);
    assert_eq!(record.output_price, 2_000_000);
    assert_eq!(record.charged, 316);
    assert_eq!(record.freeze, 400);
    assert_eq!(record.upstream_attempts, 2);
    assert_eq!(record.usage, MeteredUsage::from(&usage));
    assert_eq!(record.lines.len(), 2);

    // Every settlement kind round-trips: the page shows the record's own word.
    for kind in [
        SettlementKind::Estimated,
        SettlementKind::ClientCancelled,
        SettlementKind::UpstreamError,
        SettlementKind::UpstreamUnreachable,
        SettlementKind::Capped,
        SettlementKind::Swept,
        SettlementKind::Unpriced,
    ] {
        let text = Settlement {
            kind,
            ..settlement.clone()
        }
        .description()
        .unwrap();
        assert_eq!(SettlementRecord::parse(&text).unwrap().kind, kind);
    }
}

/// An aliased turn's description (issue #286): the writer puts the upstream
/// name beside the alias in `model`, and the record reads both back.
#[test]
fn an_aliased_settlement_description_reads_back_the_upstream_model() {
    let usage = UsageRecord::tokens(116, 100).unwrap();
    let lines = lines(116, 100);
    let settlement = Settlement {
        request: "abc",
        channel: "deepseek",
        model: "public-name",
        requested_model: "public-name",
        served_model: "public-name",
        upstream_model: Some("deepseek-chat"),
        price_version: 3,
        kind: SettlementKind::Usage,
        usage: &usage,
        lines: &lines,
        matched_rule: None,
        discount_percent: None,
        charged: 316,
        freeze: 400,
        upstream_attempts: 1,
        mandate: None,
        subscription: None,
        cache: None,
        guardrail: Vec::new(),
        experiment: None,
        sale: None,
        reason: None,
    };
    let text = settlement.description().unwrap();
    assert!(
        text.contains("\"upstreamModel\":\"deepseek-chat\""),
        "{text}"
    );
    let record = SettlementRecord::parse(&text).unwrap();
    assert_eq!(record.model, "public-name");
    assert_eq!(record.upstream_model.as_deref(), Some("deepseek-chat"));
    // A direct name writes nothing: the field stays absent, not null.
    let plain = Settlement {
        upstream_model: None,
        ..settlement.clone()
    };
    let text = plain.description().unwrap();
    assert!(!text.contains("upstreamModel"), "{text}");
    assert_eq!(SettlementRecord::parse(&text).unwrap().upstream_model, None);
}

/// A hold's description is not a settlement's, and neither is text that is not a record
/// at all: the requests page must not read a freeze as a request.
#[test]
fn only_a_settlement_description_parses_as_a_record() {
    assert!(SettlementRecord::parse(&hold_description("abc", "m", 400).unwrap()).is_none());
    assert!(SettlementRecord::parse("").is_none());
    assert!(SettlementRecord::parse("not json").is_none());
    // A record missing the fields a request is billed by is not one either.
    assert!(SettlementRecord::parse(r#"{"request":"abc","model":"m"}"#).is_none());
    // The flat record from before descriptions were versioned is not this
    // build's to read: no `v`, no interpretation (docs/decisions.md, T1-2).
    assert!(SettlementRecord::parse(r#"{"request":"a","channel":"c","model":"m","priceVersion":1,"kind":"usage","inputTokens":1,"outputTokens":1,"inputPrice":1,"outputPrice":1,"charged":1,"freeze":1}"#).is_none());
    // Neither is one from the future, one written before the itemized book
    // (v2), or one whose priced lines are missing. A v3 record parses — the
    // reader tolerates the shape v4 superseded — but one that lacks the
    // lines the prices are read out of still cannot.
    assert!(SettlementRecord::parse(r#"{"v":16,"request":"a","channel":"c","model":"m","priceVersion":1,"kind":"usage","usage":{"inputTokens":1},"lines":[["input",1,1],["output",0,1]],"charged":1,"freeze":1}"#).is_none());
    assert!(SettlementRecord::parse(r#"{"v":2,"request":"a","channel":"c","model":"m","priceVersion":1,"kind":"usage","usage":{"inputTokens":1},"lines":[{"item":"input","units":1,"pricePerM":1},{"item":"output","units":1,"pricePerM":1}],"charged":1,"freeze":1}"#).is_none());
    assert!(SettlementRecord::parse(r#"{"v":3,"request":"a","channel":"c","model":"m","priceVersion":1,"kind":"usage","usage":{"inputTokens":1},"lines":[],"charged":1,"freeze":1}"#).is_none());
    assert!(
        SettlementRecord::parse(r#"{"v":3,"request":"a","channel":"c","model":"m","priceVersion":1,"kind":"usage","usage":{"inputTokens":1},"lines":[["input",1,1],["output",0,1]],"charged":1,"freeze":1}"#).is_some(),
        "v3 descriptions still read back"
    );
    // An unknown settlement kind is not one this build can price.
    assert!(SettlementRecord::parse(r#"{"v":3,"request":"a","channel":"c","model":"m","priceVersion":1,"kind":"teleported","usage":{},"lines":[["input",0,1],["output",0,1]],"charged":0,"freeze":1}"#).is_none());
}

#[test]
fn old_guardrail_reads_keep_required_text_and_ignore_new_field_names() {
    let mut legacy:serde_json::Value = serde_json::from_str(r#"{"v":14,"request":"a","channel":"c","model":"m","servedModel":"m","priceVersion":1,"kind":"usage","usage":{"inputTokens":1},"lines":[["input",1,1],["output",0,1]],"charged":1,"freeze":1,"upstreamAttempts":1}"#).unwrap();
    legacy["reasonCommitment"] = serde_json::json!({"unknownOldField":true});
    legacy["guardrail"] = serde_json::json!([{"policy":"p","verdict":"flagged","reason":"full old reason","phase":17,"reasonCommitment":false}]);
    let old = SettlementRecord::parse(&legacy.to_string()).unwrap();
    assert_eq!(old.guardrail[0].reason.as_deref(), Some("full old reason"));
    assert!(old.reason_commitment.is_none());
    assert!(old.guardrail[0].reason_commitment.is_none());
    assert!(old.guardrail[0].phase.is_none());
    legacy["guardrail"][0]
        .as_object_mut()
        .unwrap()
        .remove("reason");
    assert!(SettlementRecord::parse(&legacy.to_string()).is_none());
}

#[test]
fn the_hold_description_names_the_request_and_the_freeze() {
    assert_eq!(
        hold_description("abc", "m", 400).unwrap(),
        r#"{"request":"abc","model":"m","freeze":400,"kind":"hold"}"#
    );
}

#[test]
fn estimation_needs_no_network_and_stays_under_the_byte_bound() {
    let text = "The quick brown fox jumps over the lazy dog, twice.";
    let estimate = estimate_tokens(&[text]);
    assert!(estimate > 0);
    // A byte-level tokenizer cannot produce more tokens than bytes, so estimation stays inside
    // the input upper bound the freeze was computed from.
    assert!(estimate <= input_upper_bound(&[text]));
}

#[test]
fn the_book_parses_a_configuration_and_refuses_bad_ones() {
    let book = PriceBook::from_json(
        "deepseek",
        r#"{"deepseek-chat":{"inputPricePerMillion":500000,"outputPricePerMillion":1500000,"maxOutputTokens":8192}}"#,
    )
    .unwrap();
    assert_eq!(book.channel(), "deepseek");
    assert_eq!(book.get("deepseek-chat").unwrap().max_output_tokens, 8192);
    assert!(book.get("gpt-4o").is_none());
    assert_eq!(book.models().count(), 1);

    assert!(PriceBook::from_json("c", "{}").is_err());
    assert!(PriceBook::from_json("c", "not json").is_err());
    // An unknown field is a typo in a price, and a typo in a price is a wrong bill.
    assert!(
        PriceBook::from_json(
            "c",
            r#"{"m":{"inputPricePerMillion":1,"outputPricePerMillion":1,"maxOutputTokens":1,"inputPrice":2}}"#
        )
        .is_err()
    );
    assert!(
        PriceBook::from_json(
            "c",
            r#"{"m":{"inputPricePerMillion":1,"outputPricePerMillion":1,"maxOutputTokens":0}}"#
        )
        .is_err()
    );
    assert!(
        PriceBook::from_json(
            "c",
            r#"{"m":{"inputPricePerMillion":-1,"outputPricePerMillion":1,"maxOutputTokens":1}}"#
        )
        .is_err()
    );
    assert!(
        PriceBook::from_json(
            "c",
            r#"{" ":{ "inputPricePerMillion":1,"outputPricePerMillion":1,"maxOutputTokens":1}}"#
        )
        .is_err()
    );
}

// ── billing modes (issue #170) ───────────────────────────────────────────

/// An embeddings price: input rate only, no output side at all.
fn embeddings_price() -> Price {
    Price {
        input_price_per_million: 1_000_000,
        output_price_per_million: 0,
        max_output_tokens: 0,
        cache_read_price_per_million: None,
        cache_write_5m_price_per_million: None,
        cache_write_1h_price_per_million: None,
        reasoning_price_per_million: None,
        cost_per_request: None,
        upstream: None,
        media: None,
        mode: BillingMode::Embeddings,
        rules: Vec::new(),
    }
}

/// The mode rule is on both sides: input-only sets carry no output rate or
/// ceiling, and a chat set cannot omit them — a chat price that defaulted
/// its output side to zero would silently make output free (issue #170).
#[test]
fn a_price_validates_against_its_mode() {
    assert!(embeddings_price().validate().is_ok());
    assert!(
        Price {
            media: None,
            mode: BillingMode::Rerank,
            ..embeddings_price()
        }
        .validate()
        .is_ok()
    );

    // An input-only price with an output side is refused.
    for bad in [
        Price {
            output_price_per_million: 1,
            ..embeddings_price()
        },
        Price {
            max_output_tokens: 8,
            ..embeddings_price()
        },
        Price {
            media: None,
            mode: BillingMode::Rerank,
            max_output_tokens: 8,
            ..embeddings_price()
        },
    ] {
        assert!(bad.validate().is_err(), "{bad:?}");
    }

    // A chat price needs both its output fields — zero on either reads as
    // free output, which is exactly what the mode guard exists to refuse.
    assert!(
        Price {
            max_output_tokens: 0,
            ..price()
        }
        .validate()
        .is_err()
    );

    // A rule set answers to the same mode rule as the base.
    let mut ruled = embeddings_price();
    ruled.rules.push(PriceRule {
        cond: RuleMatch {
            service_tier: Some("priority".into()),
            ..RuleMatch::default()
        },
        price: PriceSet {
            input_price_per_million: 2_000_000,
            output_price_per_million: 5,
            max_output_tokens: 0,
            cache_read_price_per_million: None,
            cache_write_5m_price_per_million: None,
            cache_write_1h_price_per_million: None,
            reasoning_price_per_million: None,
            cost_per_request: None,
            upstream: None,
        },
    });
    assert!(ruled.validate().is_err());
}

/// The mode spellings round-trip: the stored column, the wire name and the
/// parsed form are one thing (issue #170).
#[test]
fn billing_mode_spellings_round_trip() {
    for (mode, spelling) in [
        (BillingMode::Chat, "chat"),
        (BillingMode::Embeddings, "embeddings"),
        (BillingMode::Rerank, "rerank"),
    ] {
        assert_eq!(mode.as_str(), spelling);
        assert_eq!(BillingMode::parse(spelling), Some(mode));
        assert_eq!(
            serde_json::to_value(mode).unwrap(),
            serde_json::json!(spelling)
        );
    }
    assert_eq!(BillingMode::parse("nope"), None);
    assert!(BillingMode::Chat.meters_output());
    assert!(!BillingMode::Embeddings.meters_output());
    assert!(!BillingMode::Rerank.meters_output());
}

/// An input-only turn's bound is the input alone: the output bound is zero,
/// a caller's `max_tokens` prices nothing, and the freeze is the input's
/// own figure (issue #170).
#[test]
fn the_input_only_bound_is_input_alone() {
    let price = embeddings_price();
    assert_eq!(price.output_upper_bound(Some(500)).unwrap(), 0);
    assert_eq!(price.output_upper_bound(None).unwrap(), 0);
    // "hi" bounds at 2 bytes + 16 overhead = 18 tokens at 1 minor each.
    assert_eq!(price.freeze_minor(&["hi"], Some(500), None).unwrap(), 18);
    assert_eq!(price.freeze_minor(&["hi"], None, None).unwrap(), 18);
    // The token-array path freezes at the exact count the caller sent.
    assert_eq!(price.estimate_minor(42, None, None).unwrap(), 42);
    assert_eq!(price.estimate_minor(42, Some(9_999), None).unwrap(), 42);
    // The flat fee still applies to the input-only modes.
    let flat = Price {
        cost_per_request: Some(500),
        ..embeddings_price()
    };
    assert_eq!(flat.estimate_minor(42, None, None).unwrap(), 542);
}

/// An input-only charge is the input line alone: no output line can carry
/// units under a mode that meters none (issue #170).
#[test]
fn an_input_only_charge_has_no_output_side() {
    let charge = itemize(&embeddings_price(), &UsageRecord::tokens(25, 0).unwrap());
    assert_eq!(
        charge
            .lines
            .iter()
            .map(|line| (line.item.as_str(), line.units, line.price_per_m))
            .collect::<Vec<_>>(),
        vec![("input", 25, 1_000_000), ("output", 0, 0)]
    );
    assert_eq!(charge.total_minor().unwrap(), 25);
}

/// An output report on an input-only turn is a dimension the book cannot
/// cover: named as unpriced, never billed at zero (issue #170).
#[test]
fn an_output_report_on_an_input_only_turn_is_flagged() {
    let price = embeddings_price();
    assert!(
        price
            .unpriced_dimensions(&UsageRecord::tokens(25, 0).unwrap())
            .is_empty()
    );
    assert_eq!(
        price.unpriced_dimensions(&UsageRecord::tokens(25, 3).unwrap()),
        vec!["outputTokens"]
    );
    let mut usage = UsageRecord::tokens(25, 0).unwrap();
    usage.reasoning_tokens = 2;
    assert_eq!(price.unpriced_dimensions(&usage), vec!["reasoningTokens"]);
}
