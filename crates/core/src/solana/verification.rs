//! Verification for solana.

use super::arithmetic;
use super::chain::{
    ChainLookup, ExpectedPayout, ExpectedTransfer, SanctionsScreen, ScanWalk, ScreenVerdict,
    ValidatedTransfer,
};
use super::pricing::{
    AssetTerms, LockedRate, PriceOracle, SPL_TOKEN_PROGRAM_ID, SolanaCluster, SolanaPricing,
    TOKEN_2022_PROGRAM_ID,
};
use super::records::SolanaVerification;
use super::terms::{SolanaRailVerifier, SolanaTerms};
use crate::error::WalletError;
use crate::x402::{RailSettlement, RailVerifier, SettleRefusal, VerifiedPayment};
use serde_json::json;

impl SolanaRailVerifier {
    /// Builds the verifier around its chain lookup and terms — the static-rate
    /// shape, priced from each asset's `rate_micro`. Equivalent to
    /// [`Self::with_pricing`] under `SolanaPricing::Static` and no oracle: the
    /// devnet/test seam and the shape a verifier built before the rail's
    /// oracle cut keeps.
    #[must_use]
    pub fn new(chain: std::sync::Arc<dyn ChainLookup>, terms: SolanaTerms) -> Self {
        Self::with_pricing(chain, terms, SolanaPricing::Static, None)
    }

    /// Builds the verifier with its open-time pricing policy and oracle
    /// (issue #1139): `SolanaPricing::Oracle` plus the `PriceOracle` a `sol`
    /// intent samples, or `SolanaPricing::Static` (the `oracle` is then
    /// unused). Each `AssetTerms::rate_micro` still carries the static figure
    /// the `Static` arm locks and the pegged path always uses.
    #[must_use]
    pub fn with_pricing(
        chain: std::sync::Arc<dyn ChainLookup>,
        terms: SolanaTerms,
        pricing: SolanaPricing,
        oracle: Option<std::sync::Arc<dyn PriceOracle>>,
    ) -> Self {
        Self {
            chain,
            terms,
            pricing,
            oracle,
            sanctions: None,
        }
    }

    /// Attaches the sanctions screen the credit path runs on every debited
    /// funding party of the located transfer (issues #1144, #1178).
    /// `SolanaRailVerifier::new` leaves the screen off — a deployment that
    /// never configures `OXSUM_SOLANA_SANCTIONS_*` sees no change at all.
    #[must_use]
    pub fn with_sanctions(mut self, sanctions: std::sync::Arc<dyn SanctionsScreen>) -> Self {
        self.sanctions = Some(sanctions);
        self
    }

    /// The deployment's acceptance terms — the `meta` an intent writes.
    #[must_use]
    pub fn terms(&self) -> &SolanaTerms {
        &self.terms
    }

    /// The reconciliation scan (issue #1149): the on-chain half delegated to
    /// the rail's `ChainLookup` — `payTo`'s inbound transfers over the last
    /// `max_signatures` of its signature history, each already filtered to a
    /// real delivery into the vault in a whitelisted asset. The [`ScanWalk`]
    /// carries the walk's real coverage (issue #1188): signatures inspected,
    /// paying transfers found (one per asset leg), and whether the bound cut
    /// the walk short. The caller diffs the credited signatures against the
    /// recorded deposits; the scan itself never writes — it reports.
    pub async fn scan_received(&self, max_signatures: usize) -> ScanWalk {
        self.chain.scan_received(max_signatures).await
    }

    /// The refund-complete chain check (issue #1175): delegates to the
    /// rail's `ChainLookup` — `getTransaction(signature)` read at the same
    /// commitment the rail verifies deposits under. `Some` means the
    /// transaction exists, succeeded and delivered a computable delta to the
    /// frozen refund address on the frozen mint; `delivered` rides up
    /// unjudged for the caller to compare against the frozen refund amount.
    /// `None` is every non-proof — nonexistent, failed, wrong recipient,
    /// wrong mint — one indistinguishable answer at the seam.
    pub async fn validate_payout(
        &self,
        signature: &str,
        expected: &ExpectedPayout,
    ) -> Option<ValidatedTransfer> {
        self.chain.validate_payout(signature, expected).await
    }

