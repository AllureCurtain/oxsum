//! Witness for config.
use super::types;
use super::types::{WitnessKey, WitnessServe, WitnessTrust};

/// Reads `OXSUM_HEAD_SIGNING_KEY`: 32 bytes, base64 — the seed of the Ed25519 key the
/// operator signs tree heads with.
///
/// A bad value is refused at startup rather than accepted quietly: a head signed by a
/// key the operator cannot reproduce is a head nobody can verify.
pub(super) fn head_signing_seed_of(raw: String) -> Result<[u8; 32], String> {
    oxsum_core::seed_from_base64(&raw)
}

/// A token worth putting in front of the admin surface: long enough that it is not worth guessing.
///
/// A short token is refused at startup rather than accepted quietly: the surface it guards can point
/// the gateway at another upstream and change what every request costs.
pub(super) fn admin_token_of(token: String) -> Result<String, String> {
    const MIN: usize = 16;
    if token.chars().count() < MIN {
        return Err(format!(
            "OXSUM_ADMIN_TOKEN must be at least {MIN} characters, got {}",
            token.chars().count()
        ));
    }
    Ok(token)
}

/// Parses `OXSUM_SESSION_COOKIE_SECURE`: whether the session cookie carries the `Secure`
/// attribute.
///
/// `true`/`1` enable it, `false`/`0` (and absence) disable it for local http development; a
/// deployment behind TLS must set it, or browsers will not send the cookie back over https.
/// Anything else refuses to start rather than guess.
pub(super) fn session_cookie_secure_of(raw: String) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        other => Err(format!(
            "OXSUM_SESSION_COOKIE_SECURE must be true or false, got {other:?}"
        )),
    }
}

/// Parses `OXSUM_WITNESS_URLS`: the comma-separated C2SP `tlog-witness`
/// endpoints the `witness-checkpoints` pass publishes each organization's
/// signed head to (issue #231). Absent or empty means no anchoring — the pass
/// never schedules, and `GET /api/v1/log/checkpoint` answers an empty
/// snapshot. Each entry must parse as a URL; a witness that wants plain HTTP
/// names it deliberately — an unreachable scheme fails loudly at startup
/// rather than silently never anchoring.
pub(super) fn witness_urls_of() -> Result<Vec<String>, String> {
    let Some(raw) = types::var("OXSUM_WITNESS_URLS") else {
        return Ok(Vec::new());
    };
    raw.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            reqwest::Url::parse(entry)
                .map(|_| entry.trim_end_matches('/').to_owned())
                .map_err(|error| format!("OXSUM_WITNESS_URLS entry {entry:?} is no URL: {error}"))
        })
        .collect()
}

/// Parses `OXSUM_WITNESS_KEYS`: the deployment's pinned witness keyset, a JSON
/// array of `{ "url", "keyName", "publicKey", "keyHash" }` (issue #259).
/// Absent or empty means no pins — the checkpoint endpoint serves the cosigned
/// notes and an empty `witnessKeys`, which a verifier holding its own pinset
/// can still check.
///
/// Validation is deliberately at boot, not per request: a pin whose `url` is
/// not one of `OXSUM_WITNESS_URLS`, whose `keyName` is not a valid note key
/// name, whose `publicKey` is not a 32-byte Ed25519 point, or whose `keyHash`
/// does not equal the recomputed cosignature selector is a misconfiguration —
/// it refuses to start rather than serve a pinset that can only ever answer
/// `BadSignature`.
pub(super) fn witness_keys_of(witness_urls: &[String]) -> Result<Vec<WitnessKey>, String> {
    use oxsum_core::{VerifyingKey, WitnessKeyName};

    let Some(raw) = types::var("OXSUM_WITNESS_KEYS") else {
        return Ok(Vec::new());
    };
    let entries: Vec<serde_json::Value> = serde_json::from_str(&raw)
        .map_err(|error| format!("OXSUM_WITNESS_KEYS is not a JSON array: {error}"))?;
    entries
        .iter()
        .map(|entry| {
            let field = |name: &str| {
                entry
                    .get(name)
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| format!("OXSUM_WITNESS_KEYS entry is missing {name:?}"))
            };
            let url = field("url")?;
            let url = reqwest::Url::parse(&url)
                .map(|_| url.trim_end_matches('/').to_owned())
                .map_err(|error| format!("OXSUM_WITNESS_KEYS url {url:?} is no URL: {error}"))?;
            if !witness_urls.iter().any(|u| u == &url) {
                return Err(format!(
                    "OXSUM_WITNESS_KEYS pins {url:?}, which OXSUM_WITNESS_URLS does not publish to"
                ));
            }
            let key_name = field("keyName")?;
            let name = WitnessKeyName::new(key_name.clone())
                .map_err(|error| format!("OXSUM_WITNESS_KEYS keyName {key_name:?}: {error}"))?;
            let public_key = field("publicKey")?;
            let public = hex_decode::<32>(&public_key).map_err(|_| {
                format!("OXSUM_WITNESS_KEYS publicKey {public_key:?} is not 32 bytes of hex")
            })?;
            let verifying = VerifyingKey::from_bytes(name, public).map_err(|_| {
                format!("OXSUM_WITNESS_KEYS publicKey {public_key:?} is not an Ed25519 key")
            })?;
            let key_hash = field("keyHash")?;
            let expected = verifying
                .cosignature_key_hash()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            if !key_hash.eq_ignore_ascii_case(&expected) {
                return Err(format!(
                    "OXSUM_WITNESS_KEYS keyHash {key_hash:?} does not match the key's cosignature selector {expected:?}"
                ));
            }
            Ok(WitnessKey {
                witness_url: url,
                key_name,
                public_key: public_key.to_ascii_lowercase(),
                key_hash: expected,
            })
        })
        .collect()
}

