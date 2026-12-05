//! Token-window, daily rollup, margin, and anomaly usage queries.

use std::collections::HashMap;

use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{Margin, UsageDay};
use crate::billing::SettlementKind;
use crate::db::Db;
use crate::error::WalletError;

impl Db {
    /// How many tokens a key has settled inside the trailing minute, and when
    /// the window next frees — the two figures a `tokensPerMinute` admission
    /// check needs (issue #203).
    ///
    /// Returns `(settled_tokens, retry_after_secs)`: the sum over
    /// `oxsum.tpm_windows` rows inside the window, and the seconds until the
    /// oldest in-window row ages out — `0` on an empty window, so an admitted
    /// request reads a harmless retry_after. Durable by design: RPM counts
    /// requests spent at admission and lives in the in-process limiter, while
    /// TPM counts tokens actually settled, so the read is a Postgres sum.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn tpm_window(&self, key_id: Uuid) -> Result<(i64, u64), WalletError> {
        let row = sqlx::query(
            "SELECT COALESCE(sum(tokens), 0)::bigint AS settled, \
                    min(window_start) AS oldest \
             FROM oxsum.tpm_windows \
             WHERE key_id = $1 AND scope = '' \
               AND window_start > now() - interval '60 seconds'",
        )
        .bind(key_id)
        .fetch_one(self.pool())
        .await?;
        let settled: i64 = row.try_get("settled")?;
        // The row frees when it is 60s old. `whole_seconds` truncates, so the
        // difference is already the ceiling; `.max(0)` guards clock skew, and
        // the header site applies its own `.max(1)` floor.
        let retry_after = match row.try_get::<Option<OffsetDateTime>, _>("oldest")? {
            Some(oldest) => {
                (60 - (OffsetDateTime::now_utc() - oldest).whole_seconds()).max(0) as u64
            }
            None => 0,
        };
        Ok((settled, retry_after))
    }

    /// [`tpm_window`](Self::tpm_window) for one named bucket: the trailing-minute
    /// sum and retry-after anchor over `oxsum.tpm_windows` rows whose `scope`
    /// matches. A `TagScope::scope_name` result is the caller's `scope` — the
    /// tag-scoped cap a turn checks is read from the same bucket the turn just
    /// accrued into (issue #209). The plain window is `tpm_window` (`scope = ''`).
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn tpm_window_scoped(
        &self,
        key_id: Uuid,
        scope: &str,
    ) -> Result<(i64, u64), WalletError> {
        let row = sqlx::query(
            "SELECT COALESCE(sum(tokens), 0)::bigint AS settled, \
                    min(window_start) AS oldest \
             FROM oxsum.tpm_windows \
             WHERE key_id = $1 AND scope = $2 \
               AND window_start > now() - interval '60 seconds'",
        )
        .bind(key_id)
        .bind(scope)
        .fetch_one(self.pool())
        .await?;
        let settled: i64 = row.try_get("settled")?;
        let retry_after = match row.try_get::<Option<OffsetDateTime>, _>("oldest")? {
            Some(oldest) => {
                (60 - (OffsetDateTime::now_utc() - oldest).whole_seconds()).max(0) as u64
            }
            None => 0,
        };
        Ok((settled, retry_after))
    }

    /// One organization's daily usage rollup, `[from, to]` inclusive, as the
    /// usage dashboard reads it (roadmap P3-3, issue #126).
    ///
    /// Rows come back one per `(day, channel, model, key)`, already narrowed to
    /// the caller's [`crate::CustomerRecordScope`]: a member reads their own
    /// keys' days plus the unattributed (`NULL`) shared usage, the same rule
    /// the bills page applies to the ledger — pushed into the query so the
    /// read never drags the organization's whole window across the wire to
    /// discard most of it in Rust.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn usage_daily(
        &self,
        tenant_id: &str,
        from: time::Date,
        to: time::Date,
        scope: &crate::CustomerRecordScope,
    ) -> Result<Vec<UsageDay>, WalletError> {
        // `key_ids` is the simple-form text the scope carries; `uuid[]` keeps
        // the comparison in the column's own type. A `None` set means every
        // key is visible — a NULL bind skips the filter entirely.
        let key_ids: Option<Vec<Uuid>> = scope.key_ids.as_ref().map(|ids| {
            ids.iter()
                .filter_map(|id| Uuid::parse_str(id).ok())
                .collect()
        });
        let rows = sqlx::query(
            "SELECT day, key_id, channel, model, turns, \
                    input_tokens, output_tokens, cached_tokens, reasoning_tokens, \
                    charged_minor \
             FROM oxsum.usage_daily \
             WHERE tenant_id = $1 AND day >= $2 AND day <= $3 \
               AND ((key_id IS NULL AND $4::bool) \
                    OR (key_id IS NOT NULL AND ($5::uuid[] IS NULL OR key_id = ANY($5)))) \
             ORDER BY day, channel, model, key_id",
        )
        .bind(tenant_id)
        .bind(from)
        .bind(to)
        .bind(scope.include_unattributed)
        .bind(key_ids)
        .fetch_all(self.pool())
        .await?;
        let mut days = Vec::with_capacity(rows.len());
        for row in &rows {
            days.push(UsageDay {
                day: row.try_get("day")?,
                key_id: row.try_get("key_id")?,
                channel: row.try_get("channel")?,
                model: row.try_get("model")?,
                turns: row.try_get("turns")?,
                input_tokens: row.try_get("input_tokens")?,
                output_tokens: row.try_get("output_tokens")?,
                cached_tokens: row.try_get("cached_tokens")?,
                reasoning_tokens: row.try_get("reasoning_tokens")?,
                charged_minor: row.try_get("charged_minor")?,
            });
        }
        Ok(days)
    }

    /// The charged-versus-upstream sums per `(channel, model)` the admin margin
    /// view answers (roadmap P1-6, issue #112).
    ///
    /// `untrackedTurns` is the first number a coverage gap shows up in — a price
    /// without an `upstream` block, swept turns, history — and where upstream
    /// misbilling would hide if a channel were priced but not tracked.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn margin(&self) -> Result<Vec<Margin>, WalletError> {
        // `provider_billed_minor` is channel-scoped: the LEFT JOIN maps the
        // usage row's channel *name* through `oxsum.channels` to the bill's
        // `channel_id`, then sums that channel's whole bill history. The same
        // total repeats on every model row of the channel — documented on the
        // field, so a reader dedupes by channel rather than sums the column.
        let rows = sqlx::query(
            "SELECT u.channel, u.model, count(*) AS turns, \
                    COALESCE(sum(u.charged_minor), 0)::bigint AS charged_minor, \
                    COALESCE(sum(u.upstream_cost_minor), 0)::bigint AS upstream_cost_minor, \
                    count(*) FILTER (WHERE u.upstream_cost_minor IS NULL) AS untracked_turns, \
                    (SELECT sum(b.provider_billed_minor)::bigint \
                     FROM oxsum.upstream_bills b \
                     JOIN oxsum.channels c ON c.channel_id = b.channel_id \
                     WHERE c.name = u.channel) AS provider_billed_minor \
             FROM oxsum.usage_records u \
             GROUP BY u.channel, u.model \
             ORDER BY u.channel, u.model",
        )
        .fetch_all(self.pool())
        .await?;
        let mut margin = Vec::with_capacity(rows.len());
        for row in &rows {
            margin.push(Margin {
                channel: row.try_get("channel")?,
                model: row.try_get("model")?,
                turns: row.try_get("turns")?,
                charged_minor: row.try_get("charged_minor")?,
                upstream_cost_minor: row.try_get("upstream_cost_minor")?,
                provider_billed_minor: row.try_get("provider_billed_minor")?,
                untracked_turns: row.try_get("untracked_turns")?,
            });
        }
        Ok(margin)
    }

    /// The upstream cost and the anomalous-row count for each request id, one
    /// map for the anomalies endpoint to score against (issue #263).
    ///
    /// A request id repeats when the same `x-oxsum-request-id` settles more than
    /// one anomalous row — the repeat-offender signal. `prior` counts every
    /// anomalous row the id carries, so the first anomalous settle reads 1 and
    /// each further one reads higher; the scorer turns it into a capped term.
    /// `upstream_cost_minor` is `None` where the row never tracked it (an
    /// untracked price, a swept hold, history).
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn anomaly_inputs(
        &self,
        request_ids: &[String],
    ) -> Result<HashMap<String, (Option<i64>, i64)>, WalletError> {
        if request_ids.is_empty() {
            return Ok(HashMap::new());
        }
        // Anomalous kinds, the same set the admin page reviews.
        let rows = sqlx::query(
            "SELECT request_id, \
                    max(upstream_cost_minor) AS upstream_cost_minor, \
                    count(*) FILTER (WHERE kind = ANY($2)) AS prior \
             FROM oxsum.usage_records \
             WHERE request_id = ANY($1) \
             GROUP BY request_id",
        )
        .bind(request_ids)
        .bind(SettlementKind::ANOMALOUS_STRS)
        .fetch_all(self.pool())
        .await?;
        let mut map = HashMap::with_capacity(rows.len());
        for row in &rows {
            use sqlx::Row;
            map.insert(
                row.try_get::<String, _>("request_id")?,
                (
                    row.try_get::<Option<i64>, _>("upstream_cost_minor")?,
                    row.try_get::<i64, _>("prior")?,
                ),
            );
        }
        Ok(map)
    }
}
