//! Customer evidence bundles (issue #616, task T25).
//!
//! A usage report answers "what did `endUser` cost me over this span" for a
//! *downstream* customer. An evidence bundle answers the wider question the
//! *organization itself* asks of its operator: "what did this closed period —
//! or this one statement — commit me to, and can I check it offline?" One
//! bundle carries every artifact the scope commits: the usage records settled
//! in the span, the plan statements and invoice journals they billed through,
//! the payment orders and fulfillments that paid them, the refunds, disputes
//! and credit notes that adjusted them, and the day seals that closed the
//! days they booked on.
//!
//! The shape follows the usage report's: a marker entry
//! (`oxsum/evidence-bundle/v1`, with no Cala transaction or money legs)
//! commits the *manifest digest* into the
//! tenant's ledger — `H(oxsum/evidence-manifest/v1)` over the canonical
//! manifest, which lists every artifact's own digest. One marker per
//! `(organization, kind, scope)`, ever: the marker's idempotency key and the
//! table's unique index make a re-request replay the standing bundle. The
//! bundle's JSON is stored at mint — bytea, verbatim — so a re-download
//! serves byte-identical bytes however the catalogs have since moved: the
//! digests commit the artifacts as they stood at mint, and the stored copy
//! keeps the two in lockstep the way `usage_report_rows` froze its subset.
//!
//! What a verifier can check: every artifact re-digests to what the manifest
//! names (a tampered row fails its own digest), every artifact the manifest
//! commits is present (a dropped row fails the manifest itself), the ledger
//! entries behind the money artifacts adopt-verify to their recorded content
//! hashes and include in the signed head, and the marker itself proves the
//! manifest is the one the ledger committed. What remains a claim, honestly
//! spelled in the bundle's `scope` block: the platform's own upstream costs
//! (a different organization's books), anything before the span or outside
//! the organization, and whether the operator counted the tokens the model
//! returned.

#[cfg(test)]
mod publication_tests;

mod application_publication;
mod bundle;
mod corrections;
mod shares;

use std::fmt::Write;

use doubleentry::Hash;
use rand::Rng;
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::error::WalletError;

pub(super) fn invalid(message: &str) -> WalletError {
    WalletError::InvalidInput(message.into())
}

// ── domains, like heads.rs keeps for the older proofs ────────────────────────

/// The document id an evidence-bundle marker's [`doubleentry::DocumentRef`]
/// carries: the bundle's identity, bound to the manifest digest.
pub const EVIDENCE_BUNDLE_DOCUMENT: &str = "oxsum/evidence-bundle/v1";

/// The domain the manifest digest folds under — the canonical manifest bytes,
/// hashed verbatim.
pub const EVIDENCE_MANIFEST_DOMAIN: &[u8] = b"oxsum/evidence-manifest/v1";

/// The domain prefix one artifact's digest hashes under:
/// `H(oxsum/evidence-artifact/v1/<kind>, canonical)` — a usage record's
/// digest cannot be replayed as a statement's.
pub const EVIDENCE_ARTIFACT_DOMAIN: &[u8] = b"oxsum/evidence-artifact/v1/";

/// Every share token starts with this mark, like `oxb-` report links.
pub(super) const SHARE_TOKEN_MARK: &str = "oxe-";
pub(super) const SHARE_TOKEN_BYTES: usize = 32;
/// A share's default life, matching report links.
pub(super) const SHARE_DEFAULT_LIFETIME: Duration = Duration::days(30);
/// The longest expiry a caller may ask for — a share is not a standing grant.
pub(super) const SHARE_MAX_LIFETIME: Duration = Duration::days(90);
/// The longest share label, matching report links.
pub(super) const SHARE_MAX_LABEL: usize = 128;
/// The widest day span a period bundle mints: one year and a day, so a
/// mis-typed `from` cannot mint an unbounded scan.
pub(super) const MAX_PERIOD_DAYS: i64 = 366;

