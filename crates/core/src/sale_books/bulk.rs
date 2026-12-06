//! Bulk sale-book derivation from channel supplier costs or official presets.
//!
//! All rates scale using exact integer basis points ([`apply_markup_bps`]),
//! drafts and published versions remain immutable once written, and mutations
//! commit atomically with idempotent replay and audit logging.

use std::collections::{BTreeMap, BTreeSet};

use crate::pricing_decimal::{
    MarkupRoundingMode, derive_sale_price, estimated_margin_bps, supplier_base_price,
};
use crate::{
    BillingMode, BusinessCapability, MediaPricing, Price, SaleTerms, UpstreamPrices, WalletError,
    business_staff as authority, pricing_presets,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

fn default_true() -> bool {
    true
}

/// Source catalog used to derive customer retail sale terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SaleBulkDeriveSource {
    /// Derive from current configured channels' `channel_prices` (using
    /// explicit `upstream` costs when present, else channel rates).
    ChannelSupplierPrices,
    /// Derive from the built-in official model pricing preset catalog.
    OfficialPresets,
}

/// Request to preview (`dryRun: true`) or atomically apply (`dryRun: false`) a
/// bulk markup derivation onto a sale book.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaleBulkDeriveRequest {
    /// Caller-chosen idempotency key; required when `dryRun` is `false`.
    #[serde(default)]
    pub idempotency_key: Option<String>,
    /// Operator-facing audit reason; required when `dryRun` is `false`.
    #[serde(default)]
    pub reason: Option<String>,
    /// Source pricing catalog.
    pub source: SaleBulkDeriveSource,
    /// Optional channel filter (valid only for `channelSupplierPrices`).
    #[serde(default)]
    pub channel_ids: Option<Vec<Uuid>>,
    /// Optional subset of model names; absent selects all source models.
    #[serde(default)]
    pub models: Option<Vec<String>>,
    /// Multiplier in basis points (`10_000` = `1.00x`, `12_000` = `1.20x`).
    pub markup_bps: i64,
    /// Rounding policy for fractional minor units.
    #[serde(default)]
    pub rounding_mode: MarkupRoundingMode,
    /// Whole-percent discount applied after itemization (`0..=100`).
    #[serde(default)]
    pub discount_percent: i64,
    /// Target sale book; `None` resolves the active default or `"default"` book.
    #[serde(default)]
    pub target_book_id: Option<Uuid>,
    /// Create a `"default"` book if no target/default book exists yet.
    #[serde(default)]
    pub create_default_book: bool,
    /// Keep existing models on the target book that are outside this derivation.
    #[serde(default = "default_true")]
    pub merge_existing: bool,
    /// Immediately publish the derived draft as an immutable version.
    #[serde(default)]
    pub auto_publish: bool,
    /// Schedule the newly published version as the active business default.
    #[serde(default)]
    pub schedule_as_default: bool,
    /// Preview derived rates and margins without modifying database state.
    #[serde(default)]
    pub dry_run: bool,
}

/// Per-model row returned by bulk derivation preview or commit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaleBulkDerivePreviewRow {
    /// Model name in the target sale book.
    pub model: String,
    /// Billing mode of the derived terms.
    pub billing_mode: BillingMode,
    /// Base supplier/preset price used for scaling (`upstream` stripped).
    pub supplier_price: Price,
    /// Resulting customer sale terms (`price` + `discountPercent`).
    pub derived_sale_terms: SaleTerms,
    /// Estimated gross margin in basis points on the primary input rate.
    pub estimated_margin_bps: Option<i64>,
}

/// Result returned by [`Db::bulk_derive_sale_terms`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaleBulkDeriveResult {
    /// `true` when changes were persisted (or replayed); `false` on `dryRun`.
    pub applied: bool,
    /// Audit mutation identifier when persisted.
    pub mutation_id: Option<Uuid>,
    /// Target book identifier when resolved or created.
    pub book_id: Option<Uuid>,
    /// Draft revision created or replayed.
    pub draft_revision: Option<i64>,
    /// Published version created or replayed when `autoPublish` was `true`.
    pub published_version: Option<i64>,
    /// Active default schedule identifier when `scheduleAsDefault` was `true`.
    pub default_schedule_id: Option<Uuid>,
    /// Derived per-model breakdown.
    pub rows: Vec<SaleBulkDerivePreviewRow>,
}

