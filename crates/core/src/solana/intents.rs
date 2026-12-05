//! Intents for solana.

use super::arithmetic;
use super::pricing::{LockedRate, RAIL_SOLANA};
use super::terms::{PendingIntent, SolanaTerms};
use crate::db::Db;
use crate::error::WalletError;
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

impl Db {
    /// Opens a Solana-rail deposit intent: `pending`, keyed by `payment_ref =
    /// <reference>` — the per-intent marker address the paying transaction
    /// must carry, minted here so the UNIQUE anchor is a value only this
    /// intent could name. `asset` is the whitelist key the customer picked at
    /// open (`None` resolves the deployment's `default_asset`); an unknown
    /// key is `InvalidInput`, never silently priced under another asset
    /// (issue #1140). Returns the `(reference, asset_units, expires_at)` the
    /// caller needs to pay, or `None` on a `payment_ref` collision — the same
    /// replay-safe insert every `open_*` rail makes.
    ///
    /// `meta` records what the intent declares: the `reference`, the `asset`
    /// key, the `payTo` address and `splToken` (null for SOL), the
    /// `solLamports` the payment must deliver at the locked rate, the
    /// `rateSource`/`rateLockedAt` of the lock — plus, for an oracle-priced
    /// intent, the quote's `pythPrice`/`pythConf`/`pythExpo`/`pythPublishTime`
    /// so the locked `rateMicro` can be re-derived and audited — and the
    /// `expiresAt` the poll honors.
    ///
    /// `rate` is the [`LockedRate`] the verifier's `resolve_rate` just priced
    /// for the resolved asset — the caller resolves it first because an
    /// oracle sample must not ride inside the open's insert path (issue
    /// #1139).
    ///
    /// `opens_per_minute` is enforced inside the insert's own transaction
    /// under a per-(rail, organization) `pg_advisory_xact_lock` (issue
    /// #1169): count and insert serialize against every other open on the
    /// organization, so a concurrent burst cannot read one stale count and
    /// all land past the cap. `0` stays unlimited — that path takes no lock.
    pub async fn open_solana_deposit(
        &self,
        organization_id: Uuid,
        deposit_id: Uuid,
        amount_minor: i64,
        terms: &SolanaTerms,
        asset: Option<&str>,
        rate: &LockedRate,
    ) -> Result<Option<(String, i64, String)>, WalletError> {
        if amount_minor <= 0 {
            return Err(WalletError::InvalidInput(
                "a deposit's amount must be positive".into(),
            ));
        }
        // Per-intent amount bounds (issue #1130): a deployment caps the
        // credit a single intent may open, so a fat-fingered or abusive open
        // cannot demand an unbounded on-chain transfer.
        if amount_minor < terms.min_amount_minor || amount_minor > terms.max_amount_minor {
            return Err(WalletError::InvalidInput(format!(
                "a deposit's amount must be between {} and {} minor-credits",
                terms.min_amount_minor, terms.max_amount_minor
            )));
        }
        // The asset the customer picked — `None` resolves the deployment's
        // default; a key off the whitelist is a 400, never a silent re-price
        // under another asset (issue #1140).
        let asset = terms.terms_for_asset(asset).ok_or_else(|| {
            WalletError::InvalidInput("the asset is not one the solana rail accepts".into())
        })?;
        let reference = arithmetic::new_reference();
        let lamports = arithmetic::credits_to_asset_units(
            amount_minor,
            rate.rate_micro(),
            asset.asset_decimals,
        );
        let expires_at = time::OffsetDateTime::now_utc() + time::Duration::seconds(terms.ttl());
        // The quote's own figures ride in meta for an oracle-priced intent so
        // the locked `rateMicro` is auditable against what the oracle answered;
        // a static rate records only its `"config"` source (issue #1139).
        let oracle_fields = match rate {
            LockedRate::Oracle { quote, .. } => json!({
                "pythPrice": quote.price.to_string(),
                "pythConf": quote.conf.to_string(),
                "pythExpo": quote.expo,
                "pythPublishTime": quote.publish_time,
            }),
            LockedRate::Static { .. } => json!({}),
        };
        let mut meta = json!({
            "reference": reference,
            "asset": asset.key,
            "payTo": terms.pay_to,
            "splToken": asset.spl_token_mint,
            "solLamports": lamports,
            "rateMicro": rate.rate_micro(),
            "assetDecimals": asset.asset_decimals,
            "rateSource": rate.source(),
            "rateLockedAt": time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap_or_default(),
            "expiresAt": expires_at
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap_or_default(),
        });
        if let (Some(dst), Some(src)) = (meta.as_object_mut(), oracle_fields.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        let insert = sqlx::query(
            "INSERT INTO oxsum.deposits \
                 (deposit_id, organization_id, rail, payment_ref, amount_minor, status, meta) \
             VALUES ($1, $2, $3, $4, $5, 'pending', $6) \
             ON CONFLICT (rail, organization_id, payment_ref) DO NOTHING",
        )
        .bind(deposit_id)
        .bind(organization_id)
        .bind(RAIL_SOLANA)
        .bind(&reference)
        .bind(amount_minor)
        .bind(meta);
        // Per-organization open rate (issue #1130): bound how many pending
        // intents one organization may mint inside a minute — intent spam is
        // a marker-address and poll-work exhaustion vector, not free. The
        // count and the insert run inside ONE transaction under a per-
        // (rail, organization) advisory lock (issue #1169): an unserialized
        // `SELECT count(*)` then `INSERT` on separate pool checkouts is a
        // TOCTOU — a concurrent burst all reads the same pre-burst count and
        // lands past the cap. `pg_advisory_xact_lock` serializes the pair so
        // every open judges the minute against what already committed, and
        // the lock releases with the transaction. The uncapped path keeps
        // the bare insert — no lock, no transaction, no extra round-trip.
        let inserted = if terms.opens_per_minute > 0 {
            let mut tx = crate::FinancialOp::begin(self.pool()).await?;
            sqlx::query(
                "SELECT pg_advisory_xact_lock(\
                     hashtextextended('oxsum/solana-open/v1:' || $1::text, 0))",
            )
            .bind(organization_id.to_string())
            .execute(tx.connection())
            .await?;
            let recent: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM oxsum.deposits \
                 WHERE rail = $1 AND organization_id = $2 \
                   AND created_at > now() - interval '60 seconds'",
            )
            .bind(RAIL_SOLANA)
            .bind(organization_id)
            .fetch_one(tx.connection())
            .await?;
            if recent >= terms.opens_per_minute {
                tx.rollback().await?;
                return Err(WalletError::Forbidden(format!(
                    "the organization opened too many solana intents; try again shortly \
                     (limit {}/min)",
                    terms.opens_per_minute
                )));
            }
            let inserted = insert.execute(tx.connection()).await?.rows_affected();
            tx.commit().await?;
            inserted
        } else {
            insert.execute(self.pool()).await?.rows_affected()
        };
        if inserted == 0 {
            return Ok(None);
        }
        // Answer the stored expiresAt, not a recomputed now+ttl — the figure
        // the poll honors is the one written into meta, so the caller sees
        // the same deadline the rail enforces (issue #1131).
        let stored_expiry = expires_at
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default();
        Ok(Some((reference, lamports, stored_expiry)))
    }