/// A bundle's `scope.covered`/`excluded` block names exactly what the
/// artifacts commit — the honest-scope rule T25 writes into the file itself.
pub(super) const SCOPE_COVERED: &[&str] = &[
    "usageRecords",
    "planStatements",
    "invoiceJournals",
    "paymentOrders",
    "refunds",
    "disputes",
    "creditNotes",
    "requestCorrections",
    "daySeals",
    "ledgerEntries",
];
pub(super) const SCOPE_EXCLUDED: &[&str] = &[
    "upstreamCostFigures",
    "otherOrganizationsData",
    "historyOutsideScope",
    "inFlightOperations",
];

/// Which kind of evidence bundle — the marker, the table's `kind`, and the
/// wire all spell the same word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EvidenceKind {
    /// A closed UTC day span's complete-period bundle.
    Period,
    /// One plan statement's focused bundle.
    Statement,
}

impl EvidenceKind {
    /// The spelling `evidence_bundles.kind` stores and the wire carries.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Period => "period",
            Self::Statement => "statement",
        }
    }

    /// Reads a stored kind back.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "period" => Some(Self::Period),
            "statement" => Some(Self::Statement),
            _ => None,
        }
    }
}

/// One artifact's canonical digest: `H(oxsum/evidence-artifact/v1/<kind>,
/// canonical_json)`. The verifier re-digests the served artifact's canonical
/// form and compares — a served row that differs from the committed one fails
/// here before any ledger check runs.
#[must_use]
pub fn evidence_artifact_digest(kind: &str, canonical_json: &str) -> Hash {
    let mut domain = Vec::with_capacity(EVIDENCE_ARTIFACT_DOMAIN.len() + kind.len());
    domain.extend_from_slice(EVIDENCE_ARTIFACT_DOMAIN);
    domain.extend_from_slice(kind.as_bytes());
    Hash::digest(&domain, canonical_json.as_bytes())
}

/// The manifest digest the marker binds: `H(oxsum/evidence-manifest/v1,
/// canonical_manifest_json)`.
#[must_use]
pub fn evidence_manifest_digest(canonical_manifest_json: &str) -> Hash {
    Hash::digest(EVIDENCE_MANIFEST_DOMAIN, canonical_manifest_json.as_bytes())
}

/// One manifest row: an artifact the bundle commits, named by kind and id.
/// The verifier reads `artifacts` as `{kind: {id: json}}` and checks each
/// against its entry here — an artifact missing from the manifest is
/// unattested, an artifact the manifest names but the bundle lacks is a
/// dropped committed row.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestEntry {
    /// The artifact class, `evidence-artifact/v1/<kind>`'s suffix.
    pub kind: String,
    /// The artifact's own id within its class — a request id, a uuid.
    pub id: String,
    /// The canonical digest, lowercase hex.
    pub digest: String,
}

/// The canonical manifest the marker's `DocumentRef` binds — compact JSON in
/// declaration order, hashed verbatim like `canonical_usage_report`.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceManifestV1<'a> {
    /// Canonical-form version.
    pub v: i64,
    /// `period` or `statement`.
    pub kind: &'a str,
    /// The organization's own id — binds the bundle to its customer, so a
    /// bundle minted for one org cannot be replayed as another's.
    pub organization_id: &'a str,
    /// The scope descriptor: what the artifacts commit and what they say they
    /// do not. Part of the committed bytes, so a bundle cannot quietly drop
    /// the honesty.
    pub covered: &'a [&'a str],
    /// The claim classes the bundle explicitly does not attest, committed in
    /// the digest so a bundle cannot quietly drop the scope.
    pub excluded: &'a [String],
    /// The committed artifacts, sorted by `(kind, id)` — order is
    /// load-bearing, as it is in the usage-report fold.
    pub entries: &'a [ManifestEntry],
}

