//! The browser bindings: the same `verify_*` checks the server runs, exported
//! to JavaScript over `wasm-bindgen` so the `/verify` page can run the proof
//! math on the client's own machine — the verifier's byte code travels to the
//! user instead of the user trusting a verdict the server rendered (issue
//! #284).
//!
//! ## The wire shape
//!
//! Every export takes and returns JSON strings rather than `JsValue` /
//! `serde-wasm-bindgen` / `tsify` objects: the page `JSON.parse`s once, the
//! signatures stay `&str → String`, and no second dependency — and no generated
//! TypeScript — enters the chain. The types crossing the boundary are the same
//! wire structs the Rust callers pass (`ProofBundle`, `WitnessNote`,
//! `WitnessPin`, `TreeHead`, `StatementAnchorCheck`); only the wrapper is a
//! string.
//!
//! `JsError` carries what the function would have returned as `Err`: the
//! `serde_json` message on malformed input, or the error variant's `Display`
//! (`HeadError`, `PriceError`, `AnchorError`, `UsageReportError`) on a verdict
//! that fails *because* of a real defect — the page surfaces the same sentence
//! the server-rendered verdict would have printed.
//!
//! ## No panics across the boundary
//!
//! A `Hash::parse_hex` failure or a malformed field returns `JsError` — the
//! page shows the parse error, not a trapping wasm abort. Nothing here calls
//! `unwrap` or `expect`: an input the user pastes can be arbitrarily wrong and
//! the export must answer for it.

use wasm_bindgen::JsError;
use wasm_bindgen::prelude::wasm_bindgen;

use crate::{
    AnchorError, ConsistencyProof, EvidenceError, Hash, PriceError, PublishedKey, SaleError,
    StatementAnchorCheck, TreeHead, UsageReportError, WitnessNote, WitnessPin, WitnessVerdict,
    verify_bill, verify_consistency, verify_evidence_bundle, verify_price_head, verify_sale_head,
    verify_signed_head, verify_statement_anchor, verify_usage_report, verify_witnesses,
};

/// The JSON shape every exported verdict shares: `{"ok": bool, "detail":
/// string}`. `detail` is the human-readable reason — the same `Display` text a
/// server-rendered page prints — so the JavaScript side only has to render it.
fn verdict(ok: bool, detail: impl Into<String>) -> String {
    serde_json::json!({ "ok": ok, "detail": detail.into() }).to_string()
}

/// One witness's verdict in the JSON `verify_witnesses` answers.
fn witness_verdict(verdict: &WitnessVerdict) -> (bool, String) {
    match verdict {
        WitnessVerdict::Verified { .. } => (true, verdict.to_string()),
        _ => (false, verdict.to_string()),
    }
}

/// The content hash the page's input field holds, parsed — a shared helper so
/// every export reports the same message for a hash that is not 64 lowercase
/// hex.
fn expected_hash(hex: &str) -> Result<Hash, JsError> {
    Hash::parse_hex(hex.trim())
        .map_err(|_| JsError::new("the content hash is not 64 hex characters"))
}

/// Compare separately retained complete reason text to the commitment in an
/// already verified entry. This neither verifies the entry nor policy semantics.
///
/// # Errors
///
/// [`JsError`] when the commitment is not its exact JSON shape.
#[wasm_bindgen(js_name = verifyReasonCommitment)]
pub fn verify_reason_commitment_js(commitment_json: &str, reason: &str) -> Result<String, JsError> {
    let commitment: crate::ReasonCommitment = serde_json::from_str(commitment_json)
        .map_err(|_| JsError::new("reason commitment did not parse"))?;
    let matched = crate::verify_reason_commitment(&commitment, reason);
    Ok(verdict(
        matched,
        if matched {
            "complete reason matches its committed UTF-8 bytes"
        } else {
            "complete reason differs from its commitment"
        },
    ))
}

