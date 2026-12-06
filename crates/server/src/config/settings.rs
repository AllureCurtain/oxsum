//! Settings for config.

use super::types::{Branding, Gateway, RateLimitBackend, Signup, WitnessKey, WitnessServe};
use super::{evm, policy, providers, rails, solana, types, witness};

use crate::airwallex::Airwallex;
use crate::antibot::Turnstile;
use crate::hyperswitch::Hyperswitch;
use crate::mail::Mailer;
use crate::oauth::GitHub;
use crate::oidc::OidcProvider;
use crate::stripe::Stripe;
use oxsum_core::{DEFAULT_HOLD_TIMEOUT, SecretKey};
use std::sync::Arc;
use std::time::Duration;

/// Deployment configuration, passed to [`crate::app`].
///
/// The gateway part is the *bootstrap* channel: channels and their prices are rows in oxsum's own
/// tables (docs/decisions.md, "channels and versioned prices"), and the environment only describes
/// what a brand-new database starts with. Everything else here is process configuration: the signup
/// policy, the key that seals channel credentials, and the operator token on the admin surface.
#[derive(Debug, Clone)]
pub struct Config {
    signup: Signup,
    gateway: Option<Gateway>,
    pub(crate) gateway_ops: crate::gateway_ops::Settings,
    secret: Option<SecretKey>,
    admin_token: Option<String>,
    head_signing_seed: Option<[u8; 32]>,
    hold_timeout: Duration,
    session_cookie_secure: bool,
    signup_bonus_minor: i64,
    mailer: Option<Mailer>,
    github: Option<GitHub>,
    /// The configured OIDC providers from `OXSUM_OIDC_PROVIDERS` (issue #504):
    /// one entry per enterprise IdP the deployment federates logins to. Empty —
    /// the default — mounts no OIDC login and the `{provider}` route 404s like
    /// every unknown provider.
    oidc_providers: Vec<OidcProvider>,
    turnstile: Option<Turnstile>,
    stripe: Option<Stripe>,
    /// The Airwallex deposit rail (issue #285): the credential pair plus
    /// webhook secret when the `OXSUM_AIRWALLEX_*` set is complete, `None` —
    /// the default — when the deployment takes no Airwallex payments.
    airwallex: Option<Airwallex>,
    /// The Hyperswitch deposit rail (issue #319): the API key, the business
    /// profile's webhook hash key and the browser publishable key when the
    /// `OXSUM_HYPERSWITCH_*` set is complete, `None` — the default — when the
    /// deployment takes no switch payments.
    hyperswitch: Option<Hyperswitch>,
    merchant_bootstraps: Vec<oxsum_core::MerchantBootstrap>,
    /// The deployment's public origin, `OXSUM_PUBLIC_URL` — required by the
    /// mailer and the OAuth client, optional on its own: the device grant
    /// builds `verificationUri` from it when set (issue #156).
    public_url: Option<String>,
    /// Which `RateLimiter` backend `requestsPerMinute` counts inside,
    /// `OXSUM_RATE_LIMIT_BACKEND` (issue #498): `memory` — the default — is the
    /// in-process `SlidingWindow` a single binary needs; `postgres` counts the
    /// window in `oxsum.rate_windows` so a multi-instance deployment shares it
    /// rather than double-admitting.
    rate_limit_backend: RateLimitBackend,
    /// The retention windows the `retention` job applies, `OXSUM_RETENTION_*`.
    retention: oxsum_core::Retention,
    /// Whether `OXSUM_UPSTREAM_PRICE_SYNC` gates the `SYNC_UPSTREAM_PRICES`
    /// periodic job (issue #222). Optional and off by default, like SMTP.
    upstream_price_sync: bool,
    /// Where OTLP spans go, `OXSUM_OTLP_ENDPOINT` (issue #224). `None` — the
    /// default — keeps tracing strictly local.
    otlp_endpoint: Option<String>,
    /// The external witnesses the `witness-checkpoints` pass publishes heads
    /// to, `OXSUM_WITNESS_URLS` comma-separated (issue #231). Empty — the
    /// default — runs no anchoring: `/api/v1/log/checkpoint` serves an empty
    /// snapshot.
    witness_urls: Vec<String>,
    /// The pinned keyset for those witnesses, `OXSUM_WITNESS_KEYS` as a JSON
    /// array (issue #259): which `cosignature/v1` key a signature line under
    /// each URL must verify against. Served on `/api/v1/log/checkpoint` as
    /// `witnessKeys` so a reader can check the cosignatures itself — under the
    /// same trust choice the operator's own published key already asks for.
    /// Empty means the endpoint serves cosigned notes but no pins.
    witness_keys: Vec<WitnessKey>,
    /// The deployment's own tlog-witness, `OXSUM_WITNESS_SIGNING_KEY` plus
    /// `OXSUM_WITNESS_KEY_NAME`/`OXSUM_WITNESS_TRUST` (issue #260). `None` —
    /// the default — runs no witness and `/add-checkpoint` is 404.
    witness_serve: Option<WitnessServe>,
    /// The deployment-wide display currency default (issue #257):
    /// `OXSUM_DISPLAY_CURRENCY` plus `OXSUM_DISPLAY_RATE_PER_CREDIT` — what an
    /// organization with no override of its own renders. `None` means the
    /// deployment displays credits only.
    display_currency: Option<oxsum_core::Display>,
    /// The x402 deposit rail's verifier (issues #264, #282): the facilitator-
    /// delegated implementation when the `OXSUM_X402_FACILITATOR_*` set is
    /// complete, else the Ed25519 stand-in `OXSUM_X402_VERIFYING_KEY` pins.
    /// `None` — the default — runs no rail and `POST /api/v1/topups/x402`
    /// answers 503.
    x402: Option<Arc<dyn oxsum_core::RailVerifier>>,
    /// The Solana deposit rail's verifier (issue #1117): a `SolanaRpcClient`
    /// bound to the deployment's `OXSUM_SOLANA_*` terms, wrapped in the
    /// `SolanaRailVerifier` that answers the `RailVerifier` seam. `None` — the
    /// default — runs no rail and the solana endpoints answer 503.
    solana: Option<Arc<oxsum_core::SolanaRailVerifier>>,
    /// Direct non-custodial EVM deposit rail verifier (`crypto-evm`).
    evm: Option<Arc<oxsum_core::EvmRailVerifier>>,
    /// The shared secret the optional Helius webhook receiver verifies
    /// (issue #1150): the `authHeader` value Helius echoes in `Authorization`
    /// on every delivery. `None` — the default — mounts no receiver and
    /// `POST /api/v1/webhooks/solana` answers 404 like every unconfigured
    /// inbound webhook; polling stays the rail's only confirm path.
    solana_helius_webhook_secret: Option<String>,
    /// The provider the `upstream-bill-sync` job asks for each channel's daily
    /// billed cost (issue #283): the OpenAI Costs impl when
    /// `OXSUM_UPSTREAM_BILL_SYNC` is enabled (and `OXSUM_SECRET_KEY` present to
    /// open `bill_key_sealed`), a test's stub otherwise. `None` — the default —
    /// schedules no `upstream-bill-sync` pass.
    bill_provider: Option<Arc<dyn oxsum_core::UpstreamBillProvider>>,
    /// Environment defaults for public seller identity before an owner save.
    /// The accepted setup name already overrides the environment name; a
    /// stored profile overrides every default, including explicit nulls.
    branding: Branding,
    /// Whether evidence bundles export `upstreamCostMinor` on usage records,
    /// `OXSUM_EVIDENCE_UPSTREAM_COST` (issue #616). `false` — the default —
    /// redacts the platform's own supplier cost, which is internal: the
    /// bundle's `costBasis` still says how the charge was priced, and the
    /// scope block's `upstreamCostFigures` exclusion says the figure is not
    /// attested either way.
    evidence_upstream_cost: bool,
    /// Optional explicit pricing preset feed URL, `OXSUM_PRICING_PRESET_URL`.
    pricing_preset_url: Option<String>,
    /// Destination policy governing outbound fetches of `pricing_preset_url`.
    pricing_preset_policy: oxsum_core::ProviderDestinationPolicy,
    /// Optional public origin for gateway clients (`OXSUM_GATEWAY_PUBLIC_URL`).
    gateway_public_url: Option<String>,
}