/// The bundle the API serves and the verifier parses. Serialized verbatim
/// from the stored bytes — the struct is the wire's own documentation.
/// Serialize-only on this side: the stored `bundle_json` is served verbatim,
/// never re-parsed by the writer, and the verifier's own wire structs do the
/// reading — the same split `ProofBundle`'s `Serialize`-only shape keeps.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceBundle {
    /// Always `2` — the field `verify_bundle`'s legacy shape lacks, and the
    /// version `verify_evidence_bundle` dispatches on.
    pub version: i64,
    /// `period` or `statement`.
    pub kind: String,
    /// The marker entry's id — the bundle's own identity and the ledger
    /// anchor `GET /api/v1/entries/{id}/proof` resolves.
    pub bundle_id: String,
    /// Who the bundle belongs to — the verifier pins the manifest's
    /// `organizationId` to it, and a bundle minted for another org fails here.
    pub organization_id: String,
    /// The manifest digest the marker binds, lowercase hex.
    pub manifest_digest: String,
    /// The covered UTC span for `period`; absent on `statement`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period_from: Option<String>,
    /// The end of the covered UTC span for `period`; absent on `statement`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period_to: Option<String>,
    /// The statement a `statement` bundle wraps; absent on `period`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement_id: Option<String>,
    /// The marker's position in the ledger.
    pub anchor_log_index: i64,
    /// The honest-scope block — the committed claims.
    pub scope: EvidenceScope,
    /// The artifacts, grouped: `{"usageRecord": {"<id>": <json>}, …}` — a
    /// two-level object so a verifier can name the missing row without
    /// index arithmetic.
    pub artifacts: serde_json::Map<String, serde_json::Value>,
    /// Every artifact's manifest rows, `(kind, id)` sorted.
    pub manifest: Vec<ManifestEntry>,
    /// The ledger entries the money artifacts point at — each `{entry,
    /// contentHash, proof}` like a usage-report row, proven against `head`.
    /// The marker itself is `entries[0]`.
    pub entries: Vec<EvidenceEntryBundle>,
    /// The ledger head every entry's proof pins to.
    pub head: doubleentry::TreeHead,
    /// The operator-signed note over `head`, when the deployment signs heads.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The signing key's name, when the head was signed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_name: Option<String>,
    /// The signing key's public key, hex-encoded, when the head was signed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    /// The signing key's own hash, hex-encoded, when the head was signed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_hash: Option<String>,
}

/// The scope block a bundle prints — the same arrays the manifest commits.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceScope {
    /// The artifact classes the bundle commits.
    pub covered: Vec<String>,
    /// What it does not attest — each entry a claim class from
    /// `docs/proofs.md`: the platform's supplier costs (an upstream invoice
    /// is the operator's own books), another organization's rows, history
    /// outside the scope, and operations still in flight.
    pub excluded: Vec<String>,
    /// Whether the deployment opted upstream cost figures in — when `false`
    /// the usage artifacts carry `costBasis` but no `upstreamCostMinor`,
    /// and `upstreamCostFigures` stays on the excluded list.
    pub upstream_cost_included: bool,
}

/// One ledger entry in the bundle — the same wire `ReportEntryBundle`
/// carries: the entry's full encoding, its recorded content hash, and its
/// inclusion proof against `head`, plus the `(kind, id)` of the artifact
/// that asked for it.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceEntryBundle {
    /// The versioned event with its complete actual accounting effects.
    pub entry: oxsum_verify::accounting::EventView,
    /// The content hash the Merkle log commits, lowercase hex.
    pub content_hash: String,
    /// The entry's inclusion proof into `head`.
    pub proof: doubleentry::InclusionProof,
    /// Which committed artifact this entry evidences — the `(kind, id)` pair
    /// of the manifest row it backs (the marker's own row is `"bundle"` and
    /// the bundle id).
    pub for_kind: String,
    /// The id of the committed artifact this entry evidences.
    pub for_id: String,
}