/// Verifies a bill's proof bundle and — when it is a settlement the build
/// knows — recomputes the charge and the signed price binding inside it.
///
/// `bundle_json` is the `ProofBundle` (or its `{"data": …}` envelope).
/// `expected_hash_hex` is the 64-character content hash the user recorded with
/// the bill. Answers `{"ok", "detail", "charge", "price", "sale"}`, where
/// `charge`, `price` and `sale` carry the same sentences the server-rendered
/// verdict appends — `sale` absent on a wholesale-priced or pre-v14 bill.
///
/// # Errors
///
/// [`JsError`] when the bundle or the hash does not parse.
#[wasm_bindgen(js_name = verifyBundle)]
pub fn verify_bundle_js(bundle_json: &str, expected_hash_hex: &str) -> Result<String, JsError> {
    // The proof API wraps the bundle in a `data` envelope; accept either, the
    // same unwrapping the server-rendered page does.
    let bundle_json = bundle_json.trim();
    let value: serde_json::Value = serde_json::from_str(bundle_json)
        .map_err(|_| JsError::new("the bundle did not parse as JSON"))?;
    let inner = value
        .get("data")
        .cloned()
        .filter(|data| data.get("entry").is_some() || data.get("subsetHash").is_some())
        .map(|data| data.to_string())
        .unwrap_or_else(|| bundle_json.to_owned());

    let hash = expected_hash(expected_hash_hex)?;

    // Inclusion, the charge recompute and the price binding all compose
    // through `verify_bill` — the same call the server-rendered page makes,
    // so both sides of the trust boundary print identical sentences.
    let bill =
        verify_bill(&inner, &hash).map_err(|_| JsError::new("the bundle did not parse as JSON"))?;
    Ok(serde_json::json!({
        "ok": bill.verdict == "pass",
        "verdict": bill.verdict,
        "charge": bill.charge,
        "price": bill.price,
        // Absent on a wholesale-priced or pre-v14 bill; present when the
        // settlement committed a `sale` digest (issue #600).
        "sale": bill.sale,
    })
    .to_string())
}

/// Verifies the operator's signature over a tree head: the note parses, names
/// `expected_origin`, attests `served_json`'s head, and carries a signature the
/// `PublishedKey` verifies — the same `verify_signed_head` the server runs.
///
/// `served_json` is a `TreeHead`; `key_json` is
/// `{keyName, publicKey, keyHash}` with the hex fields as served.
///
/// # Errors
///
/// [`JsError`] on malformed input or a failed signature check — the `HeadError`
/// text.
#[wasm_bindgen(js_name = verifySignedHead)]
pub fn verify_signed_head_js(
    note: &str,
    served_json: &str,
    expected_origin: &str,
    key_json: &str,
) -> Result<String, JsError> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Key {
        key_name: String,
        public_key: String,
        key_hash: String,
    }
    let served: TreeHead =
        serde_json::from_str(served_json).map_err(|e| JsError::new(&e.to_string()))?;
    let key: Key = serde_json::from_str(key_json).map_err(|e| JsError::new(&e.to_string()))?;
    let key = PublishedKey {
        key_name: &key.key_name,
        public_key: &key.public_key,
        key_hash: &key.key_hash,
    };
    match verify_signed_head(note, &served, expected_origin, &key) {
        Ok(()) => Ok(verdict(true, "the signed head verifies")),
        Err(error) => Err(JsError::new(&error.to_string())),
    }
}