/// Options for syncing a newly priced channel model directly into the default sale book.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaleBookSyncOptions {
    /// Multiplier in basis points (`10_000` = `1.00x`).
    pub markup_bps: i64,
    /// Rounding policy for fractional minor units.
    #[serde(default)]
    pub rounding_mode: MarkupRoundingMode,
    /// Whole-percent discount (`0..=100`).
    #[serde(default)]
    pub discount_percent: i64,
    /// Publish and schedule the updated default book immediately.
    #[serde(default)]
    pub auto_publish: bool,
}

fn opt_max(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

fn merge_media(a: Option<&MediaPricing>, b: Option<&MediaPricing>) -> Option<MediaPricing> {
    match (a, b) {
        (Some(x), Some(y)) => Some(MediaPricing {
            input_context_tokens: x.input_context_tokens.max(y.input_context_tokens),
            image_input: x.image_input || y.image_input,
            audio_input: x.audio_input || y.audio_input,
            document_input: x.document_input || y.document_input,
            image_output: x.image_output || y.image_output,
            audio_output: x.audio_output || y.audio_output,
        }),
        (Some(x), None) | (None, Some(x)) => Some(x.clone()),
        (None, None) => None,
    }
}

fn merge_conservative_base(
    existing: &mut Price,
    candidate: &Price,
    model: &str,
) -> Result<(), WalletError> {
    if existing.mode != candidate.mode {
        return Err(super::invalid(&format!(
            "conflicting billing modes for model {model}"
        )));
    }
    existing.input_price_per_million = existing
        .input_price_per_million
        .max(candidate.input_price_per_million);
    existing.output_price_per_million = existing
        .output_price_per_million
        .max(candidate.output_price_per_million);
    existing.max_output_tokens = existing.max_output_tokens.max(candidate.max_output_tokens);
    existing.cache_read_price_per_million = opt_max(
        existing.cache_read_price_per_million,
        candidate.cache_read_price_per_million,
    );
    existing.cache_write_5m_price_per_million = opt_max(
        existing.cache_write_5m_price_per_million,
        candidate.cache_write_5m_price_per_million,
    );
    existing.cache_write_1h_price_per_million = opt_max(
        existing.cache_write_1h_price_per_million,
        candidate.cache_write_1h_price_per_million,
    );
    existing.reasoning_price_per_million = opt_max(
        existing.reasoning_price_per_million,
        candidate.reasoning_price_per_million,
    );
    existing.cost_per_request = opt_max(existing.cost_per_request, candidate.cost_per_request);
    existing.media = merge_media(existing.media.as_ref(), candidate.media.as_ref());
    Ok(())
}

fn validate_bulk_request(
    request: &SaleBulkDeriveRequest,
) -> Result<Option<BTreeSet<String>>, WalletError> {
    if !(1..=crate::pricing_decimal::MAX_MARKUP_BPS).contains(&request.markup_bps) {
        return Err(super::invalid("markupBps must be between 1 and 1000000"));
    }
    if !(0..=100).contains(&request.discount_percent) {
        return Err(super::invalid("discountPercent must be 0..=100"));
    }
    if request.schedule_as_default && !request.auto_publish {
        return Err(super::invalid(
            "scheduleAsDefault requires autoPublish to be true",
        ));
    }
    if let Some(channels) = &request.channel_ids {
        if request.source != SaleBulkDeriveSource::ChannelSupplierPrices {
            return Err(super::invalid(
                "channelIds filter only applies to channelSupplierPrices",
            ));
        }
        if channels.is_empty() {
            return Err(super::invalid("channelIds filter cannot be empty"));
        }
    }
    let model_filter = match &request.models {
        None => None,
        Some(models) => {
            if models.is_empty() || models.len() > 500 {
                return Err(super::invalid(
                    "models filter must contain 1 to 500 model names",
                ));
            }
            let mut set = BTreeSet::new();
            for model in models {
                super::model_name(model)?;
                set.insert(model.clone());
            }
            Some(set)
        }
    };
    if !request.dry_run {
        let key = request
            .idempotency_key
            .as_deref()
            .ok_or_else(|| super::invalid("idempotencyKey is required when dryRun is false"))?;
        let reason = request
            .reason
            .as_deref()
            .ok_or_else(|| super::invalid("reason is required when dryRun is false"))?;
        authority::validate(key, Some(reason))?;
    }
    Ok(model_filter)
}

async fn collect_channel_bases(
    tx: &mut crate::FinancialOp,
    business: Uuid,
    channel_ids: Option<&[Uuid]>,
    model_filter: Option<&BTreeSet<String>>,
    before_created_at: Option<OffsetDateTime>,
) -> Result<BTreeMap<String, Price>, WalletError> {
    let rows = sqlx::query(
        "SELECT DISTINCT ON (p.channel_id, p.model) \
                p.channel_id, p.model, p.input_price_per_million, p.output_price_per_million, \
                p.max_output_tokens, p.cache_read_price_per_million, \
                p.cache_write_5m_price_per_million, p.cache_write_1h_price_per_million, \
                p.reasoning_price_per_million, p.cost_per_request, p.mode, p.upstream_prices, \
                p.media_terms, p.rules \
         FROM oxsum.channel_prices p \
         JOIN oxsum.channels c USING (channel_id) \
         WHERE c.business_id = $1 \
           AND ($2::uuid[] IS NULL OR p.channel_id = ANY($2)) \
           AND ($3::timestamptz IS NULL OR p.created_at <= $3) \
         ORDER BY p.channel_id, p.model, p.version DESC",
    )
    .bind(business)
    .bind(channel_ids)
    .bind(before_created_at)
    .fetch_all(tx.connection())
    .await?;

    let mut bases: BTreeMap<String, Price> = BTreeMap::new();
    for row in rows {
        let model: String = row.try_get("model")?;
        if model_filter.is_some_and(|filter| !filter.contains(&model)) {
            continue;
        }
        let price = crate::channels::price_from_row(&row)?;
        let candidate = supplier_base_price(&price);
        if let Some(existing) = bases.get_mut(&model) {
            merge_conservative_base(existing, &candidate, &model)?;
        } else {
            bases.insert(model, candidate);
        }
    }
    Ok(bases)
}

fn collect_preset_bases(model_filter: Option<&BTreeSet<String>>) -> BTreeMap<String, Price> {
    let mut bases = BTreeMap::new();
    for preset in pricing_presets::list_presets(None, None) {
        if model_filter.is_some_and(|filter| !filter.contains(&preset.model)) {
            continue;
        }
        bases.insert(preset.model, supplier_base_price(&preset.price));
    }
    bases
}

fn build_rows(
    bases: BTreeMap<String, Price>,
    model_filter: Option<&BTreeSet<String>>,
    markup_bps: i64,
    rounding: MarkupRoundingMode,
    discount_percent: i64,
) -> Result<(Vec<SaleBulkDerivePreviewRow>, crate::SaleModelMap), WalletError> {
    if let Some(filter) = model_filter {
        for requested in filter {
            if !bases.contains_key(requested) {
                return Err(WalletError::NotFound(format!(
                    "model {requested} was not found in the selected pricing source"
                )));
            }
        }
    }
    if bases.is_empty() {
        return Err(WalletError::NotFound(
            "no models matched the selected pricing source".into(),
        ));
    }
    let mut rows = Vec::with_capacity(bases.len());
    let mut map = BTreeMap::new();
    for (model, base) in bases {
        let derived = derive_sale_price(&base, markup_bps, rounding)?;
        let terms = SaleTerms {
            price: derived,
            discount_percent,
        };
        terms.validate()?;
        let margin_bps = estimated_margin_bps(
            base.input_price_per_million,
            terms.price.price().input_price_per_million,
        );
        rows.push(SaleBulkDerivePreviewRow {
            model: model.clone(),
            billing_mode: base.mode,
            supplier_price: base,
            derived_sale_terms: terms.clone(),
            estimated_margin_bps: margin_bps,
        });
        map.insert(model, terms);
    }
    Ok((rows, map))
}

async fn active_default_schedule_in(
    tx: &mut crate::FinancialOp,
    business: Uuid,
    now: OffsetDateTime,
) -> Result<Option<(Uuid, Uuid)>, WalletError> {
    let row = sqlx::query(
        "SELECT s.schedule_id, s.book_id \
         FROM oxsum.sale_schedules s \
         LEFT JOIN oxsum.sale_schedule_ends e USING (schedule_id) \
         WHERE s.business_id = $1 AND s.kind = 'default' \
           AND s.effective_from <= $2 \
           AND (COALESCE(e.effective_until, s.scheduled_until) IS NULL \
                OR COALESCE(e.effective_until, s.scheduled_until) > $2) \
         ORDER BY s.effective_from DESC, s.schedule_id DESC \
         LIMIT 1",
    )
    .bind(business)
    .bind(now)
    .fetch_optional(tx.connection())
    .await?;
    row.map(|r| Ok((r.try_get("schedule_id")?, r.try_get("book_id")?)))
        .transpose()
}

async fn next_future_default_start_in(
    tx: &mut crate::FinancialOp,
    business: Uuid,
    now: OffsetDateTime,
) -> Result<Option<OffsetDateTime>, WalletError> {
    sqlx::query_scalar::<_, Option<OffsetDateTime>>(
        "SELECT min(s.effective_from) \
         FROM oxsum.sale_schedules s \
         LEFT JOIN oxsum.sale_schedule_ends e USING (schedule_id) \
         WHERE s.business_id = $1 AND s.kind = 'default' \
           AND s.effective_from > $2 \
           AND (COALESCE(e.effective_until, s.scheduled_until) IS NULL \
                OR COALESCE(e.effective_until, s.scheduled_until) > s.effective_from)",
    )
    .bind(business)
    .bind(now)
    .fetch_one(tx.connection())
    .await
    .map_err(Into::into)
}

async fn resolve_target_book_in(
    tx: &mut crate::FinancialOp,
    business: Uuid,
    explicit_book_id: Option<Uuid>,
    create_default_book: bool,
    now: OffsetDateTime,
) -> Result<Uuid, WalletError> {
    if let Some(book_id) = explicit_book_id {
        super::store::owned_book(tx, business, book_id).await?;
        return Ok(book_id);
    }
    if let Some((_, book_id)) = active_default_schedule_in(tx, business, now).await? {
        return Ok(book_id);
    }
    if let Some(book_id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT book_id FROM oxsum.sale_books WHERE business_id = $1 AND name = 'default'",
    )
    .bind(business)
    .fetch_optional(tx.connection())
    .await?
    {
        return Ok(book_id);
    }
    if create_default_book {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO oxsum.sale_books (business_id, book_id, name) VALUES ($1, $2, 'default')",
        )
        .bind(business)
        .bind(id)
        .execute(tx.connection())
        .await?;
        return Ok(id);
    }
    Err(WalletError::NotFound(
        "no target or default sale book found; pass targetBookId or createDefaultBook: true".into(),
    ))
}

