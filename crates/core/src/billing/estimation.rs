//! Estimation for billing.
use super::PER_MESSAGE_OVERHEAD;
use std::sync::OnceLock;

/// The input upper bound in tokens: the UTF-8 byte count of every text, plus a fixed per-message
/// overhead.
///
/// Mainstream tokenizers are byte-level BPE, so one token spans at least one byte and the byte count
/// never undercounts tokens. The cost is overshooting — roughly fourfold for English, twofold for
/// Chinese — and every byte of excess is refunded at settlement.
#[must_use]
pub fn input_upper_bound(texts: &[&str]) -> i64 {
    texts
        .iter()
        .map(|text| text.len() as i64 + PER_MESSAGE_OVERHEAD)
        .sum()
}

// ── usage ────────────────────────────────────────────────────────────────────

/// Estimates tokens with tiktoken's `o200k_base`, for the path where upstream reported no usage.
///
/// The vocabulary is built on first use and kept for the process: a few hundred milliseconds and a
/// few megabytes, paid once, on a path that should be rare. This is a fallback only — a turn that
/// got usage from upstream is never estimated, so the two pricing paths do not mix.
#[must_use]
pub fn estimate_tokens(texts: &[&str]) -> i64 {
    static BPE: OnceLock<Option<tiktoken_rs::CoreBPE>> = OnceLock::new();
    let bpe = BPE.get_or_init(|| tiktoken_rs::o200k_base().ok());
    match bpe {
        Some(bpe) => texts
            .iter()
            .map(|text| bpe.encode_ordinary(text).len() as i64)
            .sum(),
        // A vocabulary that will not build is not a reason to fail a settlement: for a byte-level
        // tokenizer the byte count is an upper bound on the token count, which is all this needs.
        None => input_upper_bound(texts),
    }
}