impl Config {
    /// The minimal configuration: a signup policy and an optional bootstrap
    /// channel, with every optional integration, rail and feature switched off
    /// and the built-in defaults in place.
    #[must_use]
    pub fn new(signup: Signup, gateway: Option<Gateway>) -> Self {
        Self {
            signup,
            gateway,
            secret: None,
            admin_token: None,
            head_signing_seed: None,
            hold_timeout: DEFAULT_HOLD_TIMEOUT,
            session_cookie_secure: false,
            signup_bonus_minor: 0,
            mailer: None,
            github: None,
            oidc_providers: Vec::new(),
            turnstile: None,
            stripe: None,
            airwallex: None,
            hyperswitch: None,
            merchant_bootstraps: Vec::new(),
            public_url: None,
            gateway_ops: crate::gateway_ops::Settings::default(),
            rate_limit_backend: RateLimitBackend::default(),
            retention: oxsum_core::Retention::default(),
            upstream_price_sync: false,
            otlp_endpoint: None,
            witness_urls: Vec::new(),
            witness_keys: Vec::new(),
            witness_serve: None,
            display_currency: None,
            x402: None,
            solana: None,
            evm: None,
            solana_helius_webhook_secret: None,
            bill_provider: None,
            branding: Branding::default(),
            evidence_upstream_cost: false,
            pricing_preset_url: None,
            pricing_preset_policy: oxsum_core::ProviderDestinationPolicy::default(),
            gateway_public_url: None,
        }
    }

