//! On-chain verification, finality tracking, sanctions screening, and
//! single-credit settlement for `crypto-evm`.

use super::types::{
    EvmConfirmOutcome, EvmCredit, EvmRailVerifier, EvmTransferLog, RAIL_CRYPTO_EVM,
    base_units_to_usd_minor,
};
use crate::db::Db;
use crate::error::{WalletError, invalid};
use crate::solana::ScreenVerdict;
use crate::wallet::Wallet;
use crate::webhooks::DEPOSIT_CREDITED;
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

struct PendingEvmRow {
    organization_id: Uuid,
    payment_ref: String,
    amount_minor: i64,
    status: String,
    entry_id: Option<Uuid>,
    tx_hash: Option<String>,
    chain_id: u64,
    chain_key: String,
    token_contract: String,
    token_decimals: u8,
    deposit_address: String,
    expected_base_units: u128,
    min_confirmations: i32,
    current_confirmations: i32,
    expires_at: time::OffsetDateTime,
}

fn normalize_tx_hash(raw: &str) -> Result<String, WalletError> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("txHash must be a 32-byte 0x-prefixed hex hash"));
    }
    Ok(format!("0x{}", hex.to_ascii_lowercase()))
}

impl Db {
    async fn load_evm_row(&self, deposit_id: Uuid) -> Result<Option<PendingEvmRow>, WalletError> {
        let row = sqlx::query(
            "SELECT d.organization_id, d.payment_ref, d.amount_minor, d.status, \
                    d.entry_id, d.facilitator_tx_hash, \
                    a.chain_id, a.chain_key, a.token_contract, a.token_decimals, \
                    a.deposit_address, a.expected_base_units::text AS expected_base_units, \
                    a.min_confirmations, a.current_confirmations, a.expires_at \
             FROM oxsum.deposits d \
             JOIN oxsum.evm_deposit_addresses a USING (deposit_id) \
             WHERE d.deposit_id = $1 AND d.rail = $2",
        )
        .bind(deposit_id)
        .bind(RAIL_CRYPTO_EVM)
        .fetch_optional(self.pool())
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let chain_id_i64: i64 = row.try_get("chain_id")?;
        let dec_i32: i32 = row.try_get("token_decimals")?;
        let expected_str: String = row.try_get("expected_base_units")?;
        let expected_base_units = expected_str
            .parse::<u128>()
            .map_err(|_| invalid("stored expected_base_units malformed"))?;
        Ok(Some(PendingEvmRow {
            organization_id: row.try_get("organization_id")?,
            payment_ref: row.try_get("payment_ref")?,
            amount_minor: row.try_get("amount_minor")?,
            status: row.try_get("status")?,
            entry_id: row.try_get("entry_id")?,
            tx_hash: row.try_get("facilitator_tx_hash")?,
            chain_id: u64::try_from(chain_id_i64).unwrap_or(0),
            chain_key: row.try_get("chain_key")?,
            token_contract: row.try_get("token_contract")?,
            token_decimals: u8::try_from(dec_i32).unwrap_or(6),
            deposit_address: row.try_get("deposit_address")?,
            expected_base_units,
            min_confirmations: row.try_get("min_confirmations")?,
            current_confirmations: row.try_get("current_confirmations")?,
            expires_at: row.try_get("expires_at")?,
        }))
    }