/// Verifies a consistency response against a head the caller already holds:
/// `response_json` is the `data` of `GET /api/v1/log/consistency`
/// (`{note, oldHead, head, proof, …}`), `held_json` the `TreeHead` the caller
/// archived, and `key_json` `{keyName, publicKey, keyHash}`. The response's
/// `oldHead` must equal `held_json`, the proof links it to the new head, and
/// the new head must carry the operator's signature — the same order of trust
/// `verify_consistency` keeps.
///
/// # Errors
///
/// [`JsError`] on malformed input or a failed check — the `HeadError` text.
#[wasm_bindgen(js_name = verifyConsistency)]
pub fn verify_consistency_js(
    response_json: &str,
    held_json: &str,
    expected_origin: &str,
    key_json: &str,
) -> Result<String, JsError> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        note: String,
        old_head: TreeHead,
        head: TreeHead,
        proof: Proof,
    }
    /// The API's consistency proof spells its sizes camelCase; the verifier's
    /// type is the ledger engine's snake_case wire, so map explicitly.
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Proof {
        old_size: u64,
        new_size: u64,
        path: Vec<Hash>,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Key {
        key_name: String,
        public_key: String,
        key_hash: String,
    }
    let response: Response =
        serde_json::from_str(response_json).map_err(|e| JsError::new(&e.to_string()))?;
    let held: TreeHead =
        serde_json::from_str(held_json).map_err(|e| JsError::new(&e.to_string()))?;
    let key: Key = serde_json::from_str(key_json).map_err(|e| JsError::new(&e.to_string()))?;
    let key = PublishedKey {
        key_name: &key.key_name,
        public_key: &key.public_key,
        key_hash: &key.key_hash,
    };
    let proof = ConsistencyProof {
        old_size: response.proof.old_size,
        new_size: response.proof.new_size,
        path: response.proof.path,
    };
    match verify_consistency(
        &held,
        &response.old_head,
        &proof,
        &response.note,
        &response.head,
        expected_origin,
        &key,
    ) {
        Ok(()) => Ok(verdict(
            true,
            "the new head extends the held head and carries the operator's signature",
        )),
        Err(error) => Err(JsError::new(&error.to_string())),
    }
}

/// Verifies every witness cosignature on a checkpoint: `notes_json` is
/// `[{witnessUrl, note}]`, `pins_json` `[{witnessUrl, keyName, publicKey,
/// keyHash}]`, `head_json` the `TreeHead` they claim to vouch. Answers a JSON
/// array `[{witnessUrl, ok, detail}]` in the notes' own order.
///
/// # Errors
///
/// [`JsError`] on malformed input — a verdict that fails reports in-band, not
/// as an exception.
#[wasm_bindgen(js_name = verifyWitnesses)]
pub fn verify_witnesses_js(
    notes_json: &str,
    pins_json: &str,
    expected_origin: &str,
    head_json: &str,
) -> Result<String, JsError> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Note {
        witness_url: String,
        note: String,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Pin {
        witness_url: String,
        key_name: String,
        public_key: String,
        key_hash: String,
    }
    let notes: Vec<Note> =
        serde_json::from_str(notes_json).map_err(|e| JsError::new(&e.to_string()))?;
    let pins: Vec<Pin> =
        serde_json::from_str(pins_json).map_err(|e| JsError::new(&e.to_string()))?;
    let head: TreeHead =
        serde_json::from_str(head_json).map_err(|e| JsError::new(&e.to_string()))?;
    let notes: Vec<WitnessNote<'_>> = notes
        .iter()
        .map(|n| WitnessNote {
            witness_url: &n.witness_url,
            note: &n.note,
        })
        .collect();
    let pins: Vec<WitnessPin<'_>> = pins
        .iter()
        .map(|p| WitnessPin {
            witness_url: &p.witness_url,
            key_name: &p.key_name,
            public_key: &p.public_key,
            key_hash: &p.key_hash,
        })
        .collect();
    let verdicts = verify_witnesses(&notes, &pins, expected_origin, &head);
    let out: Vec<serde_json::Value> = verdicts
        .iter()
        .map(|(url, v)| {
            let (ok, detail) = witness_verdict(v);
            serde_json::json!({ "witnessUrl": url, "ok": ok, "detail": detail })
        })
        .collect();
    Ok(serde_json::json!(out).to_string())
}

/// Verifies a statement's log anchor: `json` is the detail body
/// `{statement, lines, anchor}` and `check_json` the caller-supplied
/// `{windowHashes, expectedHead, expectedOrigin}` — the same pieces
/// `StatementAnchorCheck` names.
///
/// # Errors
///
/// [`JsError`] on malformed input or a failed check — the `AnchorError` text.
#[wasm_bindgen(js_name = verifyStatementAnchor)]
pub fn verify_statement_anchor_js(json: &str, check_json: &str) -> Result<String, JsError> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Check {
        window_hashes: Vec<String>,
        expected_head: TreeHead,
        expected_origin: String,
    }
    let check: Check =
        serde_json::from_str(check_json).map_err(|e| JsError::new(&e.to_string()))?;
    let window: Vec<&str> = check.window_hashes.iter().map(String::as_str).collect();
    let check = StatementAnchorCheck {
        window_hashes: &window,
        expected_head: &check.expected_head,
        expected_origin: &check.expected_origin,
    };
    match verify_statement_anchor(json, &check) {
        Ok(()) => Ok(verdict(true, "the statement anchor verifies")),
        Err(AnchorError::Absent) => Ok(verdict(false, AnchorError::Absent.to_string())),
        Err(error) => Err(JsError::new(&error.to_string())),
    }
}