/// Decodes a fixed-length hex string; used to validate `OXSUM_WITNESS_KEYS`
/// pins at boot.
pub(super) fn hex_decode<const N: usize>(hex: &str) -> Result<[u8; N], ()> {
    let bytes = hex.as_bytes();
    if bytes.len() != N * 2 {
        return Err(());
    }
    let mut out = [0u8; N];
    for (i, &[hi, lo]) in bytes.as_chunks::<2>().0.iter().enumerate() {
        let hi = (hi as char).to_digit(16).ok_or(())?;
        let lo = (lo as char).to_digit(16).ok_or(())?;
        out[i] = ((hi << 4) | lo) as u8;
    }
    Ok(out)
}

/// Parses the deployment's own tlog-witness (issue #260):
/// `OXSUM_WITNESS_SIGNING_KEY` (32 bytes, base64) opts in — unset means no
/// witness and `/add-checkpoint` is 404. `OXSUM_WITNESS_KEY_NAME` names the
/// cosignature lines, default `oxsum/witness`. `OXSUM_WITNESS_TRUST` is the
/// trust roots, comma-separated `origin=size:root` entries — the heads the
/// operator independently confirmed before any submission may arrive.
///
/// A seed without a valid base64, a key name that is not a valid note key
/// name, or a trust entry that does not parse — or a trust list left empty
/// when a seed is set — refuses to start: a witness that tracks nothing can
/// only answer 404, and a misconfigured one would cosign under a key the
/// operator cannot name.
pub(super) fn witness_serve_of() -> Result<Option<WitnessServe>, String> {
    let Some(seed_raw) = types::var("OXSUM_WITNESS_SIGNING_KEY") else {
        return Ok(None);
    };
    let seed = oxsum_core::seed_from_base64(&seed_raw)
        .map_err(|error| format!("OXSUM_WITNESS_SIGNING_KEY: {error}"))?;
    let key_name =
        types::var("OXSUM_WITNESS_KEY_NAME").unwrap_or_else(|| "oxsum/witness".to_owned());
    oxsum_core::WitnessKeyName::new(key_name.clone())
        .map_err(|error| format!("OXSUM_WITNESS_KEY_NAME {key_name:?}: {error}"))?;
    let trust = types::var("OXSUM_WITNESS_TRUST")
        .map(|raw| parse_witness_trust(&raw))
        .transpose()?
        .unwrap_or_default();
    if trust.is_empty() {
        return Err(
            "OXSUM_WITNESS_SIGNING_KEY is set but OXSUM_WITNESS_TRUST names no origins \
             — a witness that tracks nothing can only ever answer 404"
                .to_owned(),
        );
    }
    Ok(Some(WitnessServe {
        seed,
        key_name,
        trust,
    }))
}

/// Parses one `OXSUM_WITNESS_TRUST` entry list: comma-separated
/// `origin=size:root`. The first `=` splits the pair — an origin never
/// contains `=` — and the `:` after it splits size from root. An empty
/// origin, a non-numeric size, an origin the note format would not carry, or
/// a root that is not 32 bytes of base64 is a startup error.
pub(super) fn parse_witness_trust(raw: &str) -> Result<Vec<WitnessTrust>, String> {
    raw.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let (origin, head) = entry.split_once('=').ok_or_else(|| {
                format!("OXSUM_WITNESS_TRUST entry {entry:?} is not `origin=size:root`")
            })?;
            let origin = origin.trim();
            // The origin is the note's first line — validate it against the
            // same rules the parser will apply, so a pin that could never
            // match a submission fails at boot rather than at request time.
            oxsum_core::Origin::new(origin)
                .map_err(|error| format!("OXSUM_WITNESS_TRUST entry {entry:?}: {error}"))?;
            let (size, root) = head.split_once(':').ok_or_else(|| {
                format!("OXSUM_WITNESS_TRUST entry {entry:?} is not `origin=size:root`")
            })?;
            let size = size.trim().parse::<u64>().map_err(|_| {
                format!("OXSUM_WITNESS_TRUST entry {entry:?} size is not an integer")
            })?;
            let root = root.trim();
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD
                .decode(root)
                .ok()
                .filter(|b| b.len() == 32)
                .ok_or_else(|| {
                    format!("OXSUM_WITNESS_TRUST entry {entry:?} root is not 32 bytes of base64")
                })?;
            Ok(WitnessTrust {
                origin: origin.to_owned(),
                size,
                root: root.to_owned(),
            })
        })
        .collect()
}