    /// A whitelisted mint's on-chain decimals via the chain lookup — `None`
    /// when the lookup cannot answer. The boot calls this once per
    /// whitelisted SPL mint so a mint's own account, not an operator's
    /// declaration, sets `asset_decimals` (issues #1129, #1140).
    pub async fn mint_decimals(&self, mint: &str) -> Option<u32> {
        self.chain.mint_decimals(mint).await
    }

    /// The program owning a whitelisted mint account — the boot refuses a
    /// Token-2022 mint (issue #1140). `None` when the lookup cannot answer.
    pub async fn mint_owner(&self, mint: &str) -> Option<String> {
        self.chain.mint_owner(mint).await
    }

    /// What an intent opened now locks as `rate_micro` for `asset` — the
    /// whitelist entry the open request named (issue #1139).
    ///
    /// A USD-pegged asset prices statically — the parity `rate_micro` is a
    /// constant of the deployment (a USDC rate does not float against an
    /// oracle), so `LockedRate::Static` answers without an oracle call.
    ///
    /// A volatile (`sol`) asset prices by `self.pricing`: `Static` (the
    /// legacy form or the devnet opt-in) locks its `AssetTerms::rate_micro`;
    /// `Oracle` samples the oracle and gates the quote — refusing `Err`
    /// rather than falling back — when the oracle cannot answer, the freshest
    /// quote is older than `max_quote_age_secs`, or `conf/price` exceeds
    /// `max_conf_ratio`. The quote itself rides in `LockedRate::Oracle` so
    /// the intent's `meta` records what priced it.
    ///
    /// # Errors
    ///
    /// `WalletError::Forbidden` when a `sol` intent has no usable oracle
    /// quote — the open must not mint a rate silently. `WalletError::
    /// Misconfigured` when `pricing` is `Oracle` but no oracle was bound (a
    /// server bug, not a market state).
    pub async fn resolve_rate(&self, asset: &AssetTerms) -> Result<LockedRate, WalletError> {
        // A USD-pegged asset prices at the fixed parity — no oracle is
        // consulted for a token whose rate is a constant of the deployment.
        if asset.usd_pegged() {
            return Ok(LockedRate::Static {
                rate_micro: asset.rate_micro,
            });
        }
        match &self.pricing {
            SolanaPricing::Static => Ok(LockedRate::Static {
                rate_micro: asset.rate_micro,
            }),
            SolanaPricing::Oracle {
                feed_id,
                max_quote_age_secs,
                max_conf_ratio,
            } => {
                let oracle = self.oracle.as_ref().ok_or_else(|| {
                    WalletError::Misconfigured(
                        "the solana rail is oracle-priced but no price oracle is bound".into(),
                    )
                })?;
                let quote = oracle.latest(feed_id).await.ok_or_else(|| {
                    WalletError::Forbidden(
                        "no usable SOL/USD price: the oracle did not answer".into(),
                    )
                })?;
                let now = time::OffsetDateTime::now_utc().unix_timestamp();
                let age = now - quote.publish_time;
                if age > *max_quote_age_secs {
                    return Err(WalletError::Forbidden(format!(
                        "the SOL/USD quote is stale: published {age}s ago, over the \
                         {max_quote_age_secs}s bound"
                    )));
                }
                // A quote from the future is a clock-skew symptom; treat it as
                // unusable rather than trusting a publish_time ahead of now.
                if age < -(*max_quote_age_secs) {
                    return Err(WalletError::Forbidden(
                        "the SOL/USD quote's publish_time is in the future".into(),
                    ));
                }
                if quote.conf_ratio() > *max_conf_ratio {
                    return Err(WalletError::Forbidden(format!(
                        "the SOL/USD quote's confidence is too wide: conf/price {:.4} exceeds \
                         the {:.4} bound",
                        quote.conf_ratio(),
                        max_conf_ratio
                    )));
                }
                let rate_micro = quote.to_rate_micro().ok_or_else(|| {
                    WalletError::Forbidden("the SOL/USD quote could not price a rate".into())
                })?;
                Ok(LockedRate::Oracle { rate_micro, quote })
            }
        }
    }

