//! Secrets for channels.
use crate::error::WalletError;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use rand::RngExt as _;
use std::str::FromStr;

/// The longest a channel name may be; it appears in the admin URL path.
pub(super) const MAX_NAME: usize = 40;
/// The longest a model name may be.
pub(super) const MAX_MODEL: usize = 200;
/// AES-256-GCM: a 32-byte key, a 12-byte nonce, and a 16-byte tag inside the ciphertext.
pub(super) const KEY_BYTES: usize = 32;
pub(super) const NONCE_BYTES: usize = 12;
/// How much of an upstream key stays readable, so a list can recognize one. product.md,
/// "Channels and prices". `pub(crate)`: the pool's credential rows bound it the same.
pub(crate) const LAST4: usize = 4;

/// The largest routing weight a `(channel, model)` version may carry — a
/// relative preference, so the bound keeps one route from drowning every other
/// in an unrepresentable ratio.
pub const MAX_WEIGHT: i64 = 1000;

/// Serialises the one-time seeding of a channel across processes, so two servers starting against an
/// empty database do not both insert the bootstrap channel.
pub(super) const SEED_LOCK: i64 = i64::from_be_bytes(*b"oxsumchn");

/// Shared by business writes and deployment recovery. Independent of business
/// migrations so historical upgrade fixtures and bootstrap keep working.
pub(crate) async fn lock_configuration(
    connection: &mut sqlx::PgConnection,
) -> Result<(), WalletError> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(i64::from_be_bytes(*b"oxsprcfg"))
        .execute(connection)
        .await?;
    Ok(())
}

/// The key that seals upstream credentials at rest.
///
/// It is deployment configuration, not data: the database holds what this key sealed, and a
/// deployment that loses it cannot open its own channels. Losing it is therefore a hard failure at
/// startup rather than a request-time surprise (`Db::check_sealed_keys`).
#[derive(Clone)]
pub struct SecretKey([u8; KEY_BYTES]);

impl SecretKey {
    /// Reads `OXSUM_SECRET_KEY`: 32 bytes, base64.
    ///
    /// # Errors
    ///
    /// Names the variable and what is wrong with it, so a deployment that mistyped it can fix it
    /// without reading the source.
    pub fn parse(text: &str) -> Result<Self, String> {
        text.parse()
    }

    /// A key from raw bytes: what a test builds, and what a deployment that would rather generate
    /// its own can pass.
    #[must_use]
    pub fn from_bytes(bytes: [u8; KEY_BYTES]) -> Self {
        Self(bytes)
    }

    /// Seals a secret into the stored form: base64 of `nonce || ciphertext`.
    ///
    /// A fresh random nonce per value, so sealing the same credential twice produces two different
    /// records — the nonce is not a secret, but reusing one under one key is how AES-GCM breaks.
    /// `pub` because webhook signing secrets get the same protection.
    pub fn seal(&self, plaintext: &str) -> Result<String, WalletError> {
        let cipher = Aes256Gcm::new(&Key::<Aes256Gcm>::from(self.0));
        let mut nonce_bytes = [0u8; NONCE_BYTES];
        rand::rng().fill(&mut nonce_bytes);
        let nonce = Nonce::from(nonce_bytes);
        let sealed = cipher.encrypt(&nonce, plaintext.as_bytes()).map_err(|_| {
            WalletError::Misconfigured("sealing an upstream credential failed".into())
        })?;
        let mut record = nonce_bytes.to_vec();
        record.extend_from_slice(&sealed);
        Ok(BASE64.encode(record))
    }

    /// Keyed request fingerprint for replay, without retaining secret plaintext.
    pub(crate) fn request_fingerprint(&self, request: &[u8]) -> Result<String, WalletError> {
        use hmac::{Hmac, KeyInit as HmacKeyInit, Mac};
        use sha2::Sha256;
        let mut mac = <Hmac<Sha256> as HmacKeyInit>::new_from_slice(&self.0)
            .map_err(|_| WalletError::Misconfigured("invalid fingerprint key".into()))?;
        mac.update(b"oxsum/provider-configuration/v1\0");
        mac.update(request);
        Ok(BASE64.encode(mac.finalize().into_bytes()))
    }

    /// Versioned keyed digest of private cache context. Only the digest is stored;
    /// the keyed construction also prevents offline guessing of private prompts.
    pub(crate) fn cache_fingerprint(&self, context: &[u8]) -> Result<String, WalletError> {
        use hmac::{Hmac, KeyInit as HmacKeyInit, Mac};
        use sha2::Sha256;
        let mut mac = <Hmac<Sha256> as HmacKeyInit>::new_from_slice(&self.0)
            .map_err(|_| WalletError::Misconfigured("invalid cache fingerprint key".into()))?;
        mac.update(b"oxsum/response-cache/v2\0");
        mac.update(context);
        Ok(format!("v2:{}", BASE64.encode(mac.finalize().into_bytes())))
    }

    /// Opens what [`seal`](Self::seal) wrote.
    ///
    /// AES-GCM authenticates as well as it encrypts, so a record sealed under another key, or
    /// changed since it was written, fails here rather than turning into a plausible wrong
    /// credential.
    pub fn open(&self, sealed: &str) -> Result<String, WalletError> {
        let record = BASE64.decode(sealed.trim()).map_err(|error| {
            WalletError::Misconfigured(format!(
                "a stored upstream credential is not base64: {error}"
            ))
        })?;
        if record.len() <= NONCE_BYTES {
            return Err(WalletError::Misconfigured(
                "a stored upstream credential is too short to hold a nonce".into(),
            ));
        }
        let (nonce_bytes, ciphertext) = record.split_at(NONCE_BYTES);
        let cipher = Aes256Gcm::new(&Key::<Aes256Gcm>::from(self.0));
        let nonce = Nonce::try_from(nonce_bytes).map_err(|_| {
            WalletError::Misconfigured(
                "a stored upstream credential has an unreadable nonce".into(),
            )
        })?;
        let opened = cipher.decrypt(&nonce, ciphertext).map_err(|_| {
            WalletError::Misconfigured(
                "a stored upstream credential does not open with OXSUM_SECRET_KEY".into(),
            )
        })?;
        String::from_utf8(opened).map_err(|_| {
            WalletError::Misconfigured("a stored upstream credential is not text".into())
        })
    }
}

impl FromStr for SecretKey {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let trimmed = text.trim();
        let bytes = BASE64
            .decode(trimmed)
            .map_err(|error| format!("OXSUM_SECRET_KEY is not base64: {error}"))?;
        let key: [u8; KEY_BYTES] = bytes.try_into().map_err(|bytes: Vec<u8>| {
            format!(
                "OXSUM_SECRET_KEY must decode to {KEY_BYTES} bytes, got {}",
                bytes.len()
            )
        })?;
        Ok(Self(key))
    }
}

impl std::fmt::Debug for SecretKey {
    /// Never the key itself, only that there is one.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretKey(…)")
    }
}
