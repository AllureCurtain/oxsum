//! Aliases for channels.

use super::types::ModelAlias;
use super::{secrets, validation};

use crate::db::Db;
use crate::error::WalletError;
use sqlx::Row;
use std::collections::HashSet;
use uuid::Uuid;

// SECTION aliases
impl Db {
    // ── model fallbacks (issue #500) ──────────────────────────────────────────

    /// The chain of models a request for `model` may serve under when its own
    /// channels all fail, in try order — `fallback_model` at each `position`.
    /// Empty for a model with no chain.
    pub async fn fallbacks_for(&self, model: &str) -> Result<Vec<String>, WalletError> {
        let rows = sqlx::query_scalar(
            "SELECT fallback_model FROM oxsum.model_fallbacks \
             WHERE model = $1 ORDER BY position",
        )
        .bind(model)
        .fetch_all(self.pool())
        .await?;
        Ok(rows)
    }

    /// Replaces one model's whole fallback chain atomically — config, not
    /// ledger, so `DELETE` + re-insert is the write, never an append. Every
    /// name must resolve to a model with a current price: a chain naming an
    /// unserved model would dead-end a request that already failed once, so
    /// the write refuses before it lands (the same name-must-resolve rule the
    /// guardrail bindings keep). A cycle — the requested model appearing inside
    /// its own chain — is refused the same way: the loop it would build serves
    /// nobody. Position is assigned by order, so an empty list clears.
    ///
    /// # Errors
    ///
    /// `WalletError::InvalidInput` when a name is unserved or the chain names
    /// the model itself; storage failures surface as `WalletError`.
    pub async fn set_fallbacks(
        &self,
        model: &str,
        fallbacks: &[String],
    ) -> Result<(), WalletError> {
        let served: HashSet<String> = self.served_models().await?.into_iter().collect();
        let aliased: HashSet<String> = sqlx::query_scalar("SELECT alias FROM oxsum.model_aliases")
            .fetch_all(self.pool())
            .await?
            .into_iter()
            .collect();
        // A name resolves if it is a priced model or a registered alias — an
        // alias resolves to a channel's upstream model, so it is servable by
        // definition even without a price row of its own.
        let resolves = |name: &str| served.contains(name) || aliased.contains(name);
        if !resolves(model) {
            return Err(WalletError::InvalidInput(format!(
                "model {model:?} is not served"
            )));
        }
        for name in fallbacks {
            if name == model {
                return Err(WalletError::InvalidInput(format!(
                    "model {model:?} cannot fall back to itself"
                )));
            }
            if !resolves(name) {
                return Err(WalletError::InvalidInput(format!(
                    "fallback model {name:?} is not served"
                )));
            }
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        secrets::lock_configuration(tx.connection()).await?;
        sqlx::query("DELETE FROM oxsum.model_fallbacks WHERE model = $1")
            .bind(model)
            .execute(tx.connection())
            .await?;
        for (position, fallback) in fallbacks.iter().enumerate() {
            sqlx::query(
                "INSERT INTO oxsum.model_fallbacks (model, position, fallback_model) \
                 VALUES ($1, $2, $3)",
            )
            .bind(model)
            .bind(position as i32)
            .bind(fallback)
            .execute(tx.connection())
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Removes a model's fallback chain, answering whether it had one.
    pub async fn clear_fallbacks(&self, model: &str) -> Result<bool, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        secrets::lock_configuration(tx.connection()).await?;
        let result = sqlx::query("DELETE FROM oxsum.model_fallbacks WHERE model = $1")
            .bind(model)
            .execute(tx.connection())
            .await?;
        tx.commit().await?;
        Ok(result.rows_affected() > 0)
    }

    // ── model aliases (issue #286) ────────────────────────────────────────────

    /// Claims a public alias for one of a channel's upstream models.
    ///
    /// A Business may map one public name to different targets on its channels.
    /// Duplicate mappings, cross-Business claims and direct-name collisions fail.
    ///
    /// # Errors
    ///
    /// [`WalletError::InvalidInput`] for an unknown channel or a name the model
    /// rules refuse; [`WalletError::Conflict`] when the name is already taken.
    pub async fn create_alias(
        &self,
        channel: &str,
        alias: &str,
        upstream_model: &str,
    ) -> Result<ModelAlias, WalletError> {
        let channel = validation::channel_name(channel)?;
        let alias = validation::model_name(alias)?;
        let upstream_model = validation::model_name(upstream_model)?;
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        secrets::lock_configuration(tx.connection()).await?;
        let channel_id: Uuid =
            sqlx::query_scalar("SELECT channel_id FROM oxsum.channels WHERE name = $1")
                .bind(channel)
                .fetch_optional(tx.connection())
                .await?
                .ok_or_else(|| {
                    WalletError::InvalidInput(format!("no channel named {channel:?}"))
                })?;
        Self::check_alias_available(tx.connection(), channel_id, alias).await?;
        let row = sqlx::query(
            "INSERT INTO oxsum.model_aliases (alias, channel_id, upstream_model) \
             VALUES ($1, $2, $3) \
             RETURNING alias, upstream_model, created_at",
        )
        .bind(alias)
        .bind(channel_id)
        .bind(upstream_model)
        .fetch_one(tx.connection())
        .await?;
        tx.commit().await?;
        Ok(ModelAlias {
            alias: row.try_get("alias")?,
            channel: channel.to_owned(),
            upstream_model: row.try_get("upstream_model")?,
            created_at: row.try_get("created_at")?,
        })
    }

    /// One channel's aliases, oldest first. `None`: no such channel.
    pub async fn list_aliases(
        &self,
        channel: &str,
    ) -> Result<Option<Vec<ModelAlias>>, WalletError> {
        let Some(channel_id): Option<Uuid> =
            sqlx::query_scalar("SELECT channel_id FROM oxsum.channels WHERE name = $1")
                .bind(channel)
                .fetch_optional(self.pool())
                .await?
        else {
            return Ok(None);
        };
        let rows = sqlx::query(
            "SELECT alias, upstream_model, created_at FROM oxsum.model_aliases \
             WHERE channel_id = $1 ORDER BY created_at, alias",
        )
        .bind(channel_id)
        .fetch_all(self.pool())
        .await?;
        Ok(Some(
            rows.iter()
                .map(|row| {
                    Ok(ModelAlias {
                        alias: row.try_get("alias")?,
                        channel: channel.to_owned(),
                        upstream_model: row.try_get("upstream_model")?,
                        created_at: row.try_get("created_at")?,
                    })
                })
                .collect::<Result<Vec<_>, WalletError>>()?,
        ))
    }

    /// Drops one of a channel's aliases; `false` when the name is not this
    /// channel's to drop — unknown to it, or claimed by another channel.
    ///
    /// Aliases are mutable routing configuration, not ledger data: a delete is
    /// a hard delete, and bills already written still name the alias the caller
    /// used.
    pub async fn delete_alias(&self, channel: &str, alias: &str) -> Result<bool, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        secrets::lock_configuration(tx.connection()).await?;
        let dropped = sqlx::query(
            "DELETE FROM oxsum.model_aliases a USING oxsum.channels c \
             WHERE a.alias = $1 AND a.channel_id = c.channel_id AND c.name = $2",
        )
        .bind(alias)
        .bind(channel)
        .execute(tx.connection())
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(dropped > 0)
    }

    /// Returns the alphabetically first channel mapping for legacy inspection.
    /// Use [`servings_named`](Self::servings_named) for routing and permissions.
    pub async fn resolve_alias(
        &self,
        model: &str,
    ) -> Result<Option<(String, String)>, WalletError> {
        let row = sqlx::query(
            "SELECT c.name, a.upstream_model FROM oxsum.model_aliases a \
             JOIN oxsum.channels c USING (channel_id) WHERE a.alias = $1 ORDER BY c.name LIMIT 1",
        )
        .bind(model)
        .fetch_optional(self.pool())
        .await?;
        row.map(|row| {
            Ok((
                row.try_get::<String, _>("name")?,
                row.try_get::<String, _>("upstream_model")?,
            ))
        })
        .transpose()
    }

    /// Every alias with its channel, for `GET /v1/models` — aliases are served
    /// names, listed beside the direct models even when nothing prices them yet.
    pub async fn all_aliases(&self) -> Result<Vec<ModelAlias>, WalletError> {
        let rows = sqlx::query(
            "SELECT a.alias, c.name AS channel, a.upstream_model, a.created_at \
             FROM oxsum.model_aliases a JOIN oxsum.channels c USING (channel_id) \
             ORDER BY a.alias",
        )
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|row| {
                Ok(ModelAlias {
                    alias: row.try_get("alias")?,
                    channel: row.try_get("channel")?,
                    upstream_model: row.try_get("upstream_model")?,
                    created_at: row.try_get("created_at")?,
                })
            })
            .collect()
    }
}
