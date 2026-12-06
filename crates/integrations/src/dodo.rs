//! Dodo Payments Merchant-of-Record checkout creation, Standard Webhooks verification,
//! and webhook event normalization.

use base64::Engine as _;
use hmac::{KeyInit, Mac, SimpleHmac};
use oxsum_core::{
    MerchantEventKind as Kind, MerchantPaymentBinding, MerchantSigningContext,
    VerifiedMerchantEvent,
};
use reqwest::Method;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::merchant_checkout::{MerchantCheckoutError, MerchantCheckoutHandle, ReturnUrls};
use crate::merchant_events::{MerchantEventError, parse_metadata_ids, text};
use crate::provider_http::ProviderHttp;

/// Creates a Dodo Payments hosted checkout session for a pinned [`MerchantPaymentBinding`].
pub async fn create_checkout(
    context: &MerchantSigningContext,
    payment: &MerchantPaymentBinding,
    http: &ProviderHttp,
    public_url: &str,
    urls: &ReturnUrls,
) -> Result<MerchantCheckoutHandle, MerchantCheckoutError> {
    let product_id = context.version.rail_options["productId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            context.version.rail_options["defaultProductId"]
                .as_str()
                .filter(|s| !s.is_empty())
        })
        .ok_or(MerchantCheckoutError)?;
    let billing_currency = context.version.rail_options["billingCurrency"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(&payment.currency);
    let return_url = urls.resolve(public_url, payment.payment_id, "&dodo=return");

    let mut payload = json!({
        "product_cart": [{
            "product_id": product_id,
            "quantity": 1,
            "amount": payment.amount_minor,
        }],
        "billing_currency": billing_currency,
        "return_url": return_url,
        "metadata": {
            "payment_id": payment.payment_id.to_string(),
            "order_id": payment.payment_id.to_string(),
            "organization_id": payment.organization_id.to_string(),
            "merchant_id": context.merchant_id.to_string(),
            "version_id": context.version.id.to_string(),
        }
    });
    if let Some(methods) = context.version.rail_options["allowedPaymentMethods"].as_array()
        && !methods.is_empty()
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("allowed_payment_method_types".into(), json!(methods));
    }

    let response = http
        .request(
            Method::POST,
            &context.version.api_url,
            &context.version.destination_policy,
            &["checkouts"],
        )
        .await
        .map_err(|_| MerchantCheckoutError)?
        .bearer_auth(context.api_key())
        .json(&payload)
        .send()
        .await
        .map_err(|_| MerchantCheckoutError)?;
    if !response.status().is_success() {
        return Err(MerchantCheckoutError);
    }
    let result: Value = response.json().await.map_err(|_| MerchantCheckoutError)?;
    let id = text(&result["session_id"])
        .or_else(|| text(&result["id"]))
        .ok_or(MerchantCheckoutError)?;
    let checkout_url = text(&result["checkout_url"]).ok_or(MerchantCheckoutError)?;
    Ok(MerchantCheckoutHandle {
        provider_payment_id: id,
        client_secret: None,
        checkout_url: Some(checkout_url),
    })
}

/// Verifies a Standard Webhooks signature (`webhook-id`, `webhook-timestamp`,
/// `webhook-signature` with optional `whsec_` prefix and 300-second replay window).
#[must_use]
pub fn verify_standard_webhook(
    secret: &str,
    webhook_id: &str,
    webhook_timestamp: &str,
    webhook_signature: &str,
    body: &[u8],
    now: i64,
) -> bool {
    let webhook_id = webhook_id.trim();
    if webhook_id.is_empty() {
        return false;
    }
    let Ok(ts) = webhook_timestamp.trim().parse::<i64>() else {
        return false;
    };
    if ts.abs_diff(now) > 300 {
        return false;
    }
    let raw_secret = secret
        .trim()
        .strip_prefix("whsec_")
        .unwrap_or(secret.trim());
    let Ok(key_bytes) = base64::engine::general_purpose::STANDARD.decode(raw_secret) else {
        return false;
    };
    if key_bytes.is_empty() {
        return false;
    }
    let prefix = format!("{webhook_id}.{ts}.");
    webhook_signature.split_whitespace().any(|token| {
        let Some(sig_b64) = token.strip_prefix("v1,") else {
            return false;
        };
        let Ok(sig_bytes) = base64::engine::general_purpose::STANDARD.decode(sig_b64) else {
            return false;
        };
        let Ok(mut mac) = <SimpleHmac<Sha256> as KeyInit>::new_from_slice(&key_bytes) else {
            return false;
        };
        mac.update(prefix.as_bytes());
        mac.update(body);
        mac.verify_slice(&sig_bytes).is_ok()
    })
}

