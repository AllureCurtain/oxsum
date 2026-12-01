//! The x402-shaped deposit rail: a mandate-verified crypto payment interface
//! (issue #264).
//!
//! x402-style payment rails and signed spend mandates are the "payment/agent
//! surface" the roadmap deferred — a payer authorizes a charge out of band and
//! the resource server settles it on a payment rail. A real chain integration
//! is out of scope for this wallet; the *interface* is built honestly instead.
//! A caller `POST`s a signed payment authorization — `{scheme, network, asset,
//! amountMinor, payTo, nonce, signature}` — and the rail verifies the
//! signature shape and credits the deposit through the same pending → credited
//! walk every rail shares.
//!
//! The seam is the point: [`RailVerifier`] is the trait a real EIP-712/x402
//! verifier (typed-data hashing, a chain-RPC payer lookup, settlement-finality
//! checking) drops into later. Today's implementation is
//! [`Ed25519RailVerifier`], a stand-in "test scheme" — the same canonical-body
//! Ed25519 `verify_strict` idiom `mandates` uses — that verifies the
//! authorization's signature against a key the operator pins. What is *not*
//! built, deliberately: no chain RPC, no settlement finality check, no real
//! wallet signatures — the verification boundary is stubbed, and the
//! bookkeeping path behind it is real.
//!
//! One deposit per signed `nonce`: `payment_ref` carries it, and the
//! `(rail, organization, payment_ref)` UNIQUE makes a replayed authorization
//! credit once — the same idempotency anchor every rail writes under.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64URL;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use uuid::Uuid;

use crate::error::WalletError;
use crate::wallet::{Receipt, Wallet};
use crate::webhooks::DEPOSIT_CREDITED;

/// The rail `POST /api/v1/topups/x402` writes under.
pub const RAIL_X402: &str = "x402";

/// The scheme today's stand-in verifier accepts — x402's `exact` authorization
/// scheme name kept for shape; a real rail names its own.
pub const SCHEME_EXACT: &str = "exact";
/// The network today's stand-in signs on — deliberately *not* a chain name, so
/// a real verifier's network (`eip155:*`, `solana:*`) cannot collide.
pub const NETWORK_ED25519: &str = "oxsum-ed25519";
/// The only asset the wallet credits.
pub const ASSET_CREDIT: &str = "OXSUM-CREDIT";

/// Credit-recovery attempts before a stuck x402 deposit is fenced off
/// (`meta.creditExhausted`) for an operator (issue #1089).
pub const X402_CREDIT_MAX_ATTEMPTS: i32 = 5;
/// Rows each recovery pass takes — a backlog drains over passes.
const RECOVERY_BATCH: i64 = 64;

/// What one `recover-deposit-credits` pass did (issue #1089).
#[derive(Debug, Default)]
pub struct X402RecoveryReport {
    /// Stuck deposits the pass selected.
    pub found: usize,
    /// Deposits whose retry credited the wallet and flipped `credited`.
    pub recovered: usize,
    /// Deposits whose retry failed again below the attempt budget.
    pub still_failing: usize,
    /// Deposits that hit [`X402_CREDIT_MAX_ATTEMPTS`] and stopped retrying.
    pub exhausted: usize,
}

/// A verified payment authorization: what the rail credits, and the reference
/// the deposit anchors on.
#[derive(Debug, Clone)]
pub struct VerifiedPayment {
    /// The amount the authorization commits, minor units.
    pub amount_minor: i64,
    /// The payment reference — the signed `nonce`. One authorization credits
    /// once: `(rail, organization, payment_ref)` is the deposit's UNIQUE.
    pub payment_ref: String,
    /// The payer identity the authorization names — an address-shaped string
    /// today, recorded in the deposit's `meta` for reconciliation.
    pub payer: String,
    /// Verifier-private context the `settle` leg needs: the facilitator
    /// verifier stores the `paymentPayload`/`paymentRequirements` pair it
    /// answered `/verify` on, so `settle` re-sends them verbatim (the pinned-
    /// wire rule again — the facilitator settles exactly what it verified).
    /// The stand-in leaves it `Null`; it settles nothing.
    #[doc(hidden)]
    pub context: serde_json::Value,
}

