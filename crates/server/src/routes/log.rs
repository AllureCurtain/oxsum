//! The transparency log's public read routes: proofs, heads and consistency.

use axum::extract::{Extension, Path, State};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use oxsum_core::{Consistency, HeadSigningKey, KeyPublication, Principal, SignedHead, signing_key};

use crate::AppState;
use crate::config::WitnessKey;
use crate::error::{ApiError, ApiQuery};
use crate::routes::{ApiResult, ok, wallet};

pub(crate) async fn proof(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(entry_id): Path<Uuid>,
) -> ApiResult<oxsum_core::ProofBundle> {
    let w = wallet(&state.tenants, principal.organization()).await?;
    // The price binding rides the bundle only when the deployment signs heads;
    // `head_signing_key` would 503 the whole proof where `None` just omits the
    // field, so the optional key is derived here rather than through that helper.
    let key = state
        .config
        .head_signing_seed()
        .map(signing_key)
        .transpose()
        .map_err(|_| ApiError::Internal)?;
    let scope = state.db.customer_record_scope(&principal).await?;
    match w
        .scoped_receipt_proof(
            oxsum_core::EntryId::from_uuid(entry_id),
            key.as_ref(),
            &scope,
        )
        .await?
    {
        Some(bundle) => ok(bundle),
        None => Err(ApiError::not_found()),
    }
}

/// A tree head as the API presents it: size plus the lowercase-hex root.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TreeHeadRes {
    size: u64,
    root: String,
}

impl From<oxsum_core::TreeHead> for TreeHeadRes {
    fn from(head: oxsum_core::TreeHead) -> Self {
        Self {
            size: head.size,
            root: head.root.to_hex(),
        }
    }
}

/// The operator's verifying key, as the API publishes it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VerifyingKeyRes {
    key_name: String,
    public_key: String,
    key_hash: String,
}

impl VerifyingKeyRes {
    fn of(key: &KeyPublication) -> Self {
        use base64::Engine as _;
        Self {
            key_name: key.name.clone(),
            public_key: base64::engine::general_purpose::STANDARD.encode(key.public_key),
            key_hash: key.key_hash.iter().map(|b| format!("{b:02x}")).collect(),
        }
    }
}

/// A signed tree head: the note text, the head it attests, and the key that signed it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SignedTreeHeadRes {
    note: String,
    origin: String,
    #[serde(flatten)]
    key: VerifyingKeyRes,
    size: u64,
    root: String,
}

impl From<SignedHead> for SignedTreeHeadRes {
    fn from(signed: SignedHead) -> Self {
        Self {
            note: signed.note,
            origin: signed.origin,
            key: VerifyingKeyRes::of(&signed.key),
            size: signed.head.size,
            root: signed.head.root.to_hex(),
        }
    }
}

/// A consistency proof between a held head and the current one, with the new head signed.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConsistencyRes {
    note: String,
    #[serde(flatten)]
    key: VerifyingKeyRes,
    old_head: TreeHeadRes,
    head: TreeHeadRes,
    proof: ConsistencyProofRes,
}

/// The latest externally anchored checkpoint: the operator-signed head the
/// `witness-checkpoints` pass last published plus every witness cosignature
/// returned for it (issue #231). `data` is `null` while nothing is anchored —
/// either because no pass ran yet or because `OXSUM_WITNESS_URLS` is empty.
pub(crate) async fn log_checkpoint(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
) -> ApiResult<Option<WitnessCheckpointRes>> {
    let checkpoint = state
        .db
        .witness_checkpoint(principal.organization().id)
        .await?;
    ok(checkpoint.map(|c| WitnessCheckpointRes::with_keys(c, state.config.witness_keys())))
}

/// The anchored checkpoint as the API presents it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WitnessCheckpointRes {
    head_size: i64,
    /// The operator-signed C2SP note, byte for byte.
    note: String,
    /// One entry per witness that cosigned this head.
    cosignatures: Vec<WitnessCosignRes>,
    /// The deployment's pinned witness keyset (`OXSUM_WITNESS_KEYS`, issue
    /// #259) — which `cosignature/v1` key a signature line under each URL must
    /// verify against. A verifier that does not trust the deployment's pinset
    /// substitutes its own.
    witness_keys: Vec<WitnessKeyRes>,
    updated_at: String,
}