struct BookWriteOptions {
    merge_existing: bool,
    auto_publish: bool,
    schedule_as_default: bool,
}

async fn write_book_revision_in(
    tx: &mut crate::FinancialOp,
    business: Uuid,
    book_id: Uuid,
    derived_models: &crate::SaleModelMap,
    options: BookWriteOptions,
    now: OffsetDateTime,
) -> Result<(i64, Option<i64>, Option<Uuid>), WalletError> {
    let latest_draft: Option<(i64, serde_json::Value)> = sqlx::query(
        "SELECT revision, models FROM oxsum.sale_drafts WHERE book_id = $1 ORDER BY revision DESC LIMIT 1",
    )
    .bind(book_id)
    .fetch_optional(tx.connection())
    .await?
    .map(|r| Ok::<_, WalletError>((r.try_get("revision")?, r.try_get("models")?)))
    .transpose()?;

    let current_rev = latest_draft.as_ref().map_or(0, |(rev, _)| *rev);
    let mut final_models: crate::SaleModelMap = if options.merge_existing {
        match latest_draft {
            Some((_, val)) => super::stored(val)?,
            None => BTreeMap::new(),
        }
    } else {
        BTreeMap::new()
    };
    for (model, terms) in derived_models {
        final_models.insert(model.clone(), terms.clone());
    }
    super::types::validate_models(&final_models)?;

    let draft_revision = current_rev
        .checked_add(1)
        .ok_or_else(|| super::invalid("sale revision exhausted"))?;
    sqlx::query("INSERT INTO oxsum.sale_drafts (book_id, revision, models) VALUES ($1, $2, $3)")
        .bind(book_id)
        .bind(draft_revision)
        .bind(json!(final_models))
        .execute(tx.connection())
        .await?;

    let published_version = if options.auto_publish {
        let current_ver: i64 = sqlx::query_scalar(
            "SELECT COALESCE(max(version), 0) FROM oxsum.sale_versions WHERE book_id = $1",
        )
        .bind(book_id)
        .fetch_one(tx.connection())
        .await?;
        let next_ver = current_ver
            .checked_add(1)
            .ok_or_else(|| super::invalid("sale version exhausted"))?;
        sqlx::query(
            "INSERT INTO oxsum.sale_versions (business_id, book_id, version, draft_revision) VALUES ($1, $2, $3, $4)",
        )
        .bind(business)
        .bind(book_id)
        .bind(next_ver)
        .bind(draft_revision)
        .execute(tx.connection())
        .await?;
        Some(next_ver)
    } else {
        None
    };

    let schedule_id =
        if let (true, Some(version)) = (options.schedule_as_default, published_version) {
            let active = active_default_schedule_in(tx, business, now)
                .await?
                .map(|(id, _)| id);
            let until = next_future_default_start_in(tx, business, now).await?;
            let mut next = super::store::new_schedule("default", None, until, now)?;
            next.book_id = Some(book_id);
            next.version = Some(version);
            Some(super::store::add_schedule(tx, business, next, active, now).await?)
        } else {
            None
        };

    Ok((draft_revision, published_version, schedule_id))
}