    /// The boot-time mint audit (issues #1129, #1140, #1182): every
    /// whitelisted SPL mint is read on-chain once — its `decimals` replaces
    /// the config's placeholder so the mint's own figure prices deposits, its
    /// `owner` program must be the classic SPL Token program
    /// ([`SPL_TOKEN_PROGRAM_ID`]) and nothing else, and its account data must
    /// parse as the classic mint layout (the `mint_decimals` read refuses a
    /// truncated or uninitialized mint, so the decimals byte is never read
    /// off data that is not a mint). Token-2022 is still named explicitly —
    /// its transfer-fee and hook extensions are the known wrong shape —
    /// while every other owner names itself: an account owned by the System
    /// program or a custom program is not a mint at all. A native-SOL-only
    /// whitelist reads nothing. `Err` names the mint and the fault — the
    /// boot refuses to start rather than misprice or accept an
    /// extension-laden mint.
    pub async fn verify_mints(&mut self) -> Result<(), String> {
        self.confirm_cluster().await?;
        for asset in &mut self.terms.assets {
            let Some(mint) = asset.spl_token_mint.clone() else {
                continue;
            };
            let key = asset.key.clone();
            let owner = self.chain.mint_owner(&mint).await.ok_or_else(|| {
                format!("could not read the {key:?} mint's owner program on-chain")
            })?;
            if owner == TOKEN_2022_PROGRAM_ID {
                return Err(format!(
                    "the {key:?} mint {mint} is owned by Token-2022 — the rail only \
                     accepts classic SPL Token mints (its transfer-fee and hook \
                     extensions are not modelled)"
                ));
            }
            if owner != SPL_TOKEN_PROGRAM_ID {
                return Err(format!(
                    "the {key:?} mint {mint} is owned by {owner}, not the classic SPL \
                     Token program {SPL_TOKEN_PROGRAM_ID} — the account is not a \
                     classic SPL mint"
                ));
            }
            let decimals =
                self.chain.mint_decimals(&mint).await.ok_or_else(|| {
                    format!("could not read the {key:?} mint's decimals on-chain")
                })?;
            // The mint's own figure is authoritative — under the whitelist
            // the spec's 0 placeholder just fills. The legacy single-mint
            // form carries the declared `OXSUM_SOLANA_DECIMALS` here instead,
            // so the same line cross-checks the operator's figure on-chain
            // the way the #1129 boot check did.
            if asset.asset_decimals != 0 && asset.asset_decimals != decimals {
                return Err(format!(
                    "the {key:?} asset declares {} decimals but its mint reports \
                     {decimals} on-chain — refusing to start on a 10^{} mispricing",
                    asset.asset_decimals,
                    (asset.asset_decimals as i64 - decimals as i64).abs()
                ));
            }
            asset.asset_decimals = decimals;
        }
        // The flat fields mirror the default asset — refresh them once the
        // audit filled the real decimals.
        let default = self
            .terms
            .assets
            .iter()
            .find(|asset| asset.key == self.terms.default_asset)
            .cloned()
            .unwrap_or_else(|| self.terms.assets[0].clone());
        self.terms.spl_token_mint = default.spl_token_mint;
        self.terms.asset_decimals = default.asset_decimals;
        self.terms.rate_micro = default.rate_micro;
        Ok(())
    }