    /// Configure the private Agentgateway metrics endpoint used by operator health reads.
    pub fn with_gateway_stats(mut self, address: std::net::SocketAddr) -> Result<Self, String> {
        if !address.ip().is_loopback() || address.port() == 0 {
            return Err("gateway stats must be loopback".into());
        }
        self.gateway_ops.stats = Some(address);
        Ok(self)
    }

    /// Sets the anti-bot check. Tests use this; the server reads
    /// `OXSUM_TURNSTILE_SITE_KEY` and `OXSUM_TURNSTILE_SECRET_KEY` together —
    /// a lone key is a startup error, because a half-configured check only
    /// fails inside a registration.
    #[must_use]
    pub fn with_turnstile(mut self, turnstile: Turnstile) -> Self {
        self.turnstile = Some(turnstile);
        self
    }

    /// Sets the GitHub OAuth client. Tests use this; the server reads
    /// `OXSUM_GITHUB_CLIENT_ID`, `OXSUM_GITHUB_CLIENT_SECRET` and
    /// `OXSUM_PUBLIC_URL` together — a subset is a startup error, because a
    /// half-configured provider only fails inside a callback.
    #[must_use]
    pub fn with_github(mut self, github: GitHub) -> Self {
        self.github = Some(github);
        self
    }

    /// Sets the mailer. Tests use this; the server reads `OXSUM_SMTP_URL`,
    /// `OXSUM_MAIL_FROM` together, requiring `OXSUM_PUBLIC_URL` when enabled.
    /// The public origin alone does not enable outbound mail.
    #[must_use]
    pub fn with_mailer(mut self, mailer: Mailer) -> Self {
        self.mailer = Some(mailer);
        self
    }

    /// Sets the key that seals upstream credentials. Required as soon as a channel exists.
    #[must_use]
    pub fn with_secret(mut self, secret: SecretKey) -> Self {
        self.secret = Some(secret);
        self
    }

    /// Sets the rate-limit backend. Tests use this; the server reads
    /// `OXSUM_RATE_LIMIT_BACKEND` (issue #498).
    #[must_use]
    pub fn with_rate_limit_backend(mut self, backend: RateLimitBackend) -> Self {
        self.rate_limit_backend = backend;
        self
    }

    /// Sets the operator token that opens `/api/v1/admin`.
    #[must_use]
    pub fn with_admin_token(mut self, token: &str) -> Self {
        self.admin_token = Some(token.to_owned());
        self
    }

    /// Sets the seed the operator signs tree heads with. Tests use this; the server reads
    /// `OXSUM_HEAD_SIGNING_KEY`.
    #[must_use]
    pub fn with_head_signing_seed(mut self, seed: [u8; 32]) -> Self {
        self.head_signing_seed = Some(seed);
        self
    }

    /// Sets the signup bonus, in minor units. Tests use this; the server reads
    /// `OXSUM_SIGNUP_BONUS_MINOR`.
    #[must_use]
    pub fn with_signup_bonus(mut self, minor: i64) -> Self {
        self.signup_bonus_minor = minor;
        self
    }

    /// Sets whether the session cookie carries the `Secure` attribute. Tests use this; the
    /// server reads `OXSUM_SESSION_COOKIE_SECURE`.
    #[must_use]
    pub fn with_session_cookie_secure(mut self, secure: bool) -> Self {
        self.session_cookie_secure = secure;
        self
    }

