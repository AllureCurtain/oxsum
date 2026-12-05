//! Prices for channels.
use super::types::{CatalogModel, ModelPrice};
use crate::billing::{BillingMode, Price};
use crate::db::Db;
use crate::error::WalletError;
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// The current version of every model of one channel.
pub(super) async fn current_prices(
    db: &Db,
    channel_id: Uuid,
) -> Result<Vec<ModelPrice>, WalletError> {
    prices_of(db, channel_id, Some(1)).await
}

/// The `event`-mode price a metering call resolves: `channel`'s price for
/// `code` — exactly `pinned` when a hold pinned a version, the latest
/// event-mode version otherwise (issue #172). Versions of other modes do not
/// count: a code's event price is only the rows written for metering.
///
/// # Errors
///
/// [`WalletError::Misconfigured`] on a stored row this build cannot read;
/// storage failures surface as [`WalletError`].
pub(crate) async fn event_price(
    connection: &mut sqlx::PgConnection,
    business: Uuid,
    channel: &str,
    code: &str,
    pinned: Option<i64>,
) -> Result<Option<ModelPrice>, WalletError> {
    let row = sqlx::query(
        "SELECT p.model, p.version, p.weight, p.input_price_per_million, \
                p.output_price_per_million, p.max_output_tokens, \
                p.cache_read_price_per_million, p.cache_write_5m_price_per_million, \
                p.cache_write_1h_price_per_million, p.reasoning_price_per_million, \
                p.cost_per_request, p.mode, p.upstream_prices, p.media_terms, p.rules, p.created_at \
         FROM oxsum.channel_prices p JOIN oxsum.channels c USING (channel_id) \
         WHERE c.name = $1 AND p.model = $2 AND p.mode = 'event' AND c.business_id = $4 \
           AND ($3::int IS NULL OR p.version = $3) \
         ORDER BY p.version DESC LIMIT 1",
    )
    .bind(channel)
    .bind(code)
    .bind(pinned.map(|v| v as i32))
    .bind(business)
    .fetch_optional(connection)
    .await?;
    row.map(|row| {
        Ok(ModelPrice {
            model: row.try_get("model")?,
            version: i64::from(row.try_get::<i32, _>("version")?),
            weight: i64::from(row.try_get::<i32, _>("weight")?),
            price: price_from_row(&row)?,
            created_at: row.try_get("created_at")?,
        })
    })
    .transpose()
}

/// One `(channel, model)` price row — `version`'s exact row, or the latest when
/// `version` is `None`: what `GET /api/v1/log/price-head` signs (issue #204).
///
/// `mode` is no filter here: a bill names the version it priced under regardless
/// of the billing mode it was, so the checkpoint must be able to reach any of
/// them.
///
/// # Errors
///
/// [`WalletError::Misconfigured`] on a stored row this build cannot read;
/// storage failures surface as [`WalletError`].
pub async fn price_row(
    pool: &PgPool,
    channel: &str,
    model: &str,
    version: Option<i64>,
) -> Result<Option<ModelPrice>, WalletError> {
    let row = sqlx::query(
        "SELECT p.model, p.version, p.weight, p.input_price_per_million, \
                p.output_price_per_million, p.max_output_tokens, \
                p.cache_read_price_per_million, p.cache_write_5m_price_per_million, \
                p.cache_write_1h_price_per_million, p.reasoning_price_per_million, \
                p.cost_per_request, p.mode, p.upstream_prices, p.media_terms, p.rules, p.created_at \
         FROM oxsum.channel_prices p JOIN oxsum.channels c USING (channel_id) \
         WHERE c.name = $1 AND p.model = $2 \
           AND ($3::int IS NULL OR p.version = $3) \
         ORDER BY p.version DESC LIMIT 1",
    )
    .bind(channel)
    .bind(model)
    .bind(version.map(|v| v as i32))
    .fetch_optional(pool)
    .await?;
    row.map(|row| {
        Ok(ModelPrice {
            model: row.try_get("model")?,
            version: i64::from(row.try_get::<i32, _>("version")?),
            weight: i64::from(row.try_get::<i32, _>("weight")?),
            price: price_from_row(&row)?,
            created_at: row.try_get("created_at")?,
        })
    })
    .transpose()
}