/// Syncs a single channel model price into the business's default sale book
/// inside an already-open provider mutation transaction.
pub(crate) async fn sync_model_to_default_book_in(
    tx: &mut crate::FinancialOp,
    business: Uuid,
    model: &str,
    price: &Price,
    options: &SaleBookSyncOptions,
) -> Result<(), WalletError> {
    if !(0..=100).contains(&options.discount_percent) {
        return Err(super::invalid("discountPercent must be 0..=100"));
    }
    let now: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(tx.connection())
        .await?;
    let base = supplier_base_price(price);
    let derived = derive_sale_price(&base, options.markup_bps, options.rounding_mode)?;
    let terms = SaleTerms {
        price: derived,
        discount_percent: options.discount_percent,
    };
    terms.validate()?;
    let mut map = BTreeMap::new();
    map.insert(model.to_owned(), terms);
    let book_id = resolve_target_book_in(tx, business, None, true, now).await?;
    write_book_revision_in(
        tx,
        business,
        book_id,
        &map,
        BookWriteOptions {
            merge_existing: true,
            auto_publish: options.auto_publish,
            schedule_as_default: options.auto_publish,
        },
        now,
    )
    .await?;
    Ok(())
}

/// Converts a channel/preset price into an explicit [`UpstreamPrices`] block
/// when populating supplier costs from a preset.
#[must_use]
pub(crate) fn upstream_from_price(price: &Price) -> UpstreamPrices {
    if let Some(up) = &price.upstream {
        return up.clone();
    }
    UpstreamPrices {
        input_price_per_million: Some(price.input_price_per_million),
        output_price_per_million: Some(price.output_price_per_million),
        cache_read_price_per_million: price.cache_read_price_per_million,
        cache_write_5m_price_per_million: price.cache_write_5m_price_per_million,
        cache_write_1h_price_per_million: price.cache_write_1h_price_per_million,
        reasoning_price_per_million: price.reasoning_price_per_million,
        cost_per_request: price.cost_per_request,
    }
}

