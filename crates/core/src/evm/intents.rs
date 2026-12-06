//! Atomic intent creation, BIP-32 cursor allocation, and customer reads for `crypto-evm`.

use super::types::{
    EvmDepositSummary, EvmIntent, EvmRailVerifier, RAIL_CRYPTO_EVM, format_base_units_display,
    usd_minor_to_base_units,
};
use crate::db::Db;
use crate::error::{WalletError, invalid};
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

fn rfc3339(ts: time::OffsetDateTime) -> String {
    ts.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

impl Db {
    /// Opens (or replays idempotently) a pending direct non-custodial EVM stablecoin deposit.
    pub async fn open_evm_deposit(
        &self,
        organization_id: Uuid,
        idempotency_key: &str,
        chain_key: &str,
        asset_key: &str,
        amount_minor: i64,
        verifier: &EvmRailVerifier,
    ) -> Result<EvmIntent, WalletError> {
        let key = idempotency_key.trim();
        if key.is_empty() || key.len() > 200 {
            return Err(invalid("idempotencyKey must be 1..=200 chars"));
        }
        let chain_slug = chain_key.trim().to_ascii_lowercase();
        let asset_slug = asset_key.trim().to_ascii_lowercase();
        let chain = verifier
            .terms
            .chains
            .get(&chain_slug)
            .ok_or_else(|| invalid(format!("unsupported EVM chain {chain_key:?}")))?;
        let asset = chain.assets.get(&asset_slug).ok_or_else(|| {
            invalid(format!(
                "asset {asset_key:?} is not configured on EVM chain {chain_slug:?}"
            ))
        })?;
        if amount_minor < verifier.terms.min_amount_minor
            || amount_minor > verifier.terms.max_amount_minor
        {
            return Err(invalid(format!(
                "deposit amount must be between {} and {} minor units",
                verifier.terms.min_amount_minor, verifier.terms.max_amount_minor
            )));
        }
        let expected_base_units = usd_minor_to_base_units(amount_minor, asset.token_decimals)?;
        let expected_base_units_str = expected_base_units.to_string();
        let amount_display = format_base_units_display(expected_base_units, asset.token_decimals);
        let chain_id_i64 = i64::try_from(chain.chain_id)
            .map_err(|_| invalid("EVM chain id exceeds signed 64-bit limit"))?;

        let mut tx = crate::FinancialOp::begin(self.pool()).await?;

        // Check existing idempotency replay before bumping HD cursors.
        if let Some(row) = sqlx::query(
            "SELECT d.deposit_id, d.amount_minor, a.chain_key, a.chain_id, a.asset_key, \
                    a.token_contract, a.token_decimals, a.deposit_address, \
                    a.expected_base_units::text AS expected_base_units, \
                    a.min_confirmations, a.current_confirmations, a.expires_at \
             FROM oxsum.deposits d \
             JOIN oxsum.evm_deposit_addresses a USING (deposit_id) \
             WHERE d.rail = $1 AND d.organization_id = $2 AND d.payment_ref = $3",
        )
        .bind(RAIL_CRYPTO_EVM)
        .bind(organization_id)
        .bind(key)
        .fetch_optional(tx.connection())
        .await?
        {
            let existing_amount: i64 = row.try_get("amount_minor")?;
            let existing_chain: String = row.try_get("chain_key")?;
            let existing_asset: String = row.try_get("asset_key")?;
            if existing_amount != amount_minor
                || existing_chain != chain_slug
                || existing_asset != asset_slug
            {
                return Err(WalletError::Conflict(
                    "idempotencyKey already used with different EVM deposit terms".into(),
                ));
            }
            let base_str: String = row.try_get("expected_base_units")?;
            let base_units = base_str
                .parse::<u128>()
                .map_err(|_| invalid("stored expected_base_units malformed"))?;
            let dec_i32: i32 = row.try_get("token_decimals")?;
            let decimals = u8::try_from(dec_i32).unwrap_or(asset.token_decimals);
            let expires_at: time::OffsetDateTime = row.try_get("expires_at")?;
            let stored_chain_id: i64 = row.try_get("chain_id")?;
            tx.commit().await?;
            return Ok(EvmIntent {
                deposit_id: row.try_get("deposit_id")?,
                chain: existing_chain,
                chain_id: u64::try_from(stored_chain_id).unwrap_or(chain.chain_id),
                asset: existing_asset,
                token_contract: row.try_get("token_contract")?,
                token_decimals: decimals,
                pay_to: row.try_get("deposit_address")?,
                amount_display: format_base_units_display(base_units, decimals),
                amount_base_units: base_str,
                min_confirmations: row.try_get("min_confirmations")?,
                current_confirmations: row.try_get("current_confirmations")?,
                expires_at: rfc3339(expires_at),
            });
        }

        if verifier.terms.opens_per_minute > 0 {
            sqlx::query(
                "SELECT pg_advisory_xact_lock(\
                     hashtextextended('oxsum/evm-open/v1:' || $1::text, 0))",
            )
            .bind(organization_id.to_string())
            .execute(tx.connection())
            .await?;
            let recent: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM oxsum.deposits \
                 WHERE rail = $1 AND organization_id = $2 \
                   AND created_at > now() - interval '60 seconds'",
            )
            .bind(RAIL_CRYPTO_EVM)
            .bind(organization_id)
            .fetch_one(tx.connection())
            .await?;
            if recent >= verifier.terms.opens_per_minute {
                tx.rollback().await?;
                return Err(WalletError::Forbidden(format!(
                    "organization opened too many EVM deposit intents; limit {}/min",
                    verifier.terms.opens_per_minute
                )));
            }
        }

        // Atomically allocate next derivation index for this chain.
        sqlx::query(
            "INSERT INTO oxsum.evm_hd_cursors (chain_id, next_index) VALUES ($1, 0) \
             ON CONFLICT (chain_id) DO NOTHING",
        )
        .bind(chain_id_i64)
        .execute(tx.connection())
        .await?;
        let index_i64: i64 = sqlx::query_scalar(
            "SELECT next_index FROM oxsum.evm_hd_cursors WHERE chain_id = $1 FOR UPDATE",
        )
        .bind(chain_id_i64)
        .fetch_one(tx.connection())
        .await?;
        let index_u32 = u32::try_from(index_i64)
            .map_err(|_| WalletError::Misconfigured("EVM HD derivation index exhausted".into()))?;
        let pay_to = verifier
            .deriver
            .derive_address(index_u32)
            .map_err(|e| WalletError::Misconfigured(format!("EVM address derivation: {e}")))?;
        sqlx::query(
            "UPDATE oxsum.evm_hd_cursors SET next_index = $2, updated_at = now() \
             WHERE chain_id = $1",
        )
        .bind(chain_id_i64)
        .bind(index_i64 + 1)
        .execute(tx.connection())
        .await?;

        let deposit_id = Uuid::new_v4();
        let expires_at = time::OffsetDateTime::now_utc()
            + time::Duration::seconds(verifier.terms.intent_ttl_secs);
        let expires_str = rfc3339(expires_at);
        let meta = json!({
            "chain": chain_slug,
            "chainId": chain.chain_id,
            "asset": asset_slug,
            "tokenContract": asset.token_contract,
            "tokenDecimals": asset.token_decimals,
            "payTo": pay_to,
            "derivationIndex": index_i64,
            "expectedBaseUnits": expected_base_units_str,
            "expiresAt": expires_str,
        });

        sqlx::query(
            "INSERT INTO oxsum.deposits \
                 (deposit_id, organization_id, rail, payment_ref, amount_minor, status, meta) \
             VALUES ($1, $2, $3, $4, $5, 'pending', $6)",
        )
        .bind(deposit_id)
        .bind(organization_id)
        .bind(RAIL_CRYPTO_EVM)
        .bind(key)
        .bind(amount_minor)
        .bind(meta)
        .execute(tx.connection())
        .await?;

        sqlx::query(
            "INSERT INTO oxsum.evm_deposit_addresses \
                 (deposit_id, chain_id, chain_key, asset_key, derivation_index, deposit_address, \
                  token_contract, token_decimals, expected_base_units, min_confirmations, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9::text::numeric(78,0), $10, $11)",
        )
        .bind(deposit_id)
        .bind(chain_id_i64)
        .bind(&chain_slug)
        .bind(&asset_slug)
        .bind(index_i64)
        .bind(&pay_to)
        .bind(&asset.token_contract)
        .bind(i32::from(asset.token_decimals))
        .bind(&expected_base_units_str)
        .bind(chain.min_confirmations)
        .bind(expires_at)
        .execute(tx.connection())
        .await?;

        tx.commit().await?;
        Ok(EvmIntent {
            deposit_id,
            chain: chain_slug,
            chain_id: chain.chain_id,
            asset: asset_slug,
            token_contract: asset.token_contract.clone(),
            token_decimals: asset.token_decimals,
            pay_to,
            amount_base_units: expected_base_units_str,
            amount_display,
            min_confirmations: chain.min_confirmations,
            current_confirmations: 0,
            expires_at: expires_str,
        })
    }

    /// Lists the caller organization's direct EVM deposits, newest first.
    pub async fn list_evm_deposits(
        &self,
        organization_id: Uuid,
        limit: i64,
    ) -> Result<Vec<EvmDepositSummary>, WalletError> {
        let bounded = limit.clamp(1, 200);
        let rows = sqlx::query(
            "SELECT d.deposit_id, d.amount_minor, d.received_minor, d.status, \
                    d.facilitator_tx_hash, d.created_at, \
                    a.chain_key, a.chain_id, a.asset_key, a.token_contract, a.token_decimals, \
                    a.deposit_address, a.expected_base_units::text AS expected_base_units, \
                    a.min_confirmations, a.current_confirmations, a.expires_at \
             FROM oxsum.deposits d \
             JOIN oxsum.evm_deposit_addresses a USING (deposit_id) \
             WHERE d.rail = $1 AND d.organization_id = $2 \
             ORDER BY d.created_at DESC, d.deposit_id DESC \
             LIMIT $3",
        )
        .bind(RAIL_CRYPTO_EVM)
        .bind(organization_id)
        .bind(bounded)
        .fetch_all(self.pool())
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let base_str: String = row.try_get("expected_base_units")?;
            let base_units = base_str.parse::<u128>().unwrap_or(0);
            let dec_i32: i32 = row.try_get("token_decimals")?;
            let decimals = u8::try_from(dec_i32).unwrap_or(6);
            let chain_id_i64: i64 = row.try_get("chain_id")?;
            let expires_at: time::OffsetDateTime = row.try_get("expires_at")?;
            let created_at: time::OffsetDateTime = row.try_get("created_at")?;
            out.push(EvmDepositSummary {
                deposit_id: row.try_get("deposit_id")?,
                chain: row.try_get("chain_key")?,
                chain_id: u64::try_from(chain_id_i64).unwrap_or(0),
                asset: row.try_get("asset_key")?,
                token_contract: row.try_get("token_contract")?,
                pay_to: row.try_get("deposit_address")?,
                amount_display: format_base_units_display(base_units, decimals),
                amount_base_units: base_str,
                amount_minor: row.try_get("amount_minor")?,
                received_minor: row.try_get("received_minor")?,
                status: row.try_get("status")?,
                min_confirmations: row.try_get("min_confirmations")?,
                current_confirmations: row.try_get("current_confirmations")?,
                tx_hash: row.try_get("facilitator_tx_hash")?,
                expires_at: rfc3339(expires_at),
                created_at: rfc3339(created_at),
            });
        }
        Ok(out)
    }
}