/// A minted bundle's descriptor — what `GET /api/v1/org/evidence-bundles`
/// lists; the stored JSON itself is served only by the download.
#[derive(Debug, Clone)]
pub struct EvidenceBundleRow {
    /// The marker entry's id.
    pub bundle_id: Uuid,
    /// The organization it belongs to.
    pub organization_id: Uuid,
    /// `period` or `statement`.
    pub kind: EvidenceKind,
    /// The covered span for `period`.
    pub period_from: Option<time::Date>,
    /// The end of the covered span for `period`.
    pub period_to: Option<time::Date>,
    /// The statement a `statement` bundle wraps.
    pub statement_id: Option<Uuid>,
    /// The committed manifest digest, lowercase hex.
    pub manifest_digest: String,
    /// The marker's position in the ledger.
    pub anchor_log_index: i64,
    /// Ledger entries the bundle carries.
    pub entry_count: i64,
    /// When the bundle minted.
    pub created_at: OffsetDateTime,
}

/// A share token's descriptor — the API's list answer, never the token.
#[derive(Debug, Clone)]
pub struct EvidenceShare {
    /// The share's own id, used to revoke it.
    pub share_id: Uuid,
    /// The bundle it opens.
    pub bundle_id: Uuid,
    /// The organization that minted it.
    pub organization_id: Uuid,
    /// The organization's own label for the recipient or purpose.
    pub label: Option<String>,
    /// When it was minted.
    pub created_at: OffsetDateTime,
    /// When it stops resolving.
    pub expires_at: OffsetDateTime,
    /// The remaining download budget at mint; `None` means unbounded until expiry.
    pub max_downloads: Option<i32>,
    /// How many downloads the token has served — the audit figure.
    pub download_count: i32,
    /// When the organization revoked it, if it did.
    pub revoked_at: Option<OffsetDateTime>,
    /// When it last served a download.
    pub last_download_at: Option<OffsetDateTime>,
}

/// A freshly minted share: the only time the token is visible.
#[derive(Debug, Clone)]
pub struct MintedEvidenceShare {
    /// The share's descriptor.
    pub share: EvidenceShare,
    /// The plaintext token, answered once and never stored.
    pub token: String,
}

/// What a presented token resolves to — enough for the public download to
/// serve the bundle without a session.
#[derive(Debug, Clone)]
pub struct ResolvedEvidenceShare {
    /// The bundle the share opens.
    pub bundle_id: Uuid,
    /// The organization the bundle belongs to.
    pub organization_id: Uuid,
    /// The token's own id — the audit trail names it.
    pub share_id: Uuid,
}

/// The scope a mint computes and the bundle reports.
pub(super) fn evidence_scope(upstream_cost_included: bool) -> EvidenceScope {
    let mut excluded: Vec<String> = SCOPE_EXCLUDED.iter().map(|s| (*s).to_owned()).collect();
    if upstream_cost_included {
        excluded.retain(|s| s != "upstreamCostFigures");
    }
    EvidenceScope {
        covered: SCOPE_COVERED.iter().map(|s| (*s).to_owned()).collect(),
        excluded,
        upstream_cost_included,
    }
}

/// What a mint collects: the manifest plus the artifact map, gathered under
/// the same transaction that reads them; every entry whose ledger proof is
/// named with the `(kind, id)` of the artifact that wants its proof.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Collector {
    organization_id: Uuid,
    include_upstream_cost: bool,
    manifest: Vec<ManifestEntry>,
    artifacts: serde_json::Map<String, serde_json::Value>,
    entry_ids: Vec<(Uuid, (String, String))>,
    #[serde(default, skip_serializing)]
    bounded: bool,
    #[serde(default, skip_serializing)]
    captured_bytes: usize,
}

impl Collector {
    pub(super) fn row_limit(&self) -> Option<i64> {
        self.bounded.then_some(1001)
    }
    pub(super) fn check_rows(&self, count: usize) -> Result<(), WalletError> {
        if self.bounded && count > 1000 {
            return Err(WalletError::Conflict(
                "evidence source exceeds 1000 rows".into(),
            ));
        }
        Ok(())
    }
    pub(super) fn new(organization_id: Uuid, include_upstream_cost: bool) -> Self {
        Self {
            organization_id,
            include_upstream_cost,
            manifest: Vec::new(),
            artifacts: serde_json::Map::new(),
            entry_ids: Vec::new(),
            bounded: false,
            captured_bytes: 0,
        }
    }