/// Verifies a signed end-user usage report (issue #261): `json` is the `data`
/// object `GET …/usage-reports` answers; `key_json` is the published key
/// `{keyName, publicKey, keyHash}` the caller holds — or `null` to check
/// membership without a signature. `expected_end_user` names who the report
/// should be for.
///
/// # Errors
///
/// [`JsError`] on malformed input or a failed check — the `UsageReportError`
/// text.
#[wasm_bindgen(js_name = verifyUsageReport)]
pub fn verify_usage_report_js(
    json: &str,
    expected_end_user: &str,
    key_json: Option<String>,
    expected_origin: Option<String>,
) -> Result<String, JsError> {
    let origin = match expected_origin {
        Some(origin) => origin,
        None => artifact_origin(json)?,
    };

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Key {
        key_name: String,
        public_key: String,
        key_hash: String,
    }
    let key: Option<Key> = key_json
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|e| JsError::new(&e.to_string()))?;
    let key = key.as_ref().map(|k| PublishedKey {
        key_name: &k.key_name,
        public_key: &k.public_key,
        key_hash: &k.key_hash,
    });
    match verify_usage_report(json, &origin, expected_end_user, key.as_ref()) {
        Ok(()) => Ok(verdict(true, "the usage report verifies")),
        Err(UsageReportError::Unsigned) | Err(UsageReportError::BadSignature) => {
            Ok(verdict(false, "the head's signature does not verify"))
        }
        Err(error) => Err(JsError::new(&error.to_string())),
    }
}

/// Verifies a version-2 customer evidence bundle (issue #616): `json` is the
/// `data` object `GET /api/v1/org/evidence-bundles/{id}/download` or the public
/// `GET /api/v1/evidence/{token}` answers. `expected_organization` names the
/// customer the bundle should be for. `key_json` is the published key
/// `{keyName, publicKey, keyHash}` — or `null` to check the digests and
/// inclusion alone, which is what an unsigned deployment leaves verifiable.
///
/// The ledger origin is read from the bundle's own signed note, the same way
/// `verifyUsageReport` resolves it: the bundle names its tenant, so a bundle
/// minted elsewhere answers under its own origin rather than silently
/// inheriting one the caller passed.
///
/// # Errors
///
/// [`JsError`] on malformed input or a failed check — the `EvidenceError`
/// text. An absent `note` on an unsigned deployment is a pass, not an error.
#[wasm_bindgen(js_name = verifyEvidenceBundle)]
pub fn verify_evidence_bundle_js(
    json: &str,
    expected_organization: &str,
    key_json: Option<String>,
    expected_origin: Option<String>,
) -> Result<String, JsError> {
    let origin = match expected_origin {
        Some(origin) => origin,
        None => artifact_origin(json)?,
    };

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Key {
        key_name: String,
        public_key: String,
        key_hash: String,
    }
    let key: Option<Key> = key_json
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|e| JsError::new(&e.to_string()))?;
    let key = key.as_ref().map(|k| PublishedKey {
        key_name: &k.key_name,
        public_key: &k.public_key,
        key_hash: &k.key_hash,
    });
    match verify_evidence_bundle(json, &origin, expected_organization, key.as_ref()) {
        Ok(()) => Ok(verdict(true, "the evidence bundle verifies")),
        Err(EvidenceError::Unsigned) | Err(EvidenceError::BadSignature) => {
            Ok(verdict(false, "the head's signature does not verify"))
        }
        Err(error) => Err(JsError::new(&error.to_string())),
    }
}

