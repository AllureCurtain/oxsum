//! Validation for channels.
use super::secrets::{MAX_MODEL, MAX_NAME};
use crate::error::WalletError;
use url::Url;

/// A channel name: what the admin URL path can carry.
pub(crate) fn channel_name(name: &str) -> Result<&str, WalletError> {
    let name = name.trim();
    if name.is_empty() || name.len() > MAX_NAME {
        return Err(WalletError::InvalidInput(format!(
            "name must be 1 to {MAX_NAME} characters"
        )));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        return Err(WalletError::InvalidInput(
            "name may use letters, digits, dashes, underscores and dots".into(),
        ));
    }
    Ok(name)
}

/// A model name, which upstream has to accept back.
pub(crate) fn model_name(model: &str) -> Result<&str, WalletError> {
    let model = model.trim();
    if model.is_empty() || model.len() > MAX_MODEL {
        return Err(WalletError::InvalidInput(format!(
            "model must be 1 to {MAX_MODEL} characters"
        )));
    }
    if model.chars().any(|c| c.is_control()) {
        return Err(WalletError::InvalidInput(
            "model may not contain control characters".into(),
        ));
    }
    Ok(model)
}

/// The channel's address, without a trailing slash: the gateway appends `/chat/completions`.
pub(crate) fn base_url_of(base_url: &str) -> Result<String, WalletError> {
    let url = Url::parse(base_url.trim())
        .map_err(|error| WalletError::InvalidInput(format!("baseUrl is not a URL: {error}")))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(WalletError::InvalidInput(format!(
            "baseUrl must be http or https, got {:?}",
            url.scheme()
        )));
    }
    if url.host_str().is_none() {
        return Err(WalletError::InvalidInput("baseUrl must name a host".into()));
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

/// The upstream credential: present, and worth sealing. `pub(crate)` because
/// the pool's credential writes validate by the same rule.
pub(crate) fn credential_text(api_key: &str) -> Result<&str, WalletError> {
    let api_key = api_key.trim();
    if api_key.is_empty() {
        return Err(WalletError::InvalidInput("apiKey must not be empty".into()));
    }
    Ok(api_key)
}

/// The last `count` characters of a secret, or all of it when it is shorter.
/// `pub(crate)`: the pool's credential rows keep the same readable tail.
pub(crate) fn last_chars(secret: &str, count: usize) -> String {
    let chars: Vec<char> = secret.chars().collect();
    let start = chars.len().saturating_sub(count);
    chars[start..].iter().collect()
}