/// What `settle` returns when the rail lands the payment: the on-chain
/// transaction hash the deposit records for traceability. The stand-in never
/// produces one — a test scheme settles nothing on any chain.
#[derive(Debug, Clone)]
pub struct RailSettlement {
    /// The facilitator's `transaction` field — `0x…` on EVM networks.
    pub tx_hash: String,
}

/// Why a verified payment could not land — what the rail knows about a refused
/// or unreachable settlement, for the deposit's own record. The caller still
/// sees the refusal indistinguishably; the reason is reconciliation
/// provenance, written into `deposits.meta` so an operator can read a refused
/// settle without the sidecar's logs (issue #439).
#[derive(Debug, Clone)]
pub struct SettleRefusal {
    /// True when transport or response uncertainty cannot exclude a completed transfer.
    /// Such attempts are fenced for reconciliation and must never be sent again.
    pub may_have_settled: bool,
    /// The facilitator's `error_reason`, or a local description when the rail
    /// could not reach settlement at all (sidecar down, unreadable answer).
    pub reason: String,
}

/// The seam a real crypto rail drops into: given the authorization payload the
/// caller presented, prove it is a payment the rail honors, then land it.
///
/// `verify` answers the [`VerifiedPayment`] the deposit credits — amount,
/// reference and payer — or `None` for a payload the rail does not honor.
/// `settle` moves the money: the facilitator implementation POSTs the verified
/// pair to the sidecar's `/settle` and returns the chain's transaction hash;
/// the stand-in's default implementation settles to `None` — there is nothing
/// to move. A `None` settle after a `Some` verify is the rail's "could not
/// land" — the deposit stays `confirmed`, the caller sees a refusal, and the
/// next attempt replays cleanly off the nonce anchor.
///
/// The methods are boxed futures rather than `async fn` so the trait stays
/// object-safe: `Config` hands every request a `&dyn RailVerifier`.
///
/// `Send + Sync` because the verifier lives on the shared `Config` the app
/// hands every request; `Debug` because `Config` derives it — implementations
/// must redact their own secrets.
pub trait RailVerifier: std::fmt::Debug + Send + Sync {
    /// Verify a presented authorization payload. `None` means the payload is
    /// not a payment this verifier honors — malformed, wrong scheme, or a bad
    /// signature are indistinguishable to the caller.
    fn verify<'a>(
        &'a self,
        payload: &'a [u8],
        amount_minor: Option<i64>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<VerifiedPayment>> + Send + 'a>>;

    /// Land a verified payment. `Err` means the rail could not settle — a
    /// refused or unreachable facilitator, a reverted transfer — which the
    /// caller maps to the same refusal an unverified payload earns; the
    /// [`SettleRefusal`] it carries is written into the deposit's `meta` for
    /// reconciliation, never answered to the caller.
    fn settle<'a>(
        &'a self,
        _payment: &'a VerifiedPayment,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<RailSettlement, SettleRefusal>> + Send + 'a>,
    > {
        Box::pin(async {
            Err(SettleRefusal {
                may_have_settled: false,
                reason: "the rail settles nothing".to_owned(),
            })
        })
    }
}

/// The authorization's unsigned body — the fields the signature covers, in
/// declaration order (the canonical order `serde_json` keeps for a struct).
/// The x402 shape — `scheme`, `network`, `asset`, `payTo`, `nonce` — is kept so
/// a real EIP-712 wire maps field-for-field; `signature` is the only field the
/// canonical body omits.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthorizationBody<'a> {
    scheme: &'a str,
    network: &'a str,
    asset: &'a str,
    amount_minor: i64,
    pay_to: &'a str,
    nonce: &'a str,
    payer: &'a str,
}