    /// Confirms the resolved `terms.cluster` against the chain's own
    /// `getGenesisHash` (issue #1203). The endpoints' URL keywords only
    /// *imply* the cluster — a `devnet` in a hostname is a hint, not proof —
    /// so the boot asks the network itself before it trusts the `cluster`
    /// the open intent answers (the page's only network hint). A local
    /// test-validator generates its own genesis, so an unrecognized hash
    /// warns-and-serves rather than brick a local dev loop. `Err` fires only
    /// when the endpoint provably serves a *different public* cluster — the
    /// answered hash is another cluster's canonical genesis — naming both so
    /// an operator sees the crossed network; an unreachable probe or an
    /// unclassifiable hash warns and serves under the resolved cluster.
    async fn confirm_cluster(&self) -> Result<(), String> {
        let Some(expected) = self.terms.cluster.genesis_hash() else {
            return Err(format!(
                "the resolved solana cluster {} names no canonical genesis hash — \
                 the rail cannot confirm which network its endpoints serve",
                self.terms.cluster.as_str()
            ));
        };
        let Some(answered) = self.chain.genesis_hash().await else {
            // A lookup that cannot answer is not a mismatch — warn and serve
            // under the URL-implied cluster rather than refuse a boot whose
            // only fault is an unreachable (or unimplemented) probe. The
            // mismatch arm below is the refusal the issue asks for.
            tracing::warn!(
                cluster = %self.terms.cluster.as_str(),
                "the solana endpoints could not answer getGenesisHash — the \
                 declared cluster is only URL-implied, not chain-confirmed"
            );
            return Ok(());
        };
        if answered == expected {
            return Ok(());
        }
        // The hard refusal is only ever a *crossed public network*: the
        // endpoint provably serves a different public cluster than the one
        // `terms` resolved — e.g. a `devnet`-hinted URL that is really a
        // mainnet backend (the silent-mainnet failure). A hash that is
        // neither the resolved cluster's nor another public cluster's — a
        // local test-validator's freshly-generated genesis, or a private
        // fork — is unclassifiable, so the boot warns and serves under the
        // declared cluster rather than brick a local dev loop.
        let other_public = [
            SolanaCluster::MainnetBeta,
            SolanaCluster::Devnet,
            SolanaCluster::Testnet,
        ]
        .iter()
        .filter(|c| **c != self.terms.cluster)
        .any(|c| c.genesis_hash() == Some(answered.as_str()));
        if other_public {
            return Err(format!(
                "the solana endpoints serve genesis hash {answered}, but the resolved \
                 cluster is {} (genesis {expected}) — the URLs' shape implied the \
                 wrong public network; point OXSUM_SOLANA_RPC_URLS at the {} cluster",
                self.terms.cluster.as_str(),
                self.terms.cluster.as_str(),
            ));
        }
        tracing::warn!(
            cluster = %self.terms.cluster.as_str(),
            genesis = %answered,
            "the solana endpoints answered a genesis hash that is neither the \
             resolved cluster's nor another public cluster's — a local validator \
             or private fork; serving under the declared cluster"
        );
        Ok(())
    }

    /// The asset figures an opened intent locked in its `meta` — what verify
    /// must honor. `asset` names the whitelist key the intent opened under;
    /// the figures fall back to that asset's *whitelist* terms for any field
    /// the meta did not record, so a deposit opened before a config change —
    /// or before the whitelist existed (no `asset` at all — the deployment's
    /// `default_asset` stands in, and the flat legacy fields keep their
    /// pre-whitelist meaning) — still verifies under what it promised.
    /// `meta` is the deposit's own column, not caller input, so a poisoned
    /// field simply does not override — it was written by
    /// `open_solana_deposit` itself.
    pub(super) fn locked_asset_terms(&self, meta: &serde_json::Value) -> AssetTerms {
        let get = |key: &str| meta.get(key);
        // The figures the meta omits fall back to the whitelist entry the
        // locked `asset` names — or, for an intent that predates the
        // whitelist, the flat deployment terms (the default asset's figures,
        // which is what the legacy fields held).
        let fallback = meta
            .get("asset")
            .and_then(serde_json::Value::as_str)
            .and_then(|key| self.terms.terms_for_asset(Some(key)))
            .unwrap_or_else(|| AssetTerms {
                key: self.terms.default_asset.clone(),
                spl_token_mint: self.terms.spl_token_mint.clone(),
                asset_decimals: self.terms.asset_decimals,
                rate_micro: self.terms.rate_micro,
            });
        AssetTerms {
            key: get("asset")
                .and_then(serde_json::Value::as_str)
                .map_or(fallback.key, str::to_owned),
            spl_token_mint: match meta.get("splToken") {
                Some(serde_json::Value::Null) => None,
                Some(v) => v.as_str().map(str::to_owned).or(fallback.spl_token_mint),
                None => fallback.spl_token_mint,
            },
            asset_decimals: get("assetDecimals")
                .and_then(serde_json::Value::as_u64)
                .map_or(fallback.asset_decimals, |d| d as u32),
            rate_micro: get("rateMicro")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(fallback.rate_micro),
        }
    }