/// One pinned witness key as the API presents it (issue #259).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WitnessKeyRes {
    /// The witness endpoint this pin applies to.
    witness_url: String,
    /// The name the signature line carries (`— <keyName> <blob>`).
    key_name: String,
    /// The Ed25519 verifying key, hex.
    public_key: String,
    /// The C2SP cosignature selector the signature line's key hash must equal.
    key_hash: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WitnessCosignRes {
    /// The witness endpoint as configured in `OXSUM_WITNESS_URLS`.
    witness_url: String,
    /// The cosigned C2SP note text returned by the witness.
    note: String,
    first_seen: String,
}

impl WitnessCheckpointRes {
    /// Builds the response: the stored checkpoint plus the deployment's pinned
    /// keyset, which lives on `Config` rather than the row — the pins are a
    /// deployment claim, not per-organization data.
    fn with_keys(c: oxsum_core::WitnessCheckpoint, keys: &[WitnessKey]) -> Self {
        Self {
            head_size: c.head_size,
            note: c.note,
            cosignatures: c
                .cosignatures
                .into_iter()
                .map(|co| WitnessCosignRes {
                    witness_url: co.witness_url,
                    note: co.note,
                    first_seen: co.first_seen.to_string(),
                })
                .collect(),
            witness_keys: keys
                .iter()
                .map(|k| WitnessKeyRes {
                    witness_url: k.witness_url.clone(),
                    key_name: k.key_name.clone(),
                    public_key: k.public_key.clone(),
                    key_hash: k.key_hash.clone(),
                })
                .collect(),
            updated_at: c.updated_at.to_string(),
        }
    }
}

/// A consistency proof in doubleentry's order: the hashes that recompute the new root
/// from the old one.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConsistencyProofRes {
    old_size: u64,
    new_size: u64,
    path: Vec<String>,
}

impl From<Consistency> for ConsistencyRes {
    fn from(c: Consistency) -> Self {
        Self {
            note: c.signed.note.clone(),
            key: VerifyingKeyRes::of(&c.signed.key),
            old_head: c.old_head.into(),
            head: c.signed.head.into(),
            proof: ConsistencyProofRes {
                old_size: c.proof.old_size,
                new_size: c.proof.new_size,
                path: c.proof.path.iter().map(|h| h.to_hex()).collect(),
            },
        }
    }
}

/// The operator's head-signing key for this request, or 503 when the deployment did not
/// configure one.
///
/// Built per request from the seed: an Ed25519 keypair derive is cheap, and this keeps the
/// key material in [`Config`]'s one place rather than threading a `SigningKey` — which is
/// deliberately not `Clone` — through `AppState`.
fn head_signing_key(state: &AppState) -> Result<HeadSigningKey, ApiError> {
    let seed = state.config.head_signing_seed().ok_or_else(|| {
        ApiError::ServiceUnavailable(
            "tree head signing is not configured for this deployment".into(),
        )
    })?;
    // The key name is a constant that satisfies the note rules; a failure here is not a
    // caller error.
    signing_key(seed).map_err(|_| ApiError::Internal)
}

/// The current tree head of the caller's ledger, signed by the operator.
pub(crate) async fn log_head(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
) -> ApiResult<SignedTreeHeadRes> {
    let key = head_signing_key(&state)?;
    let w = wallet(&state.tenants, principal.organization()).await?;
    ok(w.signed_head(&key).await?.into())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ConsistencyQuery {
    from: u64,
}

/// Prove the current head extends the head at `?from=`: the old head recomputed from the
/// log, the new head signed, and the proof between them.
pub(crate) async fn log_consistency(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    ApiQuery(q): ApiQuery<ConsistencyQuery>,
) -> ApiResult<ConsistencyRes> {
    let key = head_signing_key(&state)?;
    let w = wallet(&state.tenants, principal.organization()).await?;
    ok(w.consistency(q.from, &key).await?.into())
}

/// A signed price checkpoint, as `GET /api/v1/log/price-head` serves it: the note
/// text, the price row it attests, and the key that signed it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SignedPriceHeadRes {
    note: String,
    origin: String,
    channel: String,
    model: String,
    version: i64,
    row_hash: String,
    #[serde(flatten)]
    key: VerifyingKeyRes,
}