/// The wire form the caller presents: the canonical body plus its signature,
/// base64url'd. `signature` signs the canonical serialization of the body
/// *without* it, so the bytes verified are the bytes a signer produced.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthorizationWire {
    scheme: String,
    network: String,
    asset: String,
    amount_minor: i64,
    pay_to: String,
    nonce: String,
    payer: String,
    signature: String,
}

/// The stand-in verifier: an Ed25519 signature over the canonical
/// authorization body, checked against a key the operator pins
/// (`OXSUM_X402_VERIFYING_KEY`). Documented as a stand-in — a real x402 rail
/// replaces this with its own [`RailVerifier`] and nothing else changes.
///
/// The pin is the *payer's* public half: the deployment trusts authorizations
/// signed under that key. A deployment without one runs no x402 rail —
/// `POST /api/v1/topups/x402` answers 503, the way the unconfigured Stripe
/// rail does.
#[derive(Debug, Clone)]
pub struct Ed25519RailVerifier {
    key: VerifyingKey,
}

impl Ed25519RailVerifier {
    /// Builds the verifier around the pinned payer key.
    #[must_use]
    pub fn new(key: VerifyingKey) -> Self {
        Self { key }
    }

    /// Parses the pinned key from its hex form — the config's
    /// `OXSUM_X402_VERIFYING_KEY`.
    ///
    /// # Errors
    ///
    /// [`WalletError::Misconfigured`] when the value is not a 32-byte hex key.
    pub fn from_hex(raw: &str) -> Result<Self, WalletError> {
        let mut bytes = [0u8; 32];
        let raw = raw.trim();
        if raw.len() != 64 {
            return Err(WalletError::Misconfigured(
                "OXSUM_X402_VERIFYING_KEY must be 64 hex characters".into(),
            ));
        }
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&raw[i * 2..i * 2 + 2], 16).map_err(|_| {
                WalletError::Misconfigured("OXSUM_X402_VERIFYING_KEY is not hex".into())
            })?;
        }
        let key = VerifyingKey::from_bytes(&bytes).map_err(|_| {
            WalletError::Misconfigured("OXSUM_X402_VERIFYING_KEY is invalid".into())
        })?;
        Ok(Self::new(key))
    }

    /// Rebuilds the canonical body the signature covers — the unsigned fields
    /// in declaration order, compact JSON, no whitespace. The same rule the
    /// mandate's `canonical_body` pins.
    fn canonical_body(wire: &AuthorizationWire) -> Vec<u8> {
        serde_json::to_vec(&AuthorizationBody {
            scheme: &wire.scheme,
            network: &wire.network,
            asset: &wire.asset,
            amount_minor: wire.amount_minor,
            pay_to: &wire.pay_to,
            nonce: &wire.nonce,
            payer: &wire.payer,
        })
        .unwrap_or_default()
    }
}

impl RailVerifier for Ed25519RailVerifier {
    /// Verifies a base64url'd authorization against the pinned key. `None`
    /// answers every way the payload fails — bad base64, bad JSON, a scheme or
    /// network this stand-in does not serve, or a bad signature — because
    /// which check caught it is the verifier's business.
    fn verify<'a>(
        &'a self,
        payload: &'a [u8],
        _amount_minor: Option<i64>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<VerifiedPayment>> + Send + 'a>>
    {
        Box::pin(async move {
            let payload_str = std::str::from_utf8(payload).ok()?.trim();
            let json = BASE64URL.decode(payload_str).ok()?;
            let wire: AuthorizationWire = serde_json::from_slice(&json).ok()?;
            // The stand-in's own shape: an `exact` scheme on the test network,
            // the credit asset. Anything else belongs to a different rail.
            if wire.scheme != SCHEME_EXACT
                || wire.network != NETWORK_ED25519
                || wire.asset != ASSET_CREDIT
            {
                return None;
            }
            if wire.amount_minor <= 0 || wire.nonce.is_empty() {
                return None;
            }
            let sig_bytes: [u8; 64] = BASE64URL
                .decode(wire.signature.trim())
                .ok()?
                .try_into()
                .ok()?;
            let signature = Signature::from_bytes(&sig_bytes);
            // Verify over exactly the canonical bytes — the pinned-wire rule.
            self.key
                .verify_strict(&Self::canonical_body(&wire), &signature)
                .ok()?;
            Some(VerifiedPayment {
                amount_minor: wire.amount_minor,
                payment_ref: wire.nonce,
                payer: wire.payer,
                context: serde_json::Value::Null,
            })
        })
    }