    /// Verifies a presented intent `payload` against the terms locked in
    /// `meta` — the intent's own promise, not the deployment's live config.
    /// This is what `credit_solana_deposit` calls once it holds the row's
    /// `meta`; a mid-flight `OXSUM_SOLANA_*` change cannot retro-price or
    /// re-target a pending deposit. A `meta.splToken` off the deployment's
    /// whitelist is refused outright — the stored mint was never payable, so
    /// the intent cannot settle (issue #1140, defensive).
    ///
    /// The answer is the three-way [`SolanaVerification`]: a located paying
    /// transfer that underpays is `Short`, not `Unpaid` — the distinction
    /// that lets the credit path mark `underpaid` instead of leaving the row
    /// `pending` forever (issue #1142). The comparison is per-asset:
    /// `expected` is the locked mint's base units, so a short USDC payment
    /// is judged in USDC units and a short SOL one in lamports.
    pub async fn verify_locked<'a>(
        &'a self,
        payload: &'a [u8],
        amount_minor: Option<i64>,
        meta: &'a serde_json::Value,
    ) -> SolanaVerification {
        let locked = self.locked_asset_terms(meta);
        if !self.terms.mint_accepted(locked.spl_token_mint.as_deref()) {
            return SolanaVerification::Unpaid;
        }
        let pay_to = meta
            .get("payTo")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&self.terms.pay_to)
            .to_owned();
        self.verify_with(payload, amount_minor, &pay_to, &locked)
            .await
    }

    /// The shared verify body: `terms` is either the deployment's default
    /// asset's `AssetTerms` (the `verify` seam, used wherever no locked intent
    /// is in hand) or the intent's own locked asset figures (the credit
    /// path); `pay_to` is the recipient the terms demand. `expected` — the
    /// base units the payment had to deliver — converts the opened credit
    /// figure at `terms`' rate and decimals, so the under/over verdict is
    /// always in the locked asset's own units (issue #1142).
    async fn verify_with(
        &self,
        payload: &[u8],
        amount_minor: Option<i64>,
        pay_to: &str,
        terms: &AssetTerms,
    ) -> SolanaVerification {
        let Some(reference) = std::str::from_utf8(payload)
            .ok()
            .map(str::trim)
            .filter(|r| !r.is_empty())
        else {
            return SolanaVerification::Unpaid;
        };
        // A lookup error is NOT "unpaid" — an unreachable endpoint or an RPC
        // refusal must defer the row, never feed the expiry sweep (issue
        // #1174). Only an `Ok` list below can yield `Unpaid`.
        let signatures = match self.chain.find_reference(reference).await {
            Ok(signatures) => signatures,
            Err(error) => {
                tracing::warn!(
                    reference,
                    error = %error,
                    "solana find_reference failed; the verify defers, it does not expire"
                );
                return SolanaVerification::Deferred;
            }
        };
        // The intent's declared credit amount is what the deposit opened
        // for — `amount_minor` is the caller's claim, the opened deposit's
        // `amount_minor` is authoritative. Convert it to the base units the
        // payment had to deliver at the locked rate and decimals.
        let Some(opened) = amount_minor else {
            return SolanaVerification::Unpaid;
        };
        let expected =
            arithmetic::credits_to_asset_units(opened, terms.rate_micro, terms.asset_decimals);
        // Walk every signature the marker indexed, newest first. The first
        // honoring transfer — `delivered ≥ expected` — is the payment, so a
        // later short or dishonoring transaction on the same marker cannot
        // mask it (issue #1128). A transfer that is the intent's payment but
        // falls short is kept as the underpayment candidate: when nothing
        // honors, the *largest* short delivery names the queue row — the
        // closest attempt, and the one the operator reconciles against
        // (issue #1142). A `validate_transfer` `Err` is NOT "not this
        // payment" — it is "cannot confirm" (a transport failure, or a
        // cross-confirm that disagreed or went unreachable). The walk keeps
        // going past it: a later signature may still honor or fall short, and
        // either verdict is firmer than the error. When the walk ends with
        // nothing honoring, the recorded error makes the verdict `Deferred`
        // regardless of a short candidate — the errored signature may have
        // been the full payment, and `underpaid` is a terminal verdict that
        // would bury a possibly-paid intent. Only a clean walk reports `Short`
        // or `Unpaid` — never letting a lookup failure feed the expiry sweep
        // over a possibly-paid intent (issues #1174, #1209).
        let mut short: Option<ValidatedTransfer> = None;
        let mut had_error = false;
        for signature in &signatures {
            let validated = match self
                .chain
                .validate_transfer(
                    signature,
                    &ExpectedTransfer {
                        recipient: pay_to.to_owned(),
                        amount: expected,
                        spl_token_mint: terms.spl_token_mint.clone(),
                        reference: reference.to_owned(),
                    },
                )
                .await
            {
                Ok(Some(validated)) => validated,
                // Definitively not this intent's payment — try the next
                // signature the marker indexed.
                Ok(None) => continue,
                // Could not confirm this candidate — record it and keep
                // walking: the marker's other signatures may still prove the
                // payment. If nothing does, the flag below makes the verdict
                // Deferred rather than Unpaid.
                Err(error) => {
                    tracing::warn!(
                        signature,
                        error = %error,
                        "solana validate_transfer failed; trying the next candidate"
                    );
                    had_error = true;
                    continue;
                }
            };
            if validated.delivered >= expected {
                return SolanaVerification::Honoring(verified_payment(
                    opened, reference, validated, expected, terms,
                ));
            }
            if short
                .as_ref()
                .is_none_or(|best| validated.delivered > best.delivered)
            {
                short = Some(validated);
            }
        }
        if had_error {
            // The errored candidate may have been the full payment — a short
            // delivery on the same walk does not settle the verdict while a
            // lookup failure stands.
            return SolanaVerification::Deferred;
        }
        match short {
            Some(validated) => SolanaVerification::Short(verified_payment(
                opened, reference, validated, expected, terms,
            )),
            None => SolanaVerification::Unpaid,
        }
    }
}

