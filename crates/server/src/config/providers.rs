//! Providers for config.

use super::types;
use crate::airwallex::Airwallex;
use crate::hyperswitch::Hyperswitch;
use crate::mail::Mailer;
use crate::oauth::GitHub;
use crate::oidc::OidcProvider;
use crate::stripe::Stripe;
use std::sync::Arc;

/// Parses the mailer trio: `OXSUM_SMTP_URL`, `OXSUM_MAIL_FROM` and
/// `OXSUM_PUBLIC_URL`. All three or none — a subset is a startup error, because
/// a half-configured mailer only fails at send time, inside a request, where the
/// operator is not watching.
pub(super) fn mailer_of() -> Result<Option<Mailer>, String> {
    let smtp_url = types::var("OXSUM_SMTP_URL");
    let from = types::var("OXSUM_MAIL_FROM");
    let public_url = types::var("OXSUM_PUBLIC_URL");
    if smtp_url.is_none() && from.is_none() && public_url.is_none() {
        return Ok(None);
    }
    let (smtp_url, from, public_url) = match (smtp_url, from, public_url) {
        (Some(u), Some(f), Some(p)) => (u, f, p),
        _ => {
            return Err(
                "OXSUM_SMTP_URL, OXSUM_MAIL_FROM and OXSUM_PUBLIC_URL are set together, \
                 or none of them"
                    .into(),
            );
        }
    };
    Mailer::try_new(&smtp_url, &from, &public_url).map(Some)
}

/// Parses the GitHub OAuth configuration: `OXSUM_GITHUB_CLIENT_ID`,
/// `OXSUM_GITHUB_CLIENT_SECRET` and `OXSUM_PUBLIC_URL` — the client pair set
/// together, and the public origin the callback URL is built from required
/// alongside, because a pair without it can only fail inside the callback.
/// `OXSUM_GITHUB_WEB_URL` and `OXSUM_GITHUB_API_URL` override the provider's
/// base URLs; nothing but a test points them anywhere else.
pub(super) fn github_of() -> Result<Option<GitHub>, String> {
    let client_id = types::var("OXSUM_GITHUB_CLIENT_ID");
    let client_secret = types::var("OXSUM_GITHUB_CLIENT_SECRET");
    if client_id.is_none() && client_secret.is_none() {
        return Ok(None);
    }
    let public_url = types::var("OXSUM_PUBLIC_URL");
    let (client_id, client_secret, public_url) = match (client_id, client_secret, public_url) {
        (Some(i), Some(s), Some(p)) => (i, s, p),
        _ => {
            return Err(
                "OXSUM_GITHUB_CLIENT_ID and OXSUM_GITHUB_CLIENT_SECRET are set together, \
                 and both require OXSUM_PUBLIC_URL"
                    .into(),
            );
        }
    };
    let web_url =
        types::var("OXSUM_GITHUB_WEB_URL").unwrap_or_else(|| "https://github.com".to_owned());
    let api_url =
        types::var("OXSUM_GITHUB_API_URL").unwrap_or_else(|| "https://api.github.com".to_owned());
    Ok(Some(GitHub::new(
        client_id,
        client_secret,
        public_url,
        web_url,
        api_url,
    )))
}

/// Parses `OXSUM_OIDC_PROVIDERS` (issue #504): a JSON array of
/// `{name, issuer, clientId, clientSecret}` — one per enterprise IdP the
/// deployment federates logins to. `OXSUM_PUBLIC_URL` is required alongside
/// (the callback URL each provider builds its redirect on); providers without
/// it can only fail inside the callback, so a set list plus a missing origin is
/// a startup error, not a login-time one. An absent list parses to `[]` — no
/// OIDC login, the `{provider}` routes 404.
pub(super) fn oidc_providers_of(public_url: Option<&str>) -> Result<Vec<OidcProvider>, String> {
    let Some(raw) = types::var("OXSUM_OIDC_PROVIDERS") else {
        return Ok(Vec::new());
    };
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ProviderEntry {
        name: String,
        issuer: String,
        client_id: String,
        client_secret: String,
    }
    let entries: Vec<ProviderEntry> = serde_json::from_str(&raw)
        .map_err(|e| format!("OXSUM_OIDC_PROVIDERS is not a JSON array of providers: {e}"))?;
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let Some(public_url) = public_url else {
        return Err(
            "OXSUM_OIDC_PROVIDERS requires OXSUM_PUBLIC_URL: the callback each provider \
             builds its redirect on"
                .into(),
        );
    };
    entries
        .into_iter()
        .map(|entry| {
            if entry.name.is_empty() || entry.name.contains(':') || entry.name.contains('/') {
                return Err(format!(
                    "OXSUM_OIDC_PROVIDERS provider name {:?} must be non-empty and hold no ':' or '/'",
                    entry.name
                ));
            }
            if entry.issuer.is_empty() || entry.client_id.is_empty() {
                return Err(format!(
                    "OXSUM_OIDC_PROVIDERS provider {:?} needs a non-empty issuer and clientId",
                    entry.name
                ));
            }
            Ok(OidcProvider::new(
                entry.name,
                entry.issuer,
                entry.client_id,
                entry.client_secret,
                public_url.to_owned(),
            ))
        })
        .collect()
}