    /// The stand-in "settles" by declaration — the pinned key *is* the
    /// settlement authority in a test, so an empty hash records that no
    /// chain transaction exists. The deposit row stays `NULL` on the column.
    fn settle<'a>(
        &'a self,
        _payment: &'a VerifiedPayment,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<RailSettlement, SettleRefusal>> + Send + 'a>,
    > {
        Box::pin(async {
            Ok(RailSettlement {
                tx_hash: String::new(),
            })
        })
    }
}

impl crate::Db {
    /// Credits a verified x402 authorization into `organization`'s wallet:
    /// verify the payload, settle it on the rail once, record the deposit
    /// `confirmed` with the rail's transaction hash, run the ledger credit,
    /// flip the row to `credited` — the same walk the redemption and Stripe
    /// rails take, with `payment_ref` carrying the signed nonce as the
    /// idempotency anchor.
    ///
    /// `amount_minor` is the caller-declared credit amount the rail must
    /// honor: the facilitator verifier builds `paymentRequirements` around it
    /// (the stand-in ignores it — the signed body commits the amount).
    ///
    /// One nonce has one durable dispatch claim, committed before network I/O.
    /// Unknown outcomes retain that fence until external reconciliation; a
    /// retry never resends a transfer to discover whether it already succeeded.
    /// Explicitly refused, definitely unsent transfers may be attempted again.
    ///
    /// The `deposit.credited` event and `balance.low` latch-clear fire only on
    /// the actual `confirmed → credited` flip, like every other rail (issue
    /// #200). `received_minor` records what the authorization declared paid —
    /// the same `amount_minor` the signed body commits, so there is no
    /// under/over gap.
    ///
    /// `verifier` decides whether the payload is a payment the rail honors; an
    /// unverified payload or a settlement the rail could not land is
    /// [`WalletError::Forbidden`]. The returned receipt is the wallet's own
    /// answer — `is_new` is `false` on a replay.
    ///
    /// # Errors
    ///
    /// [`WalletError::Forbidden`] for an unverified authorization or a
    /// settlement the rail refuses; storage and ledger failures surface as
    /// [`WalletError`].
    pub async fn credit_x402_deposit(
        &self,
        wallet: &Wallet,
        organization_id: Uuid,
        verifier: &dyn RailVerifier,
        payload: &[u8],
        amount_minor: Option<i64>,
        on: time::Date,
    ) -> Result<Receipt, WalletError> {
        let payment = verifier
            .verify(payload, amount_minor)
            .await
            .ok_or_else(|| WalletError::Forbidden("the payment is not verified".into()))?;

        wallet.require_customer(organization_id)?;
        if payment.amount_minor <= 0 {
            return Err(WalletError::InvalidInput(
                "verified payment amount must be positive".into(),
            ));
        }
        // Persist the authorized dispatch identity before network I/O. An
        // abandoned claim is pending reconciliation, never permission to resend.
        let authorization = serde_json::json!({"amountMinor": payment.amount_minor,
            "payer": payment.payer, "context": payment.context});
        let mut tx = wallet.begin_financial().await?;
        wallet.lock_append_in(&mut tx).await?;
        sqlx::query("INSERT INTO oxsum.deposits(deposit_id,organization_id,rail,payment_ref,amount_minor,received_minor,status,meta) VALUES($1,$2,$3,$4,$5,$5,'confirmed',$6) ON CONFLICT(rail,organization_id,payment_ref) DO NOTHING")
            .bind(Uuid::new_v4()).bind(organization_id).bind(RAIL_X402).bind(&payment.payment_ref)
            .bind(payment.amount_minor).bind(serde_json::json!({"scheme": SCHEME_EXACT,"network":NETWORK_ED25519,"asset":ASSET_CREDIT,"payer":payment.payer}))
            .execute(tx.connection()).await?;
        let deposit = sqlx::query("SELECT deposit_id,status,amount_minor,meta,facilitator_tx_hash FROM oxsum.deposits WHERE rail=$1 AND organization_id=$2 AND payment_ref=$3 FOR UPDATE")
            .bind(RAIL_X402).bind(organization_id).bind(&payment.payment_ref).fetch_one(tx.connection()).await?;
        if deposit.try_get::<i64, _>("amount_minor")? != payment.amount_minor
            || deposit.try_get::<serde_json::Value, _>("meta")?["payer"].as_str()
                != Some(payment.payer.as_str())
        {
            return Err(WalletError::Conflict(
                "x402 authorization differs from its original source".into(),
            ));
        }
        let deposit_id: Uuid = deposit.try_get("deposit_id")?;
        let attempt = sqlx::query("SELECT attempt_id,authorization_json,state FROM oxsum.x402_settlement_attempts WHERE customer_id=$1 AND deposit_id=$2 FOR UPDATE")
            .bind(organization_id).bind(deposit_id).fetch_optional(tx.connection()).await?;
        let mut dispatch = None;
        if let Some(attempt) = attempt {
            if attempt.try_get::<serde_json::Value, _>("authorization_json")? != authorization {
                return Err(WalletError::Conflict(
                    "x402 authorization differs from its dispatch identity".into(),
                ));
            }
            match attempt.try_get::<&str, _>("state")? {
                "confirmed" => {}
                "refused" => {
                    let id = Uuid::new_v4();
                    sqlx::query("UPDATE oxsum.x402_settlement_attempts SET state='claimed',attempt_id=$3,reason=NULL,updated_at=now() WHERE customer_id=$1 AND deposit_id=$2")
                        .bind(organization_id).bind(deposit_id).bind(id).execute(tx.connection()).await?;
                    dispatch = Some(id);
                }
                _ => {
                    return Err(WalletError::Conflict(
                        "x402 settlement is pending external confirmation".into(),
                    ));
                }
            }
        } else {
            let id = Uuid::new_v4();
            let existing_hash: Option<String> = deposit.try_get("facilitator_tx_hash")?;
            let credited = deposit.try_get::<&str, _>("status")? == "credited";
            let confirmed = existing_hash.is_some() || credited;
            sqlx::query("INSERT INTO oxsum.x402_settlement_attempts(business_id,customer_id,deposit_id,attempt_id,authorization_json,state,transaction_hash) SELECT business_id,$1,$2,$3,$4,$5,$6 FROM oxsum.customer_profiles WHERE organization_id=$1")
                .bind(organization_id).bind(deposit_id).bind(id).bind(&authorization)
                .bind(if confirmed {"confirmed"} else {"claimed"})
                .bind(if confirmed {Some(existing_hash.unwrap_or_default())} else {None})
                .execute(tx.connection()).await?;
            if !confirmed {
                dispatch = Some(id);
            }
        }
        tx.commit().await?;
        if let Some(attempt_id) = dispatch {
            let result = verifier.settle(&payment).await;
            let mut tx = wallet.begin_financial().await?;
            wallet.lock_append_in(&mut tx).await?;
            match result {
                Ok(settlement) => {
                    let changed = sqlx::query("UPDATE oxsum.x402_settlement_attempts SET state='confirmed',transaction_hash=$3,updated_at=now() WHERE customer_id=$1 AND attempt_id=$2 AND state='claimed'")
                        .bind(organization_id).bind(attempt_id).bind(&settlement.tx_hash).execute(tx.connection()).await?.rows_affected();
                    if changed != 1 {
                        return Err(WalletError::Conflict(
                            "x402 dispatch ownership changed".into(),
                        ));
                    }
                    sqlx::query("UPDATE oxsum.deposits SET facilitator_tx_hash=NULLIF($2,''),meta=meta-'settleRefusal',updated_at=now() WHERE deposit_id=$1")
                        .bind(deposit_id).bind(&settlement.tx_hash).execute(tx.connection()).await?;
                }
                Err(refusal) => {
                    sqlx::query("UPDATE oxsum.x402_settlement_attempts SET state=$3,reason=$4,updated_at=now() WHERE customer_id=$1 AND attempt_id=$2 AND state='claimed'")
                        .bind(organization_id).bind(attempt_id).bind(if refusal.may_have_settled {"unknown"} else {"refused"})
                        .bind(&refusal.reason).execute(tx.connection()).await?;
                    sqlx::query("UPDATE oxsum.deposits SET meta=meta||jsonb_build_object('settleRefusal',$2::text),updated_at=now() WHERE deposit_id=$1")
                        .bind(deposit_id).bind(&refusal.reason).execute(tx.connection()).await?;
                    tx.commit().await?;
                    return Err(WalletError::Forbidden(
                        "the payment could not settle".into(),
                    ));
                }
            }
            tx.commit().await?;
        }
        let mut tx = wallet.begin_financial().await?;
        wallet.lock_append_in(&mut tx).await?;
        sqlx::query("SELECT deposit_id FROM oxsum.deposits WHERE deposit_id=$1 AND organization_id=$2 FOR UPDATE")
            .bind(deposit_id).bind(organization_id).fetch_one(tx.connection()).await?;
        // The credit replays under the nonce-derived key: a retried or raced
        // call answers the standing receipt (`is_new: false`), never a second
        // credit. A *persistent* `top_up` failure here is the rail's dangerous
        // edge — the chain transfer already committed (`facilitator_tx_hash` is
        // durable) while the wallet never saw the money. Record why on the
        // standing `confirmed` row so an operator reconciling
        // `confirmed + facilitator_tx_hash IS NOT NULL` deposits reads the
        // cause; the row is exactly what a credit-recovery pass re-selects.
        let receipt = match wallet
            .top_up_in(
                &mut tx,
                &format!("x402:{}", payment.payment_ref),
                payment.amount_minor,
                on,
            )
            .await
        {
            Ok(receipt) => receipt,
            Err(error) => {
                tx.rollback().await?;
                tracing::error!(%error, payment_ref = %payment.payment_ref,
                    "x402 credit failed after the chain transfer committed");
                let _ = sqlx::query(
                    "UPDATE oxsum.deposits \
                     SET meta = meta || jsonb_build_object('creditError', $1::text), \
                         updated_at = now() \
                     WHERE rail = $2 AND organization_id = $3 AND payment_ref = $4",
                )
                .bind(error.to_string())
                .bind(RAIL_X402)
                .bind(organization_id)
                .bind(&payment.payment_ref)
                .execute(self.pool())
                .await;
                return Err(error);
            }
        };

        // Flip the standing row to credited where it is not already — on a
        // replay `deposit_id` is this call's fresh id, so look the row up by
        // the nonce anchor instead. The event and latch-clear fire only on the
        // actual flip.
        let flipped = sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = 'credited', entry_id = $1, updated_at = now() \
             WHERE rail = $2 AND organization_id = $3 AND payment_ref = $4 \
               AND status <> 'credited'",
        )
        .bind(*receipt.entry_id.as_uuid())
        .bind(RAIL_X402)
        .bind(organization_id)
        .bind(&payment.payment_ref)
        .execute(tx.connection())
        .await?
        .rows_affected();
        if flipped > 0 {
            Self::enqueue_event(
                &mut tx,
                organization_id,
                DEPOSIT_CREDITED,
                serde_json::json!({
                    "rail": RAIL_X402,
                    "paymentRef": payment.payment_ref,
                    "amountMinor": payment.amount_minor,
                    "entryId": receipt.entry_id.as_uuid(),
                }),
            )
            .await?;
            if let Ok(available) = wallet.available_in(tx.connection()).await {
                Self::clear_balance_low(&mut tx, organization_id, available).await?;
            }
        }
        tx.commit().await?;
        Ok(receipt)
    }

    /// Retries the wallet credit for x402 deposits whose chain transfer
    /// committed but whose `top_up` failed — the rows `credit_x402_deposit`
    /// marks with `meta.creditError` (issue #1089).
    ///
    /// Each row is claimed `FOR UPDATE` while the credit is attempted, and the
    /// credit runs under the same nonce-derived key (`x402:<payment_ref>`) the
    /// request path used — the ledger's idempotency gate makes a recovered
    /// grant credit exactly once, whether it raced a retry or replayed one.
    /// On success the row flips `confirmed → credited`, drops `creditError`,
    /// and fires the same `deposit.credited` event and `balance.low`
    /// latch-clear as the request path. On failure `meta.creditAttempts`
    /// counts up; at [`X402_CREDIT_MAX_ATTEMPTS`] the row is marked
    /// `creditExhausted` and left `confirmed` — it stops retrying but stays
    /// visible to the `DepositsStuck` drift class rather than being hidden.
    ///
    /// The pass is idempotent and safe to run unleadered: two workers racing
    /// one row serialize on its `FOR UPDATE` claim, and the loser's `top_up`
    /// replays the standing receipt.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`]; a per-row `top_up` failure
    /// is recorded on the row, not propagated.
    pub async fn recover_x402_credits(
        &self,
        tenants: &crate::Tenants,
        on: time::Date,
    ) -> Result<X402RecoveryReport, WalletError> {
        let mut report = X402RecoveryReport::default();
        let rows: Vec<(Uuid, String, String, i64, i32)> = sqlx::query_as(
            "SELECT d.organization_id, o.tenant_id, d.payment_ref, d.amount_minor, \
                    COALESCE((d.meta->>'creditAttempts')::int, 0) \
             FROM oxsum.deposits d JOIN oxsum.organizations o \
               ON o.organization_id = d.organization_id \
             WHERE d.rail = $1 AND d.status = 'confirmed' \
               AND (d.facilitator_tx_hash IS NOT NULL OR EXISTS(SELECT 1 FROM oxsum.x402_settlement_attempts a WHERE a.customer_id=d.organization_id AND a.deposit_id=d.deposit_id AND a.state='confirmed')) \
               AND d.meta->>'creditExhausted' IS NULL \
             ORDER BY d.updated_at LIMIT $2",
        )
        .bind(RAIL_X402)
        .bind(RECOVERY_BATCH)
        .fetch_all(self.pool())
        .await?;
        for (organization_id, tenant_id, payment_ref, amount_minor, _attempts) in rows {
            report.found += 1;
            // Claim the row for the whole attempt so a racing request or
            // second worker's pass serializes on it rather than crediting in
            // parallel.
            let wallet = tenants.get(&tenant_id).await?;
            wallet.require_customer(organization_id)?;
            let mut tx = wallet.begin_financial().await?;
            wallet.lock_append_in(&mut tx).await?;
            let claimed: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM oxsum.deposits \
                 WHERE rail = $1 AND organization_id = $2 AND payment_ref = $3 \
                   AND status = 'confirmed' AND (facilitator_tx_hash IS NOT NULL OR EXISTS(SELECT 1 FROM oxsum.x402_settlement_attempts a WHERE a.customer_id=deposits.organization_id AND a.deposit_id=deposits.deposit_id AND a.state='confirmed')) FOR UPDATE)",
            )
            .bind(RAIL_X402)
            .bind(organization_id)
            .bind(&payment_ref)
            .fetch_one(tx.connection())
            .await?;
            if !claimed {
                tx.rollback().await?;
                continue;
            }
            match wallet
                .top_up_in(&mut tx, &format!("x402:{payment_ref}"), amount_minor, on)
                .await
            {
                Ok(receipt) => {
                    let flipped = sqlx::query(
                        "UPDATE oxsum.deposits \
                         SET status = 'credited', entry_id = $1, \
                             meta = meta - 'creditError' - 'creditAttempts', \
                             updated_at = now() \
                         WHERE rail = $2 AND organization_id = $3 AND payment_ref = $4 \
                           AND status <> 'credited'",
                    )
                    .bind(*receipt.entry_id.as_uuid())
                    .bind(RAIL_X402)
                    .bind(organization_id)
                    .bind(&payment_ref)
                    .execute(tx.connection())
                    .await?
                    .rows_affected();
                    if flipped > 0 {
                        Self::enqueue_event(
                            &mut tx,
                            organization_id,
                            DEPOSIT_CREDITED,
                            serde_json::json!({
                                "rail": RAIL_X402,
                                "paymentRef": payment_ref,
                                "amountMinor": amount_minor,
                                "entryId": receipt.entry_id.as_uuid(),
                                "recovered": true,
                            }),
                        )
                        .await?;
                        if let Ok(available) = wallet.available_in(tx.connection()).await {
                            Self::clear_balance_low(&mut tx, organization_id, available).await?;
                        }
                    }
                    tx.commit().await?;
                    report.recovered += 1;
                }
                Err(error) => {
                    // Posting failures poison the op. Record diagnostics only
                    // after rollback, under a fresh customer/source lock.
                    tx.rollback().await?;
                    let mut tx = wallet.begin_financial().await?;
                    wallet.lock_append_in(&mut tx).await?;
                    let current: Option<i32> = sqlx::query_scalar("SELECT COALESCE((meta->>'creditAttempts')::int,0) FROM oxsum.deposits WHERE rail=$1 AND organization_id=$2 AND payment_ref=$3 AND status='confirmed' FOR UPDATE")
                        .bind(RAIL_X402).bind(organization_id).bind(&payment_ref).fetch_optional(tx.connection()).await?;
                    let Some(attempts) = current else {
                        continue;
                    };
                    let attempts = attempts + 1;
                    if attempts >= X402_CREDIT_MAX_ATTEMPTS {
                        sqlx::query(
                            "UPDATE oxsum.deposits \
                             SET meta = meta || jsonb_build_object(\
                                     'creditError', $1::text, \
                                     'creditAttempts', $2::int, \
                                     'creditExhausted', true), \
                                 updated_at = now() \
                             WHERE rail = $3 AND organization_id = $4 AND payment_ref = $5",
                        )
                        .bind(error.to_string())
                        .bind(attempts)
                        .bind(RAIL_X402)
                        .bind(organization_id)
                        .bind(&payment_ref)
                        .execute(tx.connection())
                        .await?;
                        report.exhausted += 1;
                    } else {
                        sqlx::query(
                            "UPDATE oxsum.deposits \
                             SET meta = meta || jsonb_build_object(\
                                     'creditError', $1::text, \
                                     'creditAttempts', $2::int), \
                                 updated_at = now() \
                             WHERE rail = $3 AND organization_id = $4 AND payment_ref = $5",
                        )
                        .bind(error.to_string())
                        .bind(attempts)
                        .bind(RAIL_X402)
                        .bind(organization_id)
                        .bind(&payment_ref)
                        .execute(tx.connection())
                        .await?;
                        report.still_failing += 1;
                    }
                    tx.commit().await?;
                }
            }
        }
        Ok(report)
    }
}