    /// Records one artifact: its digest joins the manifest, its canonical
    /// value joins the artifact map, and every entry id the artifact named
    /// joins the proof list under this artifact's `(kind, id)`.
    pub(super) fn add(
        &mut self,
        kind: &str,
        id: String,
        value: serde_json::Value,
        canonical: String,
        entry_ids: Vec<Uuid>,
    ) -> Result<(), WalletError> {
        self.captured_bytes = self.captured_bytes.saturating_add(canonical.len());
        if self.bounded
            && (self.manifest.len() >= 1000
                || self.captured_bytes > 4 * 1024 * 1024
                || self.entry_ids.len().saturating_add(entry_ids.len()) > 256)
        {
            return Err(WalletError::Conflict(
                "evidence capture exceeds application limits".into(),
            ));
        }
        let digest = evidence_artifact_digest(kind, &canonical);
        self.manifest.push(ManifestEntry {
            kind: kind.to_owned(),
            id: id.clone(),
            digest: digest.to_hex(),
        });
        // The bucket is always an object — it is created as `json!({})` and
        // only ever has artifacts inserted — so the entry lands without
        // re-checking; a `Value` that is somehow not an object replaces it.
        let bucket = self
            .artifacts
            .entry(kind.to_owned())
            .or_insert_with(|| serde_json::json!({}));
        if !bucket.is_object() {
            *bucket = serde_json::json!({});
        }
        if let serde_json::Value::Object(bucket) = bucket {
            bucket.insert(id.clone(), value);
        }
        for entry_id in entry_ids {
            self.entry_ids
                .push((entry_id, (kind.to_owned(), id.clone())));
        }
        Ok(())
    }

    /// Answers the collected halves: manifest rows, the artifact map, and the
    /// entry list — deduplicated. Sorting is the caller's, since the manifest
    /// order is committed into the digest.
    pub(super) fn finish(self) -> Collected {
        (self.manifest, self.artifacts, self.entry_ids)
    }
}

/// What [`Collector::finish`] hands back: the manifest rows, the `{kind:
/// {id: json}}` artifact map, and the `(entry_id, (kind, id))` proof list.
pub(super) type Collected = (
    Vec<ManifestEntry>,
    serde_json::Map<String, serde_json::Value>,
    Vec<(Uuid, (String, String))>,
);

/// Canonicalizes one artifact's bytes: `serde_json`'s own object ordering is
/// already deterministic for `Value` (BTreeMap-ordered keys), so re-parsing
/// the value and re-serializing gives the exact bytes the verifier will
/// produce from the served JSON — the digest binds the *value*, not this
/// writer's incidental key order.
pub(super) fn canonicalize(value: &serde_json::Value) -> Result<String, WalletError> {
    serde_json::to_string(value).map_err(|e| invalid(&e.to_string()))
}

/// Lowercase hex of a byte slice — the spelling the bundle's key fields carry.
pub(super) fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A new share token: the mark plus 32 random bytes from the operating
/// system's CSPRNG, hex-encoded like an API key secret.
pub(super) fn generate_share_token() -> String {
    let mut bytes = [0u8; SHARE_TOKEN_BYTES];
    rand::rng().fill_bytes(&mut bytes);
    let mut token = String::with_capacity(SHARE_TOKEN_MARK.len() + SHARE_TOKEN_BYTES * 2);
    token.push_str(SHARE_TOKEN_MARK);
    for byte in bytes {
        let _ = write!(token, "{byte:02x}");
    }
    token
}

/// SHA-256 of the token, the only form the database ever holds.
pub(super) fn hash_share_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}