/// Parses the Stripe pair: `OXSUM_STRIPE_SECRET_KEY` and
/// `OXSUM_STRIPE_WEBHOOK_SECRET` together or not at all — a lone key is a
/// startup error, because a half-configured rail only fails inside a request.
/// `OXSUM_PUBLIC_URL` is required alongside: checkout redirects are built on
/// it. `OXSUM_STRIPE_API_URL` overrides the API origin; nothing but a test
/// points it anywhere else.
pub(super) fn stripe_of() -> Result<Option<Stripe>, String> {
    let secret_key = types::var("OXSUM_STRIPE_SECRET_KEY");
    let webhook_secret = types::var("OXSUM_STRIPE_WEBHOOK_SECRET");
    if secret_key.is_none() && webhook_secret.is_none() {
        return Ok(None);
    }
    let public_url = types::var("OXSUM_PUBLIC_URL");
    let (Some(secret_key), Some(webhook_secret), Some(public_url)) =
        (secret_key, webhook_secret, public_url)
    else {
        return Err(
            "OXSUM_STRIPE_SECRET_KEY, OXSUM_STRIPE_WEBHOOK_SECRET and OXSUM_PUBLIC_URL \
             are set together, or none of them"
                .into(),
        );
    };
    let api_url =
        types::var("OXSUM_STRIPE_API_URL").unwrap_or_else(|| "https://api.stripe.com".to_owned());
    Ok(Some(Stripe::new(
        secret_key,
        webhook_secret,
        api_url,
        public_url,
    )))
}

/// Parses the Airwallex rail (issue #285): `OXSUM_AIRWALLEX_CLIENT_ID`,
/// `OXSUM_AIRWALLEX_API_KEY` and `OXSUM_AIRWALLEX_WEBHOOK_SECRET` together or
/// not at all — a subset is a startup error, because a half-configured rail
/// only fails inside a request. `OXSUM_PUBLIC_URL` is required alongside: the
/// intent's `return_url` is built on it. `OXSUM_AIRWALLEX_API_URL` and
/// `OXSUM_AIRWALLEX_CHECKOUT_URL` override the API and hosted-page origins;
/// nothing but a test points them anywhere else.
pub(super) fn airwallex_of() -> Result<Option<Airwallex>, String> {
    let client_id = types::var("OXSUM_AIRWALLEX_CLIENT_ID");
    let api_key = types::var("OXSUM_AIRWALLEX_API_KEY");
    let webhook_secret = types::var("OXSUM_AIRWALLEX_WEBHOOK_SECRET");
    if client_id.is_none() && api_key.is_none() && webhook_secret.is_none() {
        return Ok(None);
    }
    let public_url = types::var("OXSUM_PUBLIC_URL");
    let (Some(client_id), Some(api_key), Some(webhook_secret), Some(public_url)) =
        (client_id, api_key, webhook_secret, public_url)
    else {
        return Err("OXSUM_AIRWALLEX_CLIENT_ID, OXSUM_AIRWALLEX_API_KEY, \
             OXSUM_AIRWALLEX_WEBHOOK_SECRET and OXSUM_PUBLIC_URL are set together, \
             or none of them"
            .into());
    };
    let api_url = types::var("OXSUM_AIRWALLEX_API_URL")
        .unwrap_or_else(|| "https://api.airwallex.com".to_owned());
    let checkout_url = types::var("OXSUM_AIRWALLEX_CHECKOUT_URL")
        .unwrap_or_else(|| "https://checkout.airwallex.com".to_owned());
    // The Airwallex demo endpoint's TLS 1.3 records do not decrypt under
    // rustls (issue #374); the rail's HTTP client is capped at TLS 1.2, the
    // same transport the test exercises. A TLS-1.3-capable caller can pass
    // its own client through `Airwallex::new` if it needs one — the seam is
    // already there.
    let http = reqwest::Client::builder()
        .max_tls_version(reqwest::tls::Version::TLS_1_2)
        .build()
        .map_err(|e| format!("airwallex http client: {e}"))?;
    Ok(Some(Airwallex::new(
        client_id,
        api_key,
        webhook_secret,
        api_url,
        checkout_url,
        public_url,
        http,
    )))
}