/// Normalizes a verified Dodo Payments webhook payload.
pub(crate) fn normalize_event(
    value: &Value,
    webhook_id: Option<&str>,
    body: &[u8],
) -> Result<(VerifiedMerchantEvent, [u8; 32]), MerchantEventError> {
    let event_id = webhook_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| text(&value["id"]))
        .or_else(|| text(&value["event_id"]))
        .ok_or(MerchantEventError::Malformed)?;
    let object = &value["data"];
    let (kind, provider_payment_id, amount_minor, currency, refund_id) =
        match value["type"].as_str() {
            Some("payment.succeeded") => (
                Kind::Succeeded,
                text(&object["checkout_session_id"])
                    .or_else(|| text(&object["payment_id"]))
                    .or_else(|| text(&object["id"])),
                object["total_amount"]
                    .as_i64()
                    .or_else(|| object["amount"].as_i64()),
                text(&object["currency"]),
                None,
            ),
            Some("payment.failed") => (
                Kind::Failed,
                text(&object["checkout_session_id"])
                    .or_else(|| text(&object["payment_id"]))
                    .or_else(|| text(&object["id"])),
                object["total_amount"]
                    .as_i64()
                    .or_else(|| object["amount"].as_i64()),
                text(&object["currency"]),
                None,
            ),
            Some("refund.succeeded") => (
                Kind::RefundSucceeded,
                text(&object["payment_id"]).or_else(|| text(&object["checkout_session_id"])),
                object["amount"].as_i64(),
                text(&object["currency"]),
                text(&object["refund_id"]).or_else(|| text(&object["id"])),
            ),
            Some("refund.failed") => (
                Kind::RefundFailed,
                text(&object["payment_id"]).or_else(|| text(&object["checkout_session_id"])),
                object["amount"].as_i64(),
                text(&object["currency"]),
                text(&object["refund_id"]).or_else(|| text(&object["id"])),
            ),
            Some("dispute.opened") => (
                Kind::Dispute,
                text(&object["payment_id"]).or_else(|| text(&object["checkout_session_id"])),
                object["amount"].as_i64(),
                text(&object["currency"]),
                text(&object["dispute_id"]).or_else(|| text(&object["id"])),
            ),
            _ => (
                Kind::Unsupported,
                text(&object["checkout_session_id"]).or_else(|| text(&object["id"])),
                None,
                None,
                None,
            ),
        };

    let (payment_id, organization_id) = parse_metadata_ids(&object["metadata"])?;
    let event = VerifiedMerchantEvent {
        event_id,
        kind,
        payment_id,
        provider_payment_id,
        organization_id,
        provider_account_id: None,
        mode: None,
        amount_minor,
        currency: currency.map(|c| c.to_ascii_uppercase()),
        refund_id,
    };
    Ok((event, Sha256::digest(body).into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_webhooks_verifies_whsec_and_rejects_stale_or_wrong_sig() {
        let key_raw = b"0123456789abcdef0123456789abcdef";
        let secret = format!(
            "whsec_{}",
            base64::engine::general_purpose::STANDARD.encode(key_raw)
        );
        let id = "msg_test_1";
        let ts = 1_700_000_000_i64;
        let body = br#"{"type":"payment.succeeded"}"#;
        let mut mac = <SimpleHmac<Sha256> as KeyInit>::new_from_slice(key_raw).unwrap();
        mac.update(format!("{id}.{ts}.").as_bytes());
        mac.update(body);
        let sig = format!(
            "v1,{}",
            base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes())
        );
        assert!(verify_standard_webhook(
            &secret,
            id,
            &ts.to_string(),
            &sig,
            body,
            ts + 10
        ));
        assert!(!verify_standard_webhook(
            &secret,
            id,
            &ts.to_string(),
            &sig,
            body,
            ts + 301
        ));
        assert!(!verify_standard_webhook(
            &secret,
            id,
            &ts.to_string(),
            "v1,badbase64==",
            body,
            ts
        ));
    }
}