    /// Finds the open intent a `reference` names — the lookup the confirm
    /// route runs on a replayed submission, answering the same `(deposit_id,
    /// organization_id, amount_minor)` rather than opening a second intent.
    /// `flagged` rows answer too: a screening-parked deposit is still the
    /// intent the reference names, so the confirm can say *flagged* rather
    /// than the 404 "unknown intent" that would misread as still-settling
    /// (issue #1184). The terminal queue statuses stay unfound — their
    /// answers live on the deposits list.
    ///
    /// The expiry is deliberately *not* filtered here: it is judged on the
    /// paying transaction's `blockTime` inside `credit_solana_deposit`, so a
    /// payment that landed before `expiresAt` still finds its intent and
    /// credits even when confirmed after the TTL (issue #1128).
    pub async fn find_solana_deposit(
        &self,
        organization_id: Uuid,
        reference: &str,
    ) -> Result<Option<PendingIntent>, WalletError> {
        let row = sqlx::query(
            "SELECT deposit_id, organization_id, amount_minor \
             FROM oxsum.deposits \
             WHERE rail = $1 AND organization_id = $2 AND payment_ref = $3 \
               AND status IN ('pending', 'flagged', 'expired')",
        )
        .bind(RAIL_SOLANA)
        .bind(organization_id)
        .bind(reference)
        .fetch_optional(self.pool())
        .await?;
        match row {
            Some(row) => Ok(Some((
                row.try_get("deposit_id")?,
                row.try_get("organization_id")?,
                row.try_get("amount_minor")?,
            ))),
            None => Ok(None),
        }
    }