/// Verifies a bundle's signed price binding: `json` is the `ProofBundle` (or
/// its envelope) carrying `entry` and `price`.
///
/// # Errors
///
/// [`JsError`] on malformed input or a failed check — the `PriceError` text. An
/// absent `price` field reports in-band, not as an exception.
#[wasm_bindgen(js_name = verifyPriceHead)]
pub fn verify_price_head_js(json: &str) -> Result<String, JsError> {
    match verify_price_head(json) {
        Ok(()) => Ok(verdict(true, "the price binding verifies")),
        Err(PriceError::Absent) => Ok(verdict(false, PriceError::Absent.to_string())),
        Err(error) => Err(JsError::new(&error.to_string())),
    }
}

/// Verifies a bundle's signed sale binding: `json` is the `ProofBundle` (or its
/// envelope) carrying `entry` and `sale`.
///
/// # Errors
///
/// [`JsError`] on malformed input or a failed check — the `SaleError` text. An
/// absent `sale` field or a wholesale-priced settlement reports in-band, not as
/// an exception.
#[wasm_bindgen(js_name = verifySaleHead)]
pub fn verify_sale_head_js(json: &str) -> Result<String, JsError> {
    match verify_sale_head(json) {
        Ok(()) => Ok(verdict(true, "the sale binding verifies")),
        Err(error @ (SaleError::Absent | SaleError::NotSalePriced)) => {
            Ok(verdict(false, error.to_string()))
        }
        Err(error) => Err(JsError::new(&error.to_string())),
    }
}

/// Verify a versioned accounting record against retained scope, hash and head.
/// This performs the same pure check as native Rust; signatures and complete
/// balance history require their separate trust inputs.
#[wasm_bindgen(js_name = verifyAccountingEvidence)]
pub fn verify_accounting_evidence_js(
    record_json: &str,
    origin: &str,
    customer: &str,
    retained_hash: &str,
    proof_json: &str,
    head_json: &str,
) -> Result<String, JsError> {
    let record: crate::accounting::Record = serde_json::from_str(record_json)
        .map_err(|_| JsError::new("accounting record did not parse"))?;
    let customer = customer
        .parse()
        .map_err(|_| JsError::new("customer UUID did not parse"))?;
    let proof: crate::accounting::Inclusion = serde_json::from_str(proof_json)
        .map_err(|_| JsError::new("inclusion proof did not parse"))?;
    let head =
        serde_json::from_str(head_json).map_err(|_| JsError::new("tree head did not parse"))?;
    let hash = expected_hash(retained_hash)?;
    Ok(
        match crate::accounting::verify_record(
            &record,
            origin,
            customer,
            hash,
            &proof.into(),
            &head,
        ) {
            Ok(()) => verdict(
                true,
                "accounting record matches retained scope and hash and is included",
            ),
            Err(error) => verdict(false, error.to_string()),
        },
    )
}

// Compatibility wrappers may check self-consistency without an external origin.
// An explicit retained origin takes precedence and is required for identity trust.
fn artifact_origin(json: &str) -> Result<String, JsError> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| JsError::new(&e.to_string()))?;
    if let Some(note) = value.get("note").and_then(|v| v.as_str()) {
        return doubleentry::witness::SignedTreeHead::parse(note)
            .map(|note| note.origin.as_str().to_owned())
            .map_err(|e| JsError::new(&e.to_string()));
    }
    let event = value
        .get("marker")
        .and_then(|v| v.get("entry"))
        .or_else(|| {
            value
                .get("entries")
                .and_then(|v| v.get(0))
                .and_then(|v| v.get("entry"))
        });
    match event.filter(|v| v.get("protocol").is_some()) {
        Some(value) => {
            let event: crate::accounting::EvidenceEvent =
                serde_json::from_value(value.clone()).map_err(|e| JsError::new(&e.to_string()))?;
            event
                .content_hash()
                .map_err(|e| JsError::new(&e.to_string()))?;
            Ok(event.record.origin())
        }
        None => Ok(String::new()), // Retained unsigned legacy artifact only.
    }
}