    /// Reads the configuration from the environment.
    ///
    /// # Errors
    ///
    /// Returns a message naming the variable when a value is present but unusable; the
    /// server refuses to start rather than guess.
    pub fn from_env() -> Result<Self, String> {
        let signup = match std::env::var("OXSUM_SIGNUP") {
            Ok(raw) => Signup::parse(&raw)?,
            Err(_) => Signup::Invite,
        };
        let secret = types::var("OXSUM_SECRET_KEY")
            .map(|raw| SecretKey::parse(&raw))
            .transpose()?;
        let admin_token = types::var("OXSUM_ADMIN_TOKEN")
            .map(witness::admin_token_of)
            .transpose()?;
        let head_signing_seed = types::var("OXSUM_HEAD_SIGNING_KEY")
            .map(witness::head_signing_seed_of)
            .transpose()?;
        let hold_timeout = types::var("OXSUM_HOLD_TIMEOUT")
            .map(policy::hold_timeout_of)
            .transpose()?
            .unwrap_or(DEFAULT_HOLD_TIMEOUT);
        let session_cookie_secure = types::var("OXSUM_SESSION_COOKIE_SECURE")
            .map(witness::session_cookie_secure_of)
            .transpose()?
            .unwrap_or(false);
        let signup_bonus_minor = types::var("OXSUM_SIGNUP_BONUS_MINOR")
            .map(policy::signup_bonus_of)
            .transpose()?
            .unwrap_or(0);
        let mailer = providers::mailer_of()?;
        // Optional on its own: the mailer and the OAuth clients each require it,
        // and the device grant only prefers it for a stable `verificationUri`.
        let public_url = types::var("OXSUM_PUBLIC_URL");
        let github = providers::github_of()?;
        let oidc_providers = providers::oidc_providers_of(public_url.as_deref())?;
        let turnstile = rails::turnstile_of()?;
        let stripe = providers::stripe_of()?;
        let airwallex = providers::airwallex_of()?;
        let hyperswitch = providers::hyperswitch_of()?;
        let merchant_env = rails::merchant_env_configs_of()?;
        let merchant_bootstraps = rails::merchant_bootstraps_of(
            stripe.as_ref(),
            airwallex.as_ref(),
            hyperswitch.as_ref(),
            &merchant_env,
        )?;
        let rate_limit_backend = policy::rate_limit_backend_of()?;
        let retention = oxsum_core::Retention {
            provider_raw_days: policy::retention_days("OXSUM_RETENTION_PROVIDER_RAW_DAYS")?
                .unwrap_or(7),
            deliveries_days: policy::retention_days("OXSUM_RETENTION_DELIVERIES_DAYS")?
                .unwrap_or(30),
            jobs_days: policy::retention_days("OXSUM_RETENTION_JOBS_DAYS")?.unwrap_or(90),
            request_log_days: policy::retention_days("OXSUM_RETENTION_REQUEST_LOG_DAYS")?
                .unwrap_or(30),
        };
        let upstream_price_sync = types::var("OXSUM_UPSTREAM_PRICE_SYNC")
            .map(policy::upstream_price_sync_of)
            .transpose()?
            .unwrap_or(false);
        let witness_urls = witness::witness_urls_of()?;
        let witness_keys = witness::witness_keys_of(&witness_urls)?;
        let witness_serve = witness::witness_serve_of()?;
        // Trailing slashes come off: the exporter appends `/v1/traces`, and a
        // doubled slash is only a cosmetic wrong.
        let otlp_endpoint =
            types::var("OXSUM_OTLP_ENDPOINT").map(|v| v.trim_end_matches('/').to_owned());
        let display_currency = policy::display_currency_of()?;
        // Parsed before `secret` moves into the struct — it only reads the
        // env flag and the sealing key's presence, not the struct itself.
        let bill_provider = policy::bill_provider_of(secret.as_ref())?;
        let x402 = providers::x402_of()?;
        let solana = solana::solana_of()?;
        let evm = evm::evm_of()?;
        // The optional Helius webhook receiver (issue #1150): a shared secret
        // is only meaningful beside a configured rail — set without the rail it
        // warns and mounts nothing, because polling is the default and the push
        // path is purely additive acceleration, never the only confirm.
        let solana_helius_webhook_secret =
            solana::solana_helius_webhook_secret_of(solana.is_some())?;
        // Operator-intent cross-checks (issue #619): `OXSUM_RAILS` declares the
        // deposit rails the operator means to run and `OXSUM_CUSTOMER_SELF_REGISTER`
        // the registration shape — both validated against what the rest of the
        // environment actually configured, so a contradictory .env fails the
        // boot here with the named variable instead of inside a request.
        rails::rails_intent_of(
            types::var("OXSUM_RAILS").as_deref(),
            stripe.as_ref(),
            airwallex.as_ref(),
            hyperswitch.as_ref(),
            x402.as_ref(),
            solana.as_ref(),
            evm.as_ref(),
            &merchant_env,
        )?;
        rails::self_register_intent_of(
            types::var("OXSUM_CUSTOMER_SELF_REGISTER").as_deref(),
            mailer.as_ref(),
        )?;
        Ok(Self {
            signup,
            gateway: Gateway::from_env()?,
            gateway_ops: crate::gateway_ops::Settings::from_env()?,
            secret,
            admin_token,
            head_signing_seed,
            hold_timeout,
            session_cookie_secure,
            signup_bonus_minor,
            mailer,
            github,
            oidc_providers,
            turnstile,
            stripe,
            airwallex,
            hyperswitch,
            merchant_bootstraps,
            public_url,
            rate_limit_backend,
            retention,
            upstream_price_sync,
            otlp_endpoint,
            witness_urls,
            witness_keys,
            witness_serve,
            display_currency,
            x402,
            solana,
            evm,
            solana_helius_webhook_secret,
            bill_provider,
            branding: policy::branding_of()?,
            evidence_upstream_cost: policy::evidence_upstream_cost_of()?,
            pricing_preset_url: policy::pricing_preset_url_of()?,
            pricing_preset_policy: oxsum_core::ProviderDestinationPolicy::default(),
            gateway_public_url: policy::gateway_public_url_of()?,
        })
    }

    #[must_use]
    /// Legacy parsed value for configuration compatibility. Business policy controls signup.
    pub fn signup(&self) -> Signup {
        self.signup
    }

    /// The bootstrap channel, or `None` when the environment describes none.
    #[must_use]
    pub(crate) fn bootstrap(&self) -> Option<&Gateway> {
        self.gateway.as_ref()
    }

    /// The key that opens sealed channel credentials, or `None` when none is configured — in which
    /// case this deployment can hold no channels at all ([`crate::app`] enforces that).
    #[must_use]
    pub fn secret(&self) -> Option<&SecretKey> {
        self.secret.as_ref()
    }