    /// Finds every `pending` solana intent whose `payment_ref` — the
    /// `reference` marker account — is one of the keys a webhook push named
    /// (issue #1150). The inbound Helius receiver hands over the account keys
    /// a pushed transaction carried; the intents that intersect are the ones
    /// that transaction might settle, and the receiver runs the ordinary
    /// `credit_solana_deposit` walk for each — the push never names a
    /// signature to trust, only narrows which intents are worth re-verifying.
    /// Organization-agnostic on purpose: the webhook is unauthenticated and
    /// carries no org credential, so the match is on the marker alone — which
    /// is safe because a marker is a throwaway address only its intent could
    /// name. `(deposit_id, organization_id)` is all the resume needs.
    ///
    /// The expiry is deliberately *not* filtered: the lapse verdict belongs to
    /// the paying transaction's `blockTime` inside `credit_solana_deposit`, so
    /// a payment that landed before `expiresAt` still credits even when the
    /// push arrives after the TTL. `(deposit_id, tenant_id)` is what the
    /// receiver needs to resolve each intent's wallet — the organization's
    /// `tenant_id` rides the join so the handler does not ask a second time.
    pub async fn find_solana_intents_by_refs(
        &self,
        references: &[String],
    ) -> Result<Vec<(Uuid, String)>, WalletError> {
        if references.is_empty() {
            return Ok(Vec::new());
        }
        let rows: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT d.deposit_id, o.tenant_id \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.rail = $1 AND d.status IN ('pending', 'expired') AND d.payment_ref = ANY($2)",
        )
        .bind(RAIL_SOLANA)
        .bind(references)
        .fetch_all(self.pool())
        .await?;
        Ok(rows)
    }

    /// Claims one inbound webhook delivery by the transaction signature it
    /// names (issue #1150): the dedup anchor the `POST /api/v1/webhooks/solana`
    /// receiver inserts before it walks any intent. Returns `true` when the
    /// signature was new — the receiver proceeds to match and re-verify —
    /// and `false` when a delivery naming the same signature was already
    /// claimed, so a retried or replayed push acknowledges without a second
    /// chain round-trip. `matched` records how many pending intents the push's
    /// keys resolved to, so the row reads whether the push named a live intent
    /// or a transaction the rail had no stake in. The signature is the same
    /// idempotency anchor `facilitator_tx_hash` records on the credit — a
    /// signature already spent still dedups here, because its re-verify is the
    /// work the replay is spared.
    pub async fn record_solana_webhook_delivery(
        &self,
        signature: &str,
        matched: i32,
    ) -> Result<bool, WalletError> {
        let inserted = sqlx::query(
            "INSERT INTO oxsum.solana_webhook_deliveries (signature, matched) \
             VALUES ($1, $2) \
             ON CONFLICT (signature) DO NOTHING",
        )
        .bind(signature)
        .bind(matched)
        .execute(self.pool())
        .await?
        .rows_affected();
        Ok(inserted > 0)
    }
}