    /// Confirms and settles (or records exceptions on) a `pending` or 24h-grace
    /// `expired` EVM deposit.
    pub async fn confirm_evm_deposit(
        &self,
        wallet: &Wallet,
        expected_org: Option<Uuid>,
        deposit_id: Uuid,
        tx_hash_hint: Option<&str>,
        verifier: &EvmRailVerifier,
        on: time::Date,
    ) -> Result<EvmCredit, WalletError> {
        let Some(row) = self.load_evm_row(deposit_id).await? else {
            return Err(WalletError::NotFound("unknown EVM deposit".into()));
        };
        if let Some(org) = expected_org
            && org != row.organization_id
        {
            return Err(WalletError::NotFound("unknown EVM deposit".into()));
        }
        match row.status.as_str() {
            "credited" | "overpaid" => {
                return Ok(EvmCredit::Credited(EvmConfirmOutcome {
                    deposit_id,
                    status: row.status,
                    current_confirmations: row.current_confirmations,
                    min_confirmations: row.min_confirmations,
                    amount_minor: row.amount_minor,
                    entry_id: row.entry_id,
                    tx_hash: row.tx_hash,
                }));
            }
            "flagged" => return Ok(EvmCredit::Flagged),
            "underpaid" => return Ok(EvmCredit::Underpaid),
            "late" => return Ok(EvmCredit::Late),
            "pending" | "expired" => {}
            _ => return Ok(EvmCredit::Unpaid),
        }

        let latest_block = match verifier.client.latest_block(&row.chain_key).await {
            Ok(b) => b,
            Err(_) => return Ok(EvmCredit::Deferred),
        };

        let matched_log: Option<EvmTransferLog> = if let Some(raw_hash) = tx_hash_hint {
            let norm_hash = normalize_tx_hash(raw_hash)?;
            let receipt = match verifier.client.tx_receipt(&row.chain_key, &norm_hash).await {
                Ok(r) => r,
                Err(_) => return Ok(EvmCredit::Deferred),
            };
            let Some(receipt) = receipt else {
                return Ok(EvmCredit::Unpaid);
            };
            if !receipt.status_ok {
                return Ok(EvmCredit::Unpaid);
            }
            receipt.logs.into_iter().find(|log| {
                log.token_contract.eq_ignore_ascii_case(&row.token_contract)
                    && log.to.eq_ignore_ascii_case(&row.deposit_address)
                    && log.amount_base_units > 0
            })
        } else {
            let from_block = latest_block.saturating_sub(2000);
            let contracts = [row.token_contract.clone()];
            let to_addrs = [row.deposit_address.clone()];
            let logs = match verifier
                .client
                .transfer_logs(
                    &row.chain_key,
                    &contracts,
                    &to_addrs,
                    from_block,
                    latest_block,
                )
                .await
            {
                Ok(l) => l,
                Err(_) => return Ok(EvmCredit::Deferred),
            };
            let mut found = None;
            for candidate in logs {
                if !candidate
                    .token_contract
                    .eq_ignore_ascii_case(&row.token_contract)
                    || !candidate.to.eq_ignore_ascii_case(&row.deposit_address)
                    || candidate.amount_base_units == 0
                {
                    continue;
                }
                match verifier
                    .client
                    .tx_receipt(&row.chain_key, &candidate.tx_hash)
                    .await
                {
                    Ok(Some(receipt)) if receipt.status_ok => {
                        found = Some(candidate);
                        break;
                    }
                    Ok(_) => continue,
                    Err(_) => return Ok(EvmCredit::Deferred),
                }
            }
            found
        };

        let Some(log) = matched_log else {
            return Ok(EvmCredit::Unpaid);
        };

        let norm_hash = normalize_tx_hash(&log.tx_hash)?;
        let confirmations_u64 = latest_block.saturating_sub(log.block_number);
        let confirmations = i32::try_from(confirmations_u64).unwrap_or(i32::MAX);
        sqlx::query(
            "UPDATE oxsum.evm_deposit_addresses SET current_confirmations = $2 \
             WHERE deposit_id = $1",
        )
        .bind(deposit_id)
        .bind(confirmations)
        .execute(self.pool())
        .await?;

        if confirmations < row.min_confirmations {
            return Ok(EvmCredit::PendingConfirmations {
                current_confirmations: confirmations,
                min_confirmations: row.min_confirmations,
            });
        }

        let block_ts = match verifier
            .client
            .block_timestamp(&row.chain_key, log.block_number)
            .await
        {
            Ok(Some(ts)) => ts,
            Ok(None) | Err(_) => return Ok(EvmCredit::Deferred),
        };
        let block_time = time::OffsetDateTime::from_unix_timestamp(block_ts)
            .map_err(|_| invalid("invalid block timestamp"))?;
        if block_time > row.expires_at {
            let received_minor = base_units_to_usd_minor(log.amount_base_units, row.token_decimals);
            self.mark_evm_exception(
                deposit_id,
                "late",
                row.chain_id,
                &norm_hash,
                log.log_index,
                &log.from,
                log.amount_base_units,
                received_minor,
                json!({}),
            )
            .await?;
            return Ok(EvmCredit::Late);
        }

        let received_minor = base_units_to_usd_minor(log.amount_base_units, row.token_decimals);
        if log.amount_base_units < row.expected_base_units {
            self.mark_evm_exception(
                deposit_id,
                "underpaid",
                row.chain_id,
                &norm_hash,
                log.log_index,
                &log.from,
                log.amount_base_units,
                received_minor,
                json!({}),
            )
            .await?;
            return Ok(EvmCredit::Underpaid);
        }

        match verifier.screen_sender(&log.from).await {
            ScreenVerdict::Clear => {}
            ScreenVerdict::Flagged {
                source,
                reason,
                address,
            } => {
                self.mark_evm_exception(
                    deposit_id,
                    "flagged",
                    row.chain_id,
                    &norm_hash,
                    log.log_index,
                    &log.from,
                    log.amount_base_units,
                    received_minor,
                    json!({
                        "screening": {
                            "source": source,
                            "reason": reason,
                            "address": address,
                        }
                    }),
                )
                .await?;
                return Ok(EvmCredit::Flagged);
            }
            ScreenVerdict::TemporarilyUnavailable => return Ok(EvmCredit::Deferred),
        }

        // Atomic credit transaction.
        let mut tx = wallet.begin_financial().await?;
        wallet.lock_append_in(&mut tx).await?;
        let current_status: String = sqlx::query_scalar(
            "SELECT status FROM oxsum.deposits WHERE deposit_id = $1 FOR UPDATE",
        )
        .bind(deposit_id)
        .fetch_one(tx.connection())
        .await?;

        match current_status.as_str() {
            "pending" => {}
            "expired" => {
                sqlx::query(
                    "UPDATE oxsum.deposits SET status = 'pending', updated_at = now() \
                     WHERE deposit_id = $1 AND status = 'expired'",
                )
                .bind(deposit_id)
                .execute(tx.connection())
                .await?;
            }
            "credited" | "overpaid" => {
                tx.commit().await?;
                return self.load_evm_row(deposit_id).await?.map_or(
                    Ok(EvmCredit::Unpaid),
                    |updated| {
                        Ok(EvmCredit::Credited(EvmConfirmOutcome {
                            deposit_id,
                            status: updated.status,
                            current_confirmations: updated.current_confirmations,
                            min_confirmations: updated.min_confirmations,
                            amount_minor: updated.amount_minor,
                            entry_id: updated.entry_id,
                            tx_hash: updated.tx_hash,
                        }))
                    },
                );
            }
            "flagged" => {
                tx.commit().await?;
                return Ok(EvmCredit::Flagged);
            }
            "underpaid" => {
                tx.commit().await?;
                return Ok(EvmCredit::Underpaid);
            }
            "late" => {
                tx.commit().await?;
                return Ok(EvmCredit::Late);
            }
            _ => {
                tx.commit().await?;
                return Ok(EvmCredit::Unpaid);
            }
        }

        let chain_id_str = row.chain_id.to_string();
        let log_index_str = log.log_index.to_string();
        let duplicate_used: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM oxsum.deposits \
             WHERE rail = $1 AND meta->>'chainId' = $2 \
               AND meta->>'txHash' = $3 AND meta->>'logIndex' = $4 \
               AND deposit_id <> $5)",
        )
        .bind(RAIL_CRYPTO_EVM)
        .bind(&chain_id_str)
        .bind(&norm_hash)
        .bind(&log_index_str)
        .bind(deposit_id)
        .fetch_one(tx.connection())
        .await?;
        if duplicate_used {
            return Err(WalletError::Forbidden(
                "the EVM transaction transfer log already credited another deposit".into(),
            ));
        }

        let overage = log
            .amount_base_units
            .saturating_sub(row.expected_base_units);
        let overpaid = overage > 0;
        let final_status = if overpaid { "overpaid" } else { "credited" };

        sqlx::query(
            "UPDATE oxsum.deposits \
             SET facilitator_tx_hash = $1, received_minor = $2, \
                 meta = meta || jsonb_build_object( \
                     'chainId', $3::text, \
                     'txHash', $1::text, \
                     'logIndex', $4::text, \
                     'from', $5::text, \
                     'deliveredBaseUnits', $6::text, \
                     'overageBaseUnits', $7::text, \
                     'confirmations', $8::int), \
                 updated_at = now() \
             WHERE deposit_id = $9 AND status = 'pending'",
        )
        .bind(&norm_hash)
        .bind(received_minor)
        .bind(&chain_id_str)
        .bind(&log_index_str)
        .bind(&log.from)
        .bind(log.amount_base_units.to_string())
        .bind(overage.to_string())
        .bind(confirmations)
        .bind(deposit_id)
        .execute(tx.connection())
        .await
        .map_err(|e| {
            if let sqlx::Error::Database(ref db) = e
                && db.code().as_deref() == Some("23505")
            {
                return WalletError::Forbidden(
                    "the EVM transaction transfer log already credited another deposit".into(),
                );
            }
            WalletError::from(e)
        })?;

        let credit_key = format!("evm:{}:{}:{}", row.chain_id, norm_hash, log.log_index);
        let receipt = wallet
            .top_up_in(&mut tx, &credit_key, row.amount_minor, on)
            .await?;

        let entry_uuid = *receipt.entry_id.as_uuid();
        let flipped = sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = $1, entry_id = $2, updated_at = now() \
             WHERE deposit_id = $3 AND status = 'pending'",
        )
        .bind(final_status)
        .bind(entry_uuid)
        .bind(deposit_id)
        .execute(tx.connection())
        .await?
        .rows_affected();

        if flipped > 0 {
            Self::enqueue_event(
                &mut tx,
                row.organization_id,
                DEPOSIT_CREDITED,
                json!({
                    "rail": RAIL_CRYPTO_EVM,
                    "paymentRef": row.payment_ref,
                    "amountMinor": row.amount_minor,
                    "chain": row.chain_key,
                    "chainId": row.chain_id,
                    "txHash": norm_hash,
                    "logIndex": log.log_index,
                    "entryId": entry_uuid,
                }),
            )
            .await?;
            if let Ok(available) = wallet.available_in(tx.connection()).await {
                Self::clear_balance_low(&mut tx, row.organization_id, available).await?;
            }
        }

        tx.commit().await?;
        Ok(EvmCredit::Credited(EvmConfirmOutcome {
            deposit_id,
            status: final_status.to_owned(),
            current_confirmations: confirmations,
            min_confirmations: row.min_confirmations,
            amount_minor: row.amount_minor,
            entry_id: Some(entry_uuid),
            tx_hash: Some(norm_hash),
        }))
    }

    #[allow(clippy::too_many_arguments)]
    async fn mark_evm_exception(
        &self,
        deposit_id: Uuid,
        marker: &str,
        chain_id: u64,
        tx_hash: &str,
        log_index: u64,
        from_address: &str,
        delivered_base_units: u128,
        received_minor: i64,
        extra_meta: serde_json::Value,
    ) -> Result<(), WalletError> {
        let chain_id_str = chain_id.to_string();
        let log_index_str = log_index.to_string();
        let mut meta_patch = json!({
            "chainId": chain_id_str,
            "txHash": tx_hash,
            "logIndex": log_index_str,
            "from": from_address,
            "deliveredBaseUnits": delivered_base_units.to_string(),
        });
        if let (Some(dst), Some(src)) = (meta_patch.as_object_mut(), extra_meta.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = $1, facilitator_tx_hash = $2, received_minor = $3, \
                 meta = meta || $4, updated_at = now() \
             WHERE deposit_id = $5 AND status IN ('pending', 'expired')",
        )
        .bind(marker)
        .bind(tx_hash)
        .bind(received_minor)
        .bind(meta_patch)
        .bind(deposit_id)
        .execute(self.pool())
        .await
        .map_err(|e| {
            if let sqlx::Error::Database(ref db) = e
                && db.code().as_deref() == Some("23505")
            {
                return WalletError::Forbidden(
                    "the EVM transaction transfer log is already bound to another deposit".into(),
                );
            }
            WalletError::from(e)
        })?;
        Ok(())
    }
}