    /// Which `RateLimiter` backend `requestsPerMinute` counts inside,
    /// `OXSUM_RATE_LIMIT_BACKEND` — `memory` (the default) or `postgres`
    /// (issue #498).
    #[must_use]
    pub(crate) fn rate_limit_backend(&self) -> RateLimitBackend {
        self.rate_limit_backend
    }

    /// The mailer, or `None` when the deployment sends no email: every email
    /// surface then behaves as documented — registration sends nothing, forgot
    /// is indistinguishable, and `verify/request` alone reports the absence.
    #[must_use]
    pub fn mailer(&self) -> Option<&Mailer> {
        self.mailer.as_ref()
    }

    /// The GitHub OAuth client, or `None` when the provider pair is not
    /// configured — in which case the start endpoint answers 404 and the
    /// callback redirects home, and the login page draws no GitHub button.
    #[must_use]
    pub fn github(&self) -> Option<&GitHub> {
        self.github.as_ref()
    }

    /// The configured OIDC providers, `OXSUM_OIDC_PROVIDERS` (issue #504): one
    /// per IdP the deployment federates logins to. Empty — the default — mounts
    /// no OIDC login; the login page draws no buttons and the `{provider}`
    /// routes 404 like every unknown provider.
    #[must_use]
    pub fn oidc_providers(&self) -> &[OidcProvider] {
        &self.oidc_providers
    }

    /// One configured provider by its `oidc:{name}` route name, or `None`.
    #[must_use]
    pub fn oidc_provider(&self, route_name: &str) -> Option<&OidcProvider> {
        self.oidc_providers
            .iter()
            .find(|p| crate::oidc::provider_name(p.name()) == route_name)
    }

    /// For tests: a provider list in place of the environment's.
    #[must_use]
    pub fn with_oidc_providers(mut self, providers: Vec<OidcProvider>) -> Self {
        self.oidc_providers = providers;
        self
    }

    /// The anti-bot check, or `None` when the pair is not configured — the
    /// two registration surfaces then run unchecked, exactly as before the
    /// check existed.
    #[must_use]
    pub fn turnstile(&self) -> Option<&Turnstile> {
        self.turnstile.as_ref()
    }

    /// Explicit default-business merchant bootstrap, never populated from a
    /// webhook body or a client payment request.
    pub fn merchant_bootstraps(&self) -> &[oxsum_core::MerchantBootstrap] {
        &self.merchant_bootstraps
    }
    /// Adds one explicit merchant bootstrap for a payment rail: its merchant
    /// account id, mode and destination policy. An operator-supplied bootstrap,
    /// never populated from a webhook body or a client payment request.
    #[must_use]
    pub fn with_merchant_bootstrap(mut self, input: oxsum_core::MerchantBootstrap) -> Self {
        self.merchant_bootstraps.push(input);
        self
    }

    /// The Stripe rail, or `None` when `OXSUM_STRIPE_SECRET_KEY` and
    /// `OXSUM_STRIPE_WEBHOOK_SECRET` are not both set — in which case
    /// `POST /api/v1/topups/stripe` answers 503 and `POST
    /// /api/v1/webhooks/stripe` answers 404.
    #[must_use]
    pub fn stripe(&self) -> Option<&Stripe> {
        self.stripe.as_ref()
    }

    /// Sets the Stripe rail. Tests use this; the server reads
    /// `OXSUM_STRIPE_SECRET_KEY`, `OXSUM_STRIPE_WEBHOOK_SECRET` and
    /// `OXSUM_PUBLIC_URL` together — a subset is a startup error.
    #[must_use]
    pub fn with_stripe(mut self, stripe: Stripe) -> Self {
        self.stripe = Some(stripe);
        self
    }

    /// The Airwallex rail, or `None` when `OXSUM_AIRWALLEX_CLIENT_ID`,
    /// `OXSUM_AIRWALLEX_API_KEY`, `OXSUM_AIRWALLEX_WEBHOOK_SECRET` and
    /// `OXSUM_PUBLIC_URL` are not all set — in which case
    /// `POST /api/v1/topups/airwallex` answers 503 and
    /// `POST /api/v1/webhooks/airwallex` answers 404.
    #[must_use]
    pub fn airwallex(&self) -> Option<&Airwallex> {
        self.airwallex.as_ref()
    }

    /// Sets the Airwallex rail. Tests use this; the server reads the
    /// `OXSUM_AIRWALLEX_*` set plus `OXSUM_PUBLIC_URL` together — a subset is
    /// a startup error.
    #[must_use]
    pub fn with_airwallex(mut self, airwallex: Airwallex) -> Self {
        self.airwallex = Some(airwallex);
        self
    }

    /// The Hyperswitch rail, or `None` when `OXSUM_HYPERSWITCH_API_KEY`,
    /// `OXSUM_HYPERSWITCH_WEBHOOK_SECRET`, `OXSUM_HYPERSWITCH_PUBLISHABLE_KEY`
    /// and `OXSUM_PUBLIC_URL` are not all set — in which case
    /// `POST /api/v1/topups/hyperswitch` answers 503 and
    /// `POST /api/v1/webhooks/hyperswitch` answers 404.
    #[must_use]
    pub fn hyperswitch(&self) -> Option<&Hyperswitch> {
        self.hyperswitch.as_ref()
    }