/// Verify the complete evidence envelope, including commercial facts, against
/// retained customer identity, hash and head. JSON strings preserve exact integers.
#[wasm_bindgen(js_name = verifyAccountingEvent)]
pub fn verify_accounting_event_js(
    event_json: &str,
    origin: &str,
    customer: &str,
    retained_hash: &str,
    proof_json: &str,
    head_json: &str,
) -> Result<String, JsError> {
    let event: crate::accounting::EvidenceEvent =
        serde_json::from_str(event_json).map_err(|e| JsError::new(&e.to_string()))?;
    if let Err(error) = event.content_hash() {
        return Ok(verdict(false, error.to_string()));
    }
    verify_accounting_evidence_js(
        &serde_json::to_string(&event.record).map_err(|e| JsError::new(&e.to_string()))?,
        origin,
        customer,
        retained_hash,
        proof_json,
        head_json,
    )
}

/// Verify a bounded full-history page at an independently retained prefix.
#[wasm_bindgen(js_name = verifyAccountingEventPage)]
pub fn verify_accounting_event_page_js(
    json: &str,
    origin: &str,
    head_json: &str,
) -> Result<String, JsError> {
    let page: crate::accounting::EventPage =
        serde_json::from_str(json).map_err(|e| JsError::new(&e.to_string()))?;
    let head: TreeHead =
        serde_json::from_str(head_json).map_err(|e| JsError::new(&e.to_string()))?;
    Ok(match page.verify(origin, &head) {
        Ok(()) => verdict(true, "complete contiguous accounting page verifies"),
        Err(error) => verdict(false, error.to_string()),
    })
}

/// Check a period marker at an externally retained head. `history_json`, when
/// supplied, is every EvidenceEvent from genesis through seal.treeHead.size.
/// Without it the verdict covers checkpoint attestation only, not recomputation.
#[wasm_bindgen(js_name = verifyAccountingPeriod)]
pub fn verify_accounting_period_js(
    json: &str,
    origin: &str,
    head_json: &str,
    history_json: Option<String>,
) -> Result<String, JsError> {
    let export: crate::accounting::PeriodExport =
        serde_json::from_str(json).map_err(|e| JsError::new(&e.to_string()))?;
    let head: TreeHead =
        serde_json::from_str(head_json).map_err(|e| JsError::new(&e.to_string()))?;
    if let Err(error) = export.verify(origin, &head) {
        return Ok(verdict(false, error.to_string()));
    }
    if let Some(history) = history_json {
        let events: Vec<crate::accounting::EvidenceEvent> =
            serde_json::from_str(&history).map_err(|e| JsError::new(&e.to_string()))?;
        return Ok(match export.seal.verify_complete_history(&events) {
            Ok(()) => verdict(true, "period marker and complete balance history verify"),
            Err(error) => verdict(false, error.to_string()),
        });
    }
    Ok(verdict(
        true,
        "period checkpoint attestation verifies; balance history was not recomputed",
    ))
}

/// Recompute balances using an independently trusted previous seal and every
/// subsequent included event. Period membership still requires genesis history.
#[wasm_bindgen(js_name = verifyAccountingContinuation)]
pub fn verify_accounting_continuation_js(
    json: &str,
    origin: &str,
    head_json: &str,
    previous_json: &str,
    events_json: &str,
) -> Result<String, JsError> {
    let export: crate::accounting::PeriodExport =
        serde_json::from_str(json).map_err(|e| JsError::new(&e.to_string()))?;
    let head: TreeHead =
        serde_json::from_str(head_json).map_err(|e| JsError::new(&e.to_string()))?;
    let previous: crate::accounting::PeriodSeal =
        serde_json::from_str(previous_json).map_err(|e| JsError::new(&e.to_string()))?;
    let rows: Vec<crate::accounting::EventInclusion> =
        serde_json::from_str(events_json).map_err(|e| JsError::new(&e.to_string()))?;
    if let Err(error) = export.verify(origin, &head) {
        return Ok(verdict(false, error.to_string()));
    }
    for row in &rows {
        if let Err(error) = row.verify(&export.seal.tree_head) {
            return Ok(verdict(false, error.to_string()));
        }
    }
    let events = rows
        .into_iter()
        .map(|row| (row.entry, row.proof))
        .collect::<Vec<_>>();
    Ok(
        match export
            .seal
            .verify_balances_from_checkpoint(&previous, &events)
        {
            Ok(()) => verdict(
                true,
                "balances recomputed from trusted checkpoint; period membership needs full history",
            ),
            Err(error) => verdict(false, error.to_string()),
        },
    )
}