/// The [`VerifiedPayment`] a located transfer produces: `amount_minor` is the
/// opened figure the ledger would book, `payer` the located signature, and
/// `context` the record the deposit's `meta` merges — `delivered`/`expected`
/// in the locked asset's base units beside the credit conversions, so the
/// queue row reads what the chain actually sent against what the intent
/// demanded (issue #1142).
pub(super) fn verified_payment(
    opened: i64,
    reference: &str,
    validated: ValidatedTransfer,
    expected: i64,
    terms: &AssetTerms,
) -> VerifiedPayment {
    VerifiedPayment {
        // The credit the ledger books is the opened amount — the payment
        // met its terms. `receivedCredits` converts the delivered asset
        // units back at the locked rate so the deposit records what the
        // chain paid in the ledger's own units; an over/under lands there
        // for a human, never auto-patched.
        amount_minor: opened,
        payment_ref: reference.to_owned(),
        payer: validated.signature.clone(),
        context: json!({
            "signature": validated.signature,
            "delivered": validated.delivered,
            "expected": expected,
            "blockTime": validated.block_time,
            // Every debited funding party screening must clear (issue #1178);
            // `payerAddress` keeps the first — the representative the queue
            // row and the flag's `screening.payerAddress` record — for the
            // readers that predate the list.
            "payerAddress": validated.payers.first(),
            "payerAddresses": validated.payers,
            "receivedCredits": arithmetic::asset_units_to_credits(
                validated.delivered,
                terms.rate_micro,
                terms.asset_decimals,
            ),
        }),
    }
}

impl SolanaRailVerifier {
    /// Screens every debited funding party `verify` recorded in the payment's
    /// context (issues #1144, #1178). With no screen configured — a deployment
    /// that never enabled `OXSUM_SOLANA_SANCTIONS_*` — the verdict is `Clear`
    /// and the credit path is exactly as before. When screening *is* on but
    /// the transfer's shape yielded no payer, the verdict is
    /// `TemporarilyUnavailable`, never `Clear`: an address the rail cannot
    /// name is an address it cannot clear, and deny-until-cleared refuses to
    /// book unscreened money (the row stays `pending` for an operator, the
    /// same posture an unreachable screening API takes).
    ///
    /// The walk covers the whole `payerAddresses` list — a transfer funded
    /// by several wallets (a clean fee-paying relayer plus a second debited
    /// source) is screened on each, so a sanctioned source cannot launder the
    /// deposit through the relayer's fee-only debit. The first `Flagged`
    /// wins outright — one hit parks the deposit whatever the other parties
    /// answer — and a `TemporarilyUnavailable` on any party with no `Flagged`
    /// defers the credit the same way an unreachable screen does.
    pub async fn screen_payer(&self, payment: &VerifiedPayment) -> ScreenVerdict {
        let Some(sanctions) = &self.sanctions else {
            return ScreenVerdict::Clear;
        };
        let mut payers: Vec<&str> = payment.context["payerAddresses"]
            .as_array()
            .map(|rows| rows.iter().filter_map(serde_json::Value::as_str).collect())
            .unwrap_or_default();
        if payers.is_empty()
            && let Some(payer) = payment.context["payerAddress"].as_str()
        {
            // A context written before the list existed carries only the
            // singular — screen what it names.
            payers.push(payer);
        }
        if payers.is_empty() {
            tracing::warn!(
                signature = %payment.context["signature"].as_str().unwrap_or_default(),
                "the validated transfer carried no payer; screening cannot clear it"
            );
            return ScreenVerdict::TemporarilyUnavailable;
        }
        let mut unavailable = false;
        for payer in payers {
            match sanctions.screen(payer).await {
                ScreenVerdict::Flagged {
                    source,
                    reason,
                    address: _,
                } => {
                    // The hit address is the payer just screened — the
                    // sub-screen names its own `address`, but the walker's
                    // `payer` is authoritative for which of the debited
                    // parties flagged (issue #1204).
                    return ScreenVerdict::Flagged {
                        source,
                        reason,
                        address: payer.to_owned(),
                    };
                }
                ScreenVerdict::TemporarilyUnavailable => unavailable = true,
                ScreenVerdict::Clear => {}
            }
        }
        if unavailable {
            return ScreenVerdict::TemporarilyUnavailable;
        }
        ScreenVerdict::Clear
    }