    /// Sets the Hyperswitch rail. Tests use this; the server reads the
    /// `OXSUM_HYPERSWITCH_*` set plus `OXSUM_PUBLIC_URL` together — a subset is
    /// a startup error.
    #[must_use]
    pub fn with_hyperswitch(mut self, hyperswitch: Hyperswitch) -> Self {
        self.hyperswitch = Some(hyperswitch);
        self
    }

    /// The x402 deposit rail's verifier, or `None` when neither the
    /// facilitator set nor `OXSUM_X402_VERIFYING_KEY` is configured — in which
    /// case `POST /api/v1/topups/x402` answers 503. Returned behind the
    /// [`RailVerifier`][oxsum_core::RailVerifier] trait: the rail's seam, so a
    /// real crypto verifier drops in without touching the handler.
    #[must_use]
    pub fn x402(&self) -> Option<&dyn oxsum_core::RailVerifier> {
        self.x402
            .as_ref()
            .map(|v| v.as_ref() as &dyn oxsum_core::RailVerifier)
    }

    /// Sets the x402 rail's verifier. Tests use this; the server reads the
    /// `OXSUM_X402_*` environment.
    #[must_use]
    pub fn with_x402(mut self, verifier: impl oxsum_core::RailVerifier + 'static) -> Self {
        self.x402 = Some(Arc::new(verifier));
        self
    }

    /// The Solana deposit rail's verifier (issue #1117), or `None` when the
    /// `OXSUM_SOLANA_*` set is not complete — in which case the solana top-up
    /// endpoints answer 503. The returned verifier is the `RailVerifier` seam
    /// *and* the deployment's terms (`SolanaRailVerifier::terms`) the intent
    /// route writes into `meta`.
    #[must_use]
    pub fn solana(&self) -> Option<&oxsum_core::SolanaRailVerifier> {
        self.solana.as_ref().map(|v| v.as_ref())
    }

    /// Mutable access to the solana verifier for the boot's mint audit
    /// (issue #1140): `verify_mints` fills each whitelisted mint's on-chain
    /// decimals into the terms before the config is shared with the router
    /// and the jobs worker. `None` when the rail is absent or the `Arc` is
    /// already shared — which cannot happen at boot, where nothing else
    /// holds it yet.
    pub fn solana_for_boot_audit(&mut self) -> Option<&mut oxsum_core::SolanaRailVerifier> {
        self.solana.as_mut().and_then(Arc::get_mut)
    }

    /// Sets the Solana rail's verifier. Tests use this; the server reads the
    /// `OXSUM_SOLANA_*` environment.
    #[must_use]
    pub fn with_solana(mut self, verifier: oxsum_core::SolanaRailVerifier) -> Self {
        self.solana = Some(Arc::new(verifier));
        self
    }

    /// Direct non-custodial EVM deposit rail verifier (`crypto-evm`).
    #[must_use]
    pub fn evm(&self) -> Option<&Arc<oxsum_core::EvmRailVerifier>> {
        self.evm.as_ref()
    }

    /// Sets the direct EVM deposit rail verifier. Tests use this; the server
    /// reads the `OXSUM_EVM_*` environment.
    #[must_use]
    pub fn with_evm(mut self, verifier: oxsum_core::EvmRailVerifier) -> Self {
        self.evm = Some(Arc::new(verifier));
        self
    }

    /// The shared secret the Helius webhook receiver verifies (issue #1150),
    /// or `None` when `OXSUM_SOLANA_HELIUS_WEBHOOK_SECRET` is unset — in which
    /// case `POST /api/v1/webhooks/solana` answers 404 like every unconfigured
    /// inbound webhook.
    #[must_use]
    pub fn solana_helius_webhook_secret(&self) -> Option<&str> {
        self.solana_helius_webhook_secret.as_deref()
    }

    /// Sets the Helius webhook receiver's shared secret. Tests use this; the
    /// server reads `OXSUM_SOLANA_HELIUS_WEBHOOK_SECRET`.
    #[must_use]
    pub fn with_solana_helius_webhook_secret(mut self, secret: impl Into<String>) -> Self {
        self.solana_helius_webhook_secret = Some(secret.into());
        self
    }

    /// `OXSUM_PUBLIC_URL` when set — the origin outward-facing links are built
    /// from. `None` is legal: the device grant's `verificationUri` falls back
    /// to the relative `/device`.
    #[must_use]
    pub fn public_url(&self) -> Option<&str> {
        self.public_url.as_deref()
    }

    /// The retention windows the `retention` job applies.
    #[must_use]
    pub fn retention(&self) -> oxsum_core::Retention {
        self.retention
    }