/// Canonical request payload stored for `bulk-derive` idempotency verification.
fn replay_fingerprint(request: &SaleBulkDeriveRequest) -> serde_json::Value {
    json!({
        "reason": request.reason,
        "source": request.source,
        "channelIds": request.channel_ids,
        "models": request.models,
        "markupBps": request.markup_bps,
        "roundingMode": request.rounding_mode,
        "discountPercent": request.discount_percent,
        "targetBookId": request.target_book_id,
        "createDefaultBook": request.create_default_book,
        "mergeExisting": request.merge_existing,
        "autoPublish": request.auto_publish,
        "scheduleAsDefault": request.schedule_as_default,
    })
}

impl crate::Db {
    /// Previews (`dryRun: true`) or atomically derives and writes customer retail
    /// sale terms onto a sale book from supplier channel prices or official
    /// pricing presets.
    ///
    /// # Errors
    ///
    /// [`WalletError::Forbidden`] when lacking [`BusinessCapability::CatalogWrite`],
    /// [`WalletError::Conflict`] when an `idempotencyKey` is reused with changed
    /// parameters, [`WalletError::NotFound`] when requested models or target book
    /// are missing, or [`WalletError::InvalidInput`] on invalid markup/rounding.
    pub async fn bulk_derive_sale_terms(
        &self,
        token: &str,
        request: &SaleBulkDeriveRequest,
    ) -> Result<SaleBulkDeriveResult, WalletError> {
        let model_filter = validate_bulk_request(request)?;
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        let actor = authority::require_capability(
            &mut tx,
            business,
            token,
            BusinessCapability::CatalogWrite,
        )
        .await?;

        if request.dry_run {
            let bases = match request.source {
                SaleBulkDeriveSource::ChannelSupplierPrices => {
                    collect_channel_bases(
                        &mut tx,
                        business,
                        request.channel_ids.as_deref(),
                        model_filter.as_ref(),
                        None,
                    )
                    .await?
                }
                SaleBulkDeriveSource::OfficialPresets => {
                    collect_preset_bases(model_filter.as_ref())
                }
            };
            let (rows, _) = build_rows(
                bases,
                model_filter.as_ref(),
                request.markup_bps,
                request.rounding_mode,
                request.discount_percent,
            )?;
            tx.commit().await?;
            return Ok(SaleBulkDeriveResult {
                applied: false,
                mutation_id: None,
                book_id: request.target_book_id,
                draft_revision: None,
                published_version: None,
                default_schedule_id: None,
                rows,
            });
        }

        let idempotency_key = request
            .idempotency_key
            .as_deref()
            .ok_or_else(|| super::invalid("idempotencyKey is required"))?;
        let fingerprint = replay_fingerprint(request);
        if let Some(mutation_id) = authority::replay(
            &mut tx,
            business,
            actor.user_id,
            idempotency_key,
            "business.sale.bulk_derive",
            &fingerprint,
        )
        .await?
        {
            let row = sqlx::query(
                "SELECT resource_id, revision FROM oxsum.sale_mutation_results WHERE mutation_id = $1",
            )
            .bind(mutation_id)
            .fetch_one(tx.connection())
            .await?;
            let book_id: Uuid = row.try_get("resource_id")?;
            let draft_revision: i64 =
                row.try_get::<Option<i64>, _>("revision")?.ok_or_else(|| {
                    WalletError::Misconfigured("missing draft revision on replay".into())
                })?;
            let draft_created_at: OffsetDateTime = sqlx::query_scalar(
                "SELECT created_at FROM oxsum.sale_drafts WHERE book_id = $1 AND revision = $2",
            )
            .bind(book_id)
            .bind(draft_revision)
            .fetch_one(tx.connection())
            .await?;
            let published_version = if request.auto_publish {
                sqlx::query_scalar::<_, i64>(
                    "SELECT version FROM oxsum.sale_versions WHERE book_id = $1 AND draft_revision = $2",
                )
                .bind(book_id)
                .bind(draft_revision)
                .fetch_optional(tx.connection())
                .await?
            } else {
                None
            };
            let default_schedule_id =
                if let (true, Some(ver)) = (request.schedule_as_default, published_version) {
                    sqlx::query_scalar::<_, Uuid>(
                        "SELECT schedule_id FROM oxsum.sale_schedules \
                     WHERE business_id = $1 AND book_id = $2 AND version = $3 AND kind = 'default' \
                     ORDER BY created_at DESC LIMIT 1",
                    )
                    .bind(business)
                    .bind(book_id)
                    .bind(ver)
                    .fetch_optional(tx.connection())
                    .await?
                } else {
                    None
                };
            let bases = match request.source {
                SaleBulkDeriveSource::ChannelSupplierPrices => {
                    collect_channel_bases(
                        &mut tx,
                        business,
                        request.channel_ids.as_deref(),
                        model_filter.as_ref(),
                        Some(draft_created_at),
                    )
                    .await?
                }
                SaleBulkDeriveSource::OfficialPresets => {
                    collect_preset_bases(model_filter.as_ref())
                }
            };
            let (rows, _) = build_rows(
                bases,
                model_filter.as_ref(),
                request.markup_bps,
                request.rounding_mode,
                request.discount_percent,
            )?;
            tx.commit().await?;
            return Ok(SaleBulkDeriveResult {
                applied: true,
                mutation_id: Some(mutation_id),
                book_id: Some(book_id),
                draft_revision: Some(draft_revision),
                published_version,
                default_schedule_id,
                rows,
            });
        }

        let now: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(tx.connection())
            .await?;
        let bases = match request.source {
            SaleBulkDeriveSource::ChannelSupplierPrices => {
                collect_channel_bases(
                    &mut tx,
                    business,
                    request.channel_ids.as_deref(),
                    model_filter.as_ref(),
                    None,
                )
                .await?
            }
            SaleBulkDeriveSource::OfficialPresets => collect_preset_bases(model_filter.as_ref()),
        };
        let (rows, derived_models) = build_rows(
            bases,
            model_filter.as_ref(),
            request.markup_bps,
            request.rounding_mode,
            request.discount_percent,
        )?;
        let book_id = resolve_target_book_in(
            &mut tx,
            business,
            request.target_book_id,
            request.create_default_book,
            now,
        )
        .await?;
        let (draft_revision, published_version, default_schedule_id) = write_book_revision_in(
            &mut tx,
            business,
            book_id,
            &derived_models,
            BookWriteOptions {
                merge_existing: request.merge_existing,
                auto_publish: request.auto_publish,
                schedule_as_default: request.schedule_as_default,
            },
            now,
        )
        .await?;

        let mutation_id = authority::record(
            &mut tx,
            business,
            actor.user_id,
            idempotency_key,
            "business.sale.bulk_derive",
            &fingerprint,
        )
        .await?
        .id;
        sqlx::query(
            "INSERT INTO oxsum.sale_mutation_results (mutation_id, resource_id, revision) VALUES ($1, $2, $3)",
        )
        .bind(mutation_id)
        .bind(book_id)
        .bind(draft_revision)
        .execute(tx.connection())
        .await?;
        tx.commit().await?;

        Ok(SaleBulkDeriveResult {
            applied: true,
            mutation_id: Some(mutation_id),
            book_id: Some(book_id),
            draft_revision: Some(draft_revision),
            published_version,
            default_schedule_id,
            rows,
        })
    }
}