/// Shared append inside an already authorized, channel-locked transaction.
pub(crate) async fn append_price_in(
    connection: &mut sqlx::PgConnection,
    channel_id: Uuid,
    model: &str,
    price: &Price,
    weight: i64,
) -> Result<i64, WalletError> {
    let version: i32 = sqlx::query_scalar(
        "INSERT INTO oxsum.channel_prices \
                 (channel_id, model, version, input_price_per_million, output_price_per_million, \
                  max_output_tokens, cache_read_price_per_million, \
                  cache_write_5m_price_per_million, cache_write_1h_price_per_million, \
                  reasoning_price_per_million, cost_per_request, mode, upstream_prices, rules, \
                  weight, media_terms) \
             SELECT $1, $2, COALESCE(max(version), 0) + 1, $3, $4, $5, $6, $7, $8, $9, $10, $11, \
                    $12, $13, $14, $15 \
             FROM oxsum.channel_prices WHERE channel_id = $1 AND model = $2 \
             RETURNING version",
    )
    .bind(channel_id)
    .bind(model)
    .bind(price.input_price_per_million)
    .bind(price.output_price_per_million)
    .bind(price.max_output_tokens)
    .bind(price.cache_read_price_per_million)
    .bind(price.cache_write_5m_price_per_million)
    .bind(price.cache_write_1h_price_per_million)
    .bind(price.reasoning_price_per_million)
    .bind(price.cost_per_request)
    .bind(price.mode.as_str())
    .bind(
        price
            .upstream
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|error| WalletError::InvalidInput(format!("upstream prices: {error}")))?,
    )
    .bind(if price.rules.is_empty() {
        None
    } else {
        Some(
            serde_json::to_value(&price.rules)
                .map_err(|error| WalletError::InvalidInput(format!("price rules: {error}")))?,
        )
    })
    .bind(weight)
    .bind(
        price
            .media
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(crate::error::invalid)?,
    )
    .fetch_one(&mut *connection)
    .await?;
    Ok(i64::from(version))
}

/// One version per model (`latest`), or all of them.
pub(super) async fn prices_of(
    db: &Db,
    channel_id: Uuid,
    latest: Option<i32>,
) -> Result<Vec<ModelPrice>, WalletError> {
    prices_in(&mut *db.pool().acquire().await?, channel_id, latest).await
}
pub(crate) async fn prices_in(
    connection: &mut sqlx::PgConnection,
    channel_id: Uuid,
    latest: Option<i32>,
) -> Result<Vec<ModelPrice>, WalletError> {
    let rows = sqlx::query(
        "SELECT model, version, weight, input_price_per_million, output_price_per_million, \
                max_output_tokens, cache_read_price_per_million, \
                cache_write_5m_price_per_million, cache_write_1h_price_per_million, \
                reasoning_price_per_million, cost_per_request, mode, upstream_prices, media_terms, rules, \
                created_at \
         FROM (SELECT p.*, row_number() OVER (PARTITION BY model ORDER BY version DESC) AS rank \
               FROM oxsum.channel_prices p WHERE p.channel_id = $1) ranked \
         WHERE $2::int IS NULL OR rank <= $2 \
         ORDER BY model, version DESC",
    )
    .bind(channel_id)
    .bind(latest)
    .fetch_all(connection)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(ModelPrice {
                model: row.try_get("model")?,
                version: i64::from(row.try_get::<i32, _>("version")?),
                weight: i64::from(row.try_get::<i32, _>("weight")?),
                price: price_from_row(row)?,
                created_at: row.try_get("created_at")?,
            })
        })
        .collect()
}

/// The price a `channel_prices` row carries, columns and JSONB slots together.
///
/// A stored `mode` this build cannot name, or rules that do not deserialize,
/// are configuration the gateway cannot price — [`WalletError::Misconfigured`]
/// rather than a bill computed on a guess.
pub(crate) fn price_from_row(row: &sqlx::postgres::PgRow) -> Result<Price, WalletError> {
    let mode: String = row.try_get("mode")?;
    let rules: Option<serde_json::Value> = row.try_get("rules")?;
    let upstream: Option<serde_json::Value> = row.try_get("upstream_prices")?;
    let price = Price {
        input_price_per_million: row.try_get("input_price_per_million")?,
        output_price_per_million: row.try_get("output_price_per_million")?,
        max_output_tokens: row.try_get("max_output_tokens")?,
        cache_read_price_per_million: row.try_get("cache_read_price_per_million")?,
        cache_write_5m_price_per_million: row.try_get("cache_write_5m_price_per_million")?,
        cache_write_1h_price_per_million: row.try_get("cache_write_1h_price_per_million")?,
        reasoning_price_per_million: row.try_get("reasoning_price_per_million")?,
        cost_per_request: row.try_get("cost_per_request")?,
        upstream: upstream
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| {
                WalletError::Misconfigured(format!("stored upstream prices: {error}"))
            })?,
        media: row
            .try_get::<Option<serde_json::Value>, _>("media_terms")?
            .map(serde_json::from_value)
            .transpose()
            .map_err(crate::error::invalid)?,
        mode: BillingMode::parse(&mode).ok_or_else(|| {
            WalletError::Misconfigured(format!("a stored price has unknown mode {mode:?}"))
        })?,
        rules: rules
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| WalletError::Misconfigured(format!("stored price rules: {error}")))?
            .unwrap_or_default(),
    };
    Ok(price)
}

/// A `channel_prices`-join-`channels` row as the catalog answers it.
pub(super) fn catalog_from_row(row: &sqlx::postgres::PgRow) -> Result<CatalogModel, WalletError> {
    Ok(CatalogModel {
        channel: row.try_get("name")?,
        protocol: row.try_get("protocol")?,
        model: row.try_get("model")?,
        version: i64::from(row.try_get::<i32, _>("version")?),
        weight: i64::from(row.try_get::<i32, _>("weight")?),
        price: price_from_row(row)?,
        created_at: row.try_get("created_at")?,
    })
}