    /// Sets the retention windows. Tests use this; the server reads
    /// `OXSUM_RETENTION_PROVIDER_RAW_DAYS`, `OXSUM_RETENTION_DELIVERIES_DAYS`,
    /// `OXSUM_RETENTION_JOBS_DAYS` and `OXSUM_RETENTION_REQUEST_LOG_DAYS`.
    #[must_use]
    pub fn with_retention(mut self, retention: oxsum_core::Retention) -> Self {
        self.retention = retention;
        self
    }

    /// Whether the `SYNC_UPSTREAM_PRICES` periodic job runs (issue #222).
    /// `false` is the default: a deployment opts in with
    /// `OXSUM_UPSTREAM_PRICE_SYNC`, and even then the job only probes when a
    /// channel credential can be unsealed — which needs `OXSUM_SECRET_KEY`.
    #[must_use]
    pub fn upstream_price_sync(&self) -> bool {
        self.upstream_price_sync
    }

    /// The provider the `upstream-bill-sync` job reconciles through (issue
    /// #283), or `None` when `OXSUM_UPSTREAM_BILL_SYNC` is off — the job is
    /// only scheduled when `Some`.
    #[must_use]
    pub fn bill_provider(&self) -> Option<&Arc<dyn oxsum_core::UpstreamBillProvider>> {
        self.bill_provider.as_ref()
    }

    /// The witness endpoints `OXSUM_WITNESS_URLS` configured (issue #231):
    /// the pass publishes each organization's signed head here; empty means
    /// no anchoring runs.
    #[must_use]
    pub fn witness_urls(&self) -> &[String] {
        &self.witness_urls
    }

    /// The pinned witness keyset `OXSUM_WITNESS_KEYS` configured (issue #259):
    /// served on `/api/v1/log/checkpoint` as `witnessKeys` so a reader can
    /// verify each cosignature line itself. Empty means the endpoint serves
    /// the cosigned notes with no pins — the notes are still verifiable
    /// against a pinset the reader configured itself.
    #[must_use]
    pub fn witness_keys(&self) -> &[WitnessKey] {
        &self.witness_keys
    }

    /// The display unit an organization with no override of its own renders
    /// (issue #257): the org's stored `display_currency` pair when set, else
    /// the deployment's `OXSUM_DISPLAY_*` default, else `None` — credits only.
    /// Returns the owned [`std::fmt::Display`]; the conversion is a cheap struct, so a
    /// per-request rebuild beats a borrowed cache an org override would
    /// invalidate anyway.
    #[must_use]
    pub fn display_for(
        &self,
        organization: &oxsum_core::Organization,
    ) -> Option<oxsum_core::Display> {
        self.display_for_pair(organization.display_currency.as_ref())
    }

    /// The same resolution off the raw stored pair — for callers holding an
    /// `AdminOrganization` rather than the org-facing `Organization` (the admin
    /// statement export renders the organization's own unit, not the
    /// deployment's default).
    #[must_use]
    pub fn display_for_pair(
        &self,
        stored: Option<&oxsum_core::DisplayCurrency>,
    ) -> Option<oxsum_core::Display> {
        stored
            .and_then(|currency| {
                oxsum_core::display_currency(
                    Some(&currency.code),
                    Some(&currency.rate_per_credit),
                    currency.decimals,
                )
                .ok()
                .flatten()
            })
            .or_else(|| self.display_currency.clone())
    }

    /// Sets the witness URL list. Tests use this; the server reads
    /// `OXSUM_WITNESS_URLS`.
    #[must_use]
    pub fn with_witness_urls(mut self, urls: Vec<String>) -> Self {
        self.witness_urls = urls;
        self
    }

    /// Sets the pinned witness keyset. Tests use this; the server reads
    /// `OXSUM_WITNESS_KEYS`.
    #[must_use]
    pub fn with_witness_keys(mut self, keys: Vec<WitnessKey>) -> Self {
        self.witness_keys = keys;
        self
    }

    /// The deployment's own tlog-witness, or `None` when
    /// `OXSUM_WITNESS_SIGNING_KEY` is unset — in which case `/add-checkpoint`
    /// answers 404 like any path the server does not serve (issue #260).
    #[must_use]
    pub fn witness_serve(&self) -> Option<&WitnessServe> {
        self.witness_serve.as_ref()
    }

    /// Sets the witness-serve config. Tests use this; the server reads
    /// `OXSUM_WITNESS_SIGNING_KEY`/`OXSUM_WITNESS_KEY_NAME`/`OXSUM_WITNESS_TRUST`.
    #[must_use]
    pub fn with_witness_serve(mut self, serve: WitnessServe) -> Self {
        self.witness_serve = Some(serve);
        self
    }

    /// Sets the upstream price-sync gate. Tests use this; the server reads
    /// `OXSUM_UPSTREAM_PRICE_SYNC`.
    #[must_use]
    pub fn with_upstream_price_sync(mut self, enabled: bool) -> Self {
        self.upstream_price_sync = enabled;
        self
    }