    /// Whether a sanctions screen is configured at all — the refund-approve
    /// path reads it to decide whether its `Clear` verdict is a real screen
    /// result it should bind and record, or the no-op default of a deployment
    /// that never enabled `OXSUM_SOLANA_SANCTIONS_*` and so carries no
    /// `addressScreening` record (issue #1184).
    pub fn has_sanctions_screen(&self) -> bool {
        self.sanctions.is_some()
    }

    /// Screens one bare address — the refund-approve path's check on the
    /// customer-supplied `refundAddress` (issue #1184). The same opt-in gate
    /// as `screen_payer`: no configured screen answers `Clear`, so a
    /// deployment that never enabled `OXSUM_SOLANA_SANCTIONS_*` approves
    /// exactly as before.
    pub async fn screen_address(&self, address: &str) -> ScreenVerdict {
        let Some(sanctions) = &self.sanctions else {
            return ScreenVerdict::Clear;
        };
        sanctions.screen(address).await
    }
}

impl RailVerifier for SolanaRailVerifier {
    /// Verifies a presented intent `payload` — the deposit's `reference`
    /// address — by finding the transaction that references it and proving it
    /// pays the intent's terms. `None` when no matching transfer has landed
    /// yet, or when the located transaction does not honor the intent (wrong
    /// recipient, underpayment, wrong mint, missing marker): every refusal is
    /// indistinguishable at the seam, as the `RailVerifier` contract requires.
    fn verify<'a>(
        &'a self,
        payload: &'a [u8],
        amount_minor: Option<i64>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<VerifiedPayment>> + Send + 'a>>
    {
        Box::pin(async move {
            // The generic seam verifies under the deployment's live default
            // asset — the credit path overrides with the intent's locked meta
            // via `verify_locked` so a pending deposit can never be
            // retro-priced or re-targeted to another mint. `Some` keeps the
            // contract's honoring-only meaning: a located but short transfer
            // is a `Short` verdict upstream, and the seam reports it the same
            // `None` "not honored" as an absent payment.
            let default = self.terms.terms_for_asset(None)?;
            let pay_to = self.terms.pay_to.clone();
            match self
                .verify_with(payload, amount_minor, &pay_to, &default)
                .await
            {
                SolanaVerification::Honoring(payment) => Some(payment),
                // A `Short` located transfer, a provably-unpaid marker and a
                // deferred (unconfirmable) walk all read the same `None` at
                // the seam — the `RailVerifier` contract gives the caller no
                // way to tell them apart, and none of them honors.
                SolanaVerification::Short(_)
                | SolanaVerification::Unpaid
                | SolanaVerification::Deferred => None,
            }
        })
    }

    /// The chain already settled the transfer by the time `verify` finds it,
    /// so `settle` only confirms the signature `verify` recorded — there is
    /// nothing left to move. The `RailSettlement` carries it for the
    /// `facilitator_tx_hash` column, matching the x402 rail's shape.
    fn settle<'a>(
        &'a self,
        payment: &'a VerifiedPayment,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<RailSettlement, SettleRefusal>> + Send + 'a>,
    > {
        Box::pin(async move {
            Ok(RailSettlement {
                tx_hash: payment.context["signature"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            })
        })
    }
}
