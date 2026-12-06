//! Bounded background polling sweep and cursor advancement for `crypto-evm`.

use super::types::{EvmCredit, EvmPollSummary, EvmRailVerifier, RAIL_CRYPTO_EVM};
use crate::Tenants;
use crate::db::Db;
use crate::error::WalletError;
use sqlx::Row;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

const MAX_SCAN_BLOCKS_PER_BATCH: u64 = 2000;

impl Db {
    /// Expires stale pending EVM deposits, scans bounded `eth_getLogs` batches per
    /// active chain using `oxsum.evm_scan_cursors`, and settles matched deposits.
    pub async fn poll_evm_deposits(
        &self,
        verifier: &EvmRailVerifier,
        tenants: &Tenants,
        on: time::Date,
    ) -> Result<EvmPollSummary, WalletError> {
        let mut summary = EvmPollSummary::default();

        // Expire pending rows past expires_at (24h rescue still runs below on expired rows).
        let expired_rows = sqlx::query(
            "UPDATE oxsum.deposits d \
             SET status = 'expired', updated_at = now() \
             FROM oxsum.evm_deposit_addresses a \
             WHERE a.deposit_id = d.deposit_id \
               AND d.rail = $1 AND d.status = 'pending' \
               AND a.expires_at < now() \
             RETURNING d.deposit_id",
        )
        .bind(RAIL_CRYPTO_EVM)
        .fetch_all(self.pool())
        .await?;
        summary.expired = u64::try_from(expired_rows.len()).unwrap_or(0);

        for (chain_key, chain) in &verifier.terms.chains {
            let chain_id_i64 = match i64::try_from(chain.chain_id) {
                Ok(v) => v,
                Err(_) => continue,
            };
            // Load active pending intents + recent 24h expired intents (late-finalization rescue).
            let rows = sqlx::query(
                "SELECT d.deposit_id, d.organization_id, a.deposit_address, a.token_contract \
                 FROM oxsum.deposits d \
                 JOIN oxsum.evm_deposit_addresses a USING (deposit_id) \
                 WHERE d.rail = $1 AND a.chain_id = $2 \
                   AND (d.status = 'pending' \
                        OR (d.status = 'expired' AND a.expires_at >= now() - interval '24 hours')) \
                 ORDER BY d.created_at \
                 LIMIT 256",
            )
            .bind(RAIL_CRYPTO_EVM)
            .bind(chain_id_i64)
            .fetch_all(self.pool())
            .await?;

            if rows.is_empty() {
                continue;
            }

            let Ok(latest_block) = verifier.client.latest_block(chain_key).await else {
                continue;
            };

            let cursor: Option<i64> = sqlx::query_scalar(
                "SELECT last_scanned_block FROM oxsum.evm_scan_cursors WHERE chain_id = $1",
            )
            .bind(chain_id_i64)
            .fetch_optional(self.pool())
            .await?;

            let from_block = match cursor {
                Some(prev) => {
                    let prev_u64 = u64::try_from(prev.max(0)).unwrap_or(0);
                    let window_start = prev_u64.saturating_sub(24);
                    latest_block
                        .saturating_sub(MAX_SCAN_BLOCKS_PER_BATCH)
                        .max(window_start)
                }
                None => latest_block.saturating_sub(MAX_SCAN_BLOCKS_PER_BATCH),
            };
            let to_block = from_block
                .saturating_add(MAX_SCAN_BLOCKS_PER_BATCH)
                .min(latest_block);

            let mut by_address: HashMap<String, (Uuid, Uuid)> = HashMap::new();
            let mut addresses = Vec::with_capacity(rows.len());
            let mut contracts_set: HashSet<String> = HashSet::new();
            for row in &rows {
                let deposit_id: Uuid = row.try_get("deposit_id")?;
                let org_id: Uuid = row.try_get("organization_id")?;
                let addr: String = row.try_get("deposit_address")?;
                let contract: String = row.try_get("token_contract")?;
                by_address.insert(addr.to_ascii_lowercase(), (deposit_id, org_id));
                addresses.push(addr);
                contracts_set.insert(contract);
            }
            let contracts: Vec<String> = contracts_set.into_iter().collect();

            let Ok(logs) = verifier
                .client
                .transfer_logs(chain_key, &contracts, &addresses, from_block, to_block)
                .await
            else {
                continue;
            };

            let mut matched_deposits: HashMap<Uuid, (Uuid, String)> = HashMap::new();
            for log in logs {
                if let Some((deposit_id, org_id)) = by_address.get(&log.to.to_ascii_lowercase()) {
                    matched_deposits
                        .entry(*deposit_id)
                        .or_insert((*org_id, log.tx_hash));
                }
            }

            let mut defer_cursor_advance = false;
            for (deposit_id, (org_id, tx_hash)) in matched_deposits {
                summary.checked += 1;
                let tenant_id: Option<String> = sqlx::query_scalar(
                    "SELECT tenant_id FROM oxsum.organizations WHERE organization_id = $1",
                )
                .bind(org_id)
                .fetch_optional(self.pool())
                .await?;
                let Some(tenant_id) = tenant_id else {
                    continue;
                };
                let wallet = tenants.get(&tenant_id).await?;
                match self
                    .confirm_evm_deposit(
                        &wallet,
                        Some(org_id),
                        deposit_id,
                        Some(&tx_hash),
                        verifier,
                        on,
                    )
                    .await
                {
                    Ok(EvmCredit::Credited(_)) => summary.credited += 1,
                    Ok(EvmCredit::Underpaid | EvmCredit::Late | EvmCredit::Flagged) => {
                        summary.exceptions += 1;
                    }
                    Ok(EvmCredit::PendingConfirmations { .. } | EvmCredit::Deferred) => {
                        defer_cursor_advance = true;
                    }
                    Ok(EvmCredit::Unpaid) => {}
                    Err(e) => {
                        tracing::warn!(%deposit_id, error = %e, "evm deposit settle skipped");
                    }
                }
            }

            // Advance cursor only up to to_block when not pinned by unconfirmed tx.
            let next_cursor = if defer_cursor_advance {
                from_block
            } else {
                to_block
            };
            let next_i64 = i64::try_from(next_cursor).unwrap_or(i64::MAX);
            sqlx::query(
                "INSERT INTO oxsum.evm_scan_cursors (chain_id, last_scanned_block, updated_at) \
                 VALUES ($1, $2, now()) \
                 ON CONFLICT (chain_id) DO UPDATE \
                 SET last_scanned_block = GREATEST(oxsum.evm_scan_cursors.last_scanned_block, EXCLUDED.last_scanned_block), \
                     updated_at = now()",
            )
            .bind(chain_id_i64)
            .bind(next_i64)
            .execute(self.pool())
            .await?;
        }

        Ok(summary)
    }
}