impl From<oxsum_core::SignedPriceHead> for SignedPriceHeadRes {
    fn from(signed: oxsum_core::SignedPriceHead) -> Self {
        Self {
            note: signed.note,
            origin: signed.origin,
            channel: signed.channel,
            model: signed.model,
            version: signed.version,
            row_hash: signed.row_hash.to_hex(),
            key: VerifyingKeyRes::of(&signed.key),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PriceHeadQuery {
    channel: String,
    model: String,
    /// Absent → the latest version of the (channel, model); a bill that names an
    /// older one asks for it explicitly.
    version: Option<i64>,
}

/// The signed checkpoint of one channel-model price row — `version`'s exact row,
/// or the latest — under the operator's key (issue #204).
///
/// Signing is stateless and deterministic over (key, origin, version, row), so a
/// stored row signs identically whenever it is asked for: a bill under an older
/// version stays checkable after the catalog moves on, and no snapshot table
/// exists to drift.
pub(crate) async fn log_price_head(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    ApiQuery(q): ApiQuery<PriceHeadQuery>,
) -> ApiResult<SignedPriceHeadRes> {
    let key = head_signing_key(&state)?;
    let access = state
        .db
        .serving_access(
            principal.organization().id,
            principal.acting_key().map(|key| key.key_id),
        )
        .await?;
    if !state
        .db
        .catalog_for_access(&access)
        .await?
        .iter()
        .any(|route| route.channel == q.channel && route.model == q.model)
    {
        return Err(ApiError::not_found());
    }
    let Some(row) = oxsum_core::price_row(state.db.pool(), &q.channel, &q.model, q.version).await?
    else {
        return Err(ApiError::not_found());
    };
    let canonical = oxsum_core::canonical_price_row(&q.channel, &row)?;
    ok(
        oxsum_core::sign_price_head(&key, &q.channel, &row, &canonical)
            .map_err(|_| ApiError::Internal)?
            .into(),
    )
}

/// A signed sale-snapshot checkpoint, as `GET /api/v1/log/sale-head` serves it:
/// the note text, the snapshot it attests, and the key that signed it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SignedSaleHeadRes {
    note: String,
    origin: String,
    business_id: Uuid,
    organization_id: Uuid,
    model: String,
    version: i64,
    digest: String,
    row_hash: String,
    #[serde(flatten)]
    key: VerifyingKeyRes,
}

impl From<oxsum_core::SignedSaleHead> for SignedSaleHeadRes {
    fn from(signed: oxsum_core::SignedSaleHead) -> Self {
        Self {
            note: signed.note,
            origin: signed.origin,
            business_id: signed.business_id,
            organization_id: signed.organization_id,
            model: signed.model,
            version: signed.version,
            digest: signed.digest.to_hex(),
            row_hash: signed.row_hash.to_hex(),
            key: VerifyingKeyRes::of(&signed.key),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SaleHeadQuery {
    /// The snapshot digest a settlement committed; when present it selects the
    /// snapshot directly and the other parameters are ignored.
    digest: Option<String>,
    organization_id: Option<Uuid>,
    model: Option<String>,
    /// The instant to resolve the snapshot at; defaults to the current time.
    #[serde(default, with = "time::serde::rfc3339::option")]
    at: Option<time::OffsetDateTime>,
}

/// The signed checkpoint of one resolved customer sale snapshot — the
/// customer-visible terms a settlement priced under — under the operator's key
/// (issue #600). A customer may read only its own sale terms: `organizationId`
/// must be the caller's organization, and a `digest` that resolves to another
/// customer's terms is `not_found`, never a cross-customer read.
pub(crate) async fn log_sale_head(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    ApiQuery(q): ApiQuery<SaleHeadQuery>,
) -> ApiResult<SignedSaleHeadRes> {
    let key = head_signing_key(&state)?;
    let caller = principal.organization().id;
    // A by-terms read names its own organization only — a customer never asks
    // for another customer's sale terms.
    if q.digest.is_none() && q.organization_id.is_some() && q.organization_id != Some(caller) {
        return Err(ApiError::not_found());
    }
    let Some((signed, _row)) = state
        .db
        .sign_sale_snapshot(
            &key,
            q.digest.as_deref(),
            q.organization_id,
            q.model.as_deref(),
            q.at,
        )
        .await?
    else {
        return Err(ApiError::not_found());
    };
    // The signed head names the customer it priced; a digest that resolves to
    // another customer's terms answers `not_found` rather than revealing it.
    if signed.organization_id != caller {
        return Err(ApiError::not_found());
    }
    ok(signed.into())
}

/// The operator's tree-head verifying key. A public key, so no credential: fetching it from
/// the server is convenience, and a verifier must have chosen it through a channel the
/// operator does not control.
pub(crate) async fn log_key(State(state): State<AppState>) -> ApiResult<VerifyingKeyRes> {
    let key = head_signing_key(&state)?;
    ok(VerifyingKeyRes::of(&KeyPublication::of(&key)))
}

/// The entries query: `before` pages the log backwards; `limit` bounds the
/// page (1–100, default 100) — the same bounds `Wallet::entries_page` clamps.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct EntriesQuery {
    before: Option<u64>,
    limit: Option<i64>,
}

/// One ledger entry as the transaction log lists it (issue #234).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LogEntryRes {
    index: u64,
    id: String,
    description: String,
    content_hash: String,
}

/// `GET /api/v1/entries` answers `{rows, nextCursor}`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EntriesRes {
    rows: Vec<LogEntryRes>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<u64>,
}

/// Every entry the organization's append-only log carries, newest first — the
/// dashboard's transaction-log page's data (issue #234).
pub(crate) async fn entries(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    ApiQuery(query): ApiQuery<EntriesQuery>,
) -> ApiResult<EntriesRes> {
    let limit = query.limit.unwrap_or(100);
    if !(1..=100).contains(&limit) {
        return Err(ApiError::Validation("limit must be 1 to 100".into()));
    }
    let w = wallet(&state.tenants, principal.organization()).await?;
    let scope = state.db.customer_record_scope(&principal).await?;
    let page = w
        .scoped_entries_page(query.before, limit as usize, &scope)
        .await?;
    ok(EntriesRes {
        rows: page
            .rows
            .into_iter()
            .map(|entry| LogEntryRes {
                index: entry.index,
                id: entry.id,
                description: entry.description,
                content_hash: entry.content_hash,
            })
            .collect(),
        next_cursor: page.next_cursor,
    })
}

/// List complete account checkpoints; restricted to customer owners and admins.
pub(crate) async fn accounting_periods(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
) -> ApiResult<Vec<oxsum_core::PeriodSeal>> {
    principal.require_customer(oxsum_core::CustomerCapability::AccountManage)?;
    ok(wallet(&state.tenants, principal.organization())
        .await?
        .seals()
        .await?)
}

/// Export a seal and its marker without asserting trust in the supplied head.
pub(crate) async fn accounting_period(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(period): Path<String>,
) -> ApiResult<oxsum_core::PeriodExport> {
    principal.require_customer(oxsum_core::CustomerCapability::AccountManage)?;
    let export = wallet(&state.tenants, principal.organization())
        .await?
        .period_export(&period)
        .await?
        .ok_or_else(ApiError::not_found)?;
    ok(export)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AccountingPageQuery {
    size: u64,
    #[serde(default)]
    start: u64,
    #[serde(default = "accounting_page_limit")]
    limit: u32,
}
fn accounting_page_limit() -> u32 {
    100
}

/// Read every event at one fixed prefix, preserving account-wide authority.
pub(crate) async fn accounting_events(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    ApiQuery(query): ApiQuery<AccountingPageQuery>,
) -> ApiResult<oxsum_core::AccountingEventPage> {
    principal.require_customer(oxsum_core::CustomerCapability::AccountManage)?;
    ok(wallet(&state.tenants, principal.organization())
        .await?
        .accounting_event_page(query.size, query.start, query.limit)
        .await?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountingIdentity {
    protocol: &'static str,
    organization_id: Uuid,
    origin: String,
}
/// Expose the generation identity independently of optional head signing.
pub(crate) async fn accounting_identity(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
) -> ApiResult<AccountingIdentity> {
    let w = wallet(&state.tenants, principal.organization()).await?;
    ok(AccountingIdentity {
        protocol: oxsum_core::ACCOUNTING_EVIDENCE_PROTOCOL,
        organization_id: principal.organization().id,
        origin: w.evidence_origin()?.as_str().to_owned(),
    })
}