/// Parses the Hyperswitch rail (issue #319): `OXSUM_HYPERSWITCH_API_KEY`,
/// `OXSUM_HYPERSWITCH_WEBHOOK_SECRET` and `OXSUM_HYPERSWITCH_PUBLISHABLE_KEY`
/// together or not at all — a subset is a startup error, because a
/// half-configured rail only fails inside a request. `OXSUM_PUBLIC_URL` is
/// required alongside: the payment's `return_url` is built on it.
/// `OXSUM_HYPERSWITCH_BASE_URL` overrides the switch origin (the hosted
/// sandbox by default); only a self-hosted deployment, or a test standing in a
/// stub, points it elsewhere.
pub(super) fn hyperswitch_of() -> Result<Option<Hyperswitch>, String> {
    let api_key = types::var("OXSUM_HYPERSWITCH_API_KEY");
    let webhook_secret = types::var("OXSUM_HYPERSWITCH_WEBHOOK_SECRET");
    let publishable_key = types::var("OXSUM_HYPERSWITCH_PUBLISHABLE_KEY");
    if api_key.is_none() && webhook_secret.is_none() && publishable_key.is_none() {
        return Ok(None);
    }
    let public_url = types::var("OXSUM_PUBLIC_URL");
    let (Some(api_key), Some(webhook_secret), Some(publishable_key), Some(public_url)) =
        (api_key, webhook_secret, publishable_key, public_url)
    else {
        return Err(
            "OXSUM_HYPERSWITCH_API_KEY, OXSUM_HYPERSWITCH_WEBHOOK_SECRET, \
             OXSUM_HYPERSWITCH_PUBLISHABLE_KEY and OXSUM_PUBLIC_URL are set together, \
             or none of them"
                .into(),
        );
    };
    let base_url = types::var("OXSUM_HYPERSWITCH_BASE_URL")
        .unwrap_or_else(|| "https://sandbox.hyperswitch.io".to_owned());
    // The SDK bundle origin is a different service from the API origin: the
    // hosted sandbox serves it on beta.hyperswitch.io; a self-hosted sidecar
    // on its hyperswitch-web port (issue #320).
    let sdk_url = types::var("OXSUM_HYPERSWITCH_SDK_URL")
        .unwrap_or_else(|| "https://beta.hyperswitch.io/v1".to_owned());
    Ok(Some(Hyperswitch::new(
        api_key,
        webhook_secret,
        base_url,
        publishable_key,
        public_url,
        sdk_url,
    )))
}

/// Parses the x402 rail's verifier (issues #264, #282). Two configurations:
///
/// - **The real rail**: `OXSUM_X402_FACILITATOR_URL` + `OXSUM_X402_NETWORK` +
///   `OXSUM_X402_ASSET` + `OXSUM_X402_PAY_TO` — all four or none, a subset is a
///   startup error like the Stripe trio. Delegates verify/settle to the x402-rs
///   facilitator sidecar.
/// - **The stand-in**: `OXSUM_X402_VERIFYING_KEY` alone, unchanged — a
///   test-scheme Ed25519 check for deployments and suites without a chain.
///
/// Unset both and the rail is absent — `POST /api/v1/topups/x402` answers 503.
/// A facilitator URL beside a stray subset of its set is a startup error; the
/// stand-in key is ignored when the facilitator is configured (the real rail
/// wins, never a silent fallback).
pub(super) fn x402_of() -> Result<Option<Arc<dyn oxsum_core::RailVerifier>>, String> {
    let url = types::var("OXSUM_X402_FACILITATOR_URL");
    let network = types::var("OXSUM_X402_NETWORK");
    let asset = types::var("OXSUM_X402_ASSET");
    let pay_to = types::var("OXSUM_X402_PAY_TO");
    let present = [&url, &network, &asset, &pay_to]
        .iter()
        .filter(|v| v.is_some())
        .count();
    if let (Some(url), Some(network), Some(asset), Some(pay_to)) = (url, network, asset, pay_to) {
        let verifier = oxsum_integrations::x402_facilitator::X402FacilitatorVerifier::new(
            oxsum_integrations::facilitator::Facilitator::new(url),
            reqwest::Client::new(),
            network,
            asset,
            pay_to,
        );
        return Ok(Some(Arc::new(verifier)));
    }
    if present > 0 {
        return Err(
            "OXSUM_X402_FACILITATOR_URL, OXSUM_X402_NETWORK, OXSUM_X402_ASSET and \
             OXSUM_X402_PAY_TO are set together, or none"
                .into(),
        );
    }
    let Some(key) = types::var("OXSUM_X402_VERIFYING_KEY") else {
        return Ok(None);
    };
    oxsum_core::Ed25519RailVerifier::from_hex(&key)
        .map(|v| Some(Arc::new(v) as Arc<dyn oxsum_core::RailVerifier>))
        .map_err(|error| error.to_string())
}

/// What the boot proved about where the rail's `payTo` lives — the custody
/// half of issue #1143. The server holds no spend key; this records whether
/// the receiving address was verified to be the multisig vault it should be.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum SolanaCustody {
    /// `OXSUM_SOLANA_MULTISIG_ACCOUNT` was set and `payTo` *is* the multisig's
    /// `vault index 0` PDA — the strongest statement the boot can make
    /// without on-chain introspection.
    VerifiedMultisigVault,
    /// `OXSUM_SOLANA_MULTISIG_ACCOUNT` was unset — `payTo` is unverified and
    /// is treated as a hot wallet. On a devnet-shaped endpoint that is
    /// legitimate and warns loudly; on a mainnet-shaped one it only boots
    /// behind the explicit `OXSUM_SOLANA_ALLOW_HOT_WALLET` opt-out (issue
    /// #1189).
    UnverifiedHotWallet,
}