    /// Mounts a bill provider — a test's scripted stub. Production reads it
    /// through `OXSUM_UPSTREAM_BILL_SYNC` + `OXSUM_SECRET_KEY`; a test hands
    /// the impl directly and needs no env.
    #[must_use]
    pub fn with_bill_provider(
        mut self,
        provider: impl oxsum_core::UpstreamBillProvider + 'static,
    ) -> Self {
        self.bill_provider = Some(Arc::new(provider));
        self
    }

    /// Whether evidence bundles export `upstreamCostMinor` on usage records
    /// (issue #616). `false` — the default — redacts the platform's supplier
    /// cost: it is internal, and the bundle's `costBasis` plus the scope
    /// block's `upstreamCostFigures` exclusion say what is and is not attested
    /// without it. A deployment opts in with `OXSUM_EVIDENCE_UPSTREAM_COST`.
    #[must_use]
    pub fn evidence_upstream_cost(&self) -> bool {
        self.evidence_upstream_cost
    }

    /// Sets the upstream-cost export flag. Tests use this; the server reads
    /// `OXSUM_EVIDENCE_UPSTREAM_COST`.
    #[must_use]
    pub fn with_evidence_upstream_cost(mut self, enabled: bool) -> Self {
        self.evidence_upstream_cost = enabled;
        self
    }

    /// `OXSUM_OTLP_ENDPOINT` when set — the collector base URL trace export
    /// points at (issue #224). `None` keeps the subscriber fmt-only.
    #[must_use]
    pub fn otlp_endpoint(&self) -> Option<&str> {
        self.otlp_endpoint.as_deref()
    }

    /// Unsaved seller identity defaults. Public reads resolve the stored profile
    /// first; environment values never overwrite an explicitly saved profile.
    #[must_use]
    pub fn branding(&self) -> &Branding {
        &self.branding
    }

    /// Sets the seller branding. Tests use this; the server reads
    /// `OXSUM_BUSINESS_NAME`, `OXSUM_BRAND_LOGO_URL` and
    /// `OXSUM_BRAND_ACCENT_COLOR`.
    #[must_use]
    pub fn with_branding(mut self, branding: Branding) -> Self {
        self.branding = branding;
        self
    }

    /// Sets the public origin. Tests use this; the server reads
    /// `OXSUM_PUBLIC_URL`.
    #[must_use]
    pub fn with_public_url(mut self, url: &str) -> Self {
        self.public_url = Some(url.to_owned());
        self
    }

    /// The operator token, or `None` when the admin surface is closed.
    #[must_use]
    pub(crate) fn admin_token(&self) -> Option<&str> {
        self.admin_token.as_deref()
    }

    /// The seed the operator signs tree heads with, or `None` when the deployment did not
    /// configure one — in which case the `/api/v1/log` endpoints answer 503.
    #[must_use]
    pub fn head_signing_seed(&self) -> Option<[u8; 32]> {
        self.head_signing_seed
    }

    /// How long a hold may sit unsettled before the background sweeper releases it.
    #[must_use]
    pub fn hold_timeout(&self) -> Duration {
        self.hold_timeout
    }

    /// Whether the session cookie carries the `Secure` attribute. A deployment behind TLS
    /// must enable it; local http development needs it off.
    #[must_use]
    pub(crate) fn session_cookie_secure(&self) -> bool {
        self.session_cookie_secure
    }

    /// The signup bonus in minor units, granted to a new organization's wallet at
    /// registration — 0 (the default) credits nothing and leaves the ledger lazy.
    #[must_use]
    pub(crate) fn signup_bonus_minor(&self) -> i64 {
        self.signup_bonus_minor
    }

    /// Optional explicit pricing preset feed URL (`OXSUM_PRICING_PRESET_URL`).
    #[must_use]
    pub fn pricing_preset_url(&self) -> Option<&str> {
        self.pricing_preset_url.as_deref()
    }

    /// Network destination policy governing `pricing_preset_url` fetches.
    #[must_use]
    pub fn pricing_preset_policy(&self) -> &oxsum_core::ProviderDestinationPolicy {
        &self.pricing_preset_policy
    }

    /// Configures the pricing preset feed URL and destination policy for tests.
    #[must_use]
    pub fn with_pricing_preset_url(
        mut self,
        url: &str,
        policy: oxsum_core::ProviderDestinationPolicy,
    ) -> Self {
        self.pricing_preset_url = Some(url.to_owned());
        self.pricing_preset_policy = policy;
        self
    }

    /// Optional public origin advertised by `GET /api/v1/gateway/connect-info`
    /// (`OXSUM_GATEWAY_PUBLIC_URL`), falling back to `OXSUM_PUBLIC_URL` when unset.
    #[must_use]
    pub fn gateway_public_url(&self) -> Option<&str> {
        self.gateway_public_url.as_deref()
    }

    /// Configures `OXSUM_GATEWAY_PUBLIC_URL` for tests.
    #[must_use]
    pub fn with_gateway_public_url(mut self, url: &str) -> Self {
        self.gateway_public_url = Some(url.trim_end_matches('/').to_owned());
        self
    }
}
