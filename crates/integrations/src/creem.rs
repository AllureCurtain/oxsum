//! Creem Merchant-of-Record checkout creation, HMAC-SHA256 signature verification,
//! and webhook event normalization.

use hmac::{KeyInit, Mac, SimpleHmac};
use oxsum_core::{
    MerchantEventKind as Kind, MerchantPaymentBinding, MerchantSigningContext,
    VerifiedMerchantEvent,
};
use reqwest::Method;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::merchant_checkout::{MerchantCheckoutError, MerchantCheckoutHandle, ReturnUrls};
use crate::merchant_events::{MerchantEventError, decode_hex, parse_metadata_ids, text};
use crate::provider_http::ProviderHttp;

fn resolve_product_id(
    context: &MerchantSigningContext,
    payment: &MerchantPaymentBinding,
) -> Option<String> {
    let opts = context.version.rail_options.as_object()?;
    if let Some(map) = opts.get("productMap").and_then(Value::as_object) {
        if let Some(id) = map
            .get(&payment.amount_minor.to_string())
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return Some(id.to_owned());
        }
        if let Some(id) = map
            .get(&payment.currency)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return Some(id.to_owned());
        }
    }
    opts.get("productId")
        .or_else(|| opts.get("defaultProductId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Creates a hosted Creem checkout session for a pinned [`MerchantPaymentBinding`].
pub async fn create_checkout(
    context: &MerchantSigningContext,
    payment: &MerchantPaymentBinding,
    http: &ProviderHttp,
    public_url: &str,
    urls: &ReturnUrls,
) -> Result<MerchantCheckoutHandle, MerchantCheckoutError> {
    let product_id = resolve_product_id(context, payment).ok_or(MerchantCheckoutError)?;
    let success_url = urls.resolve(public_url, payment.payment_id, "&creem=return");
    let mut payload = json!({
        "request_id": payment.payment_id.to_string(),
        "product_id": product_id,
        "units": 1,
        "success_url": success_url,
        "metadata": {
            "payment_id": payment.payment_id.to_string(),
            "order_id": payment.payment_id.to_string(),
            "organization_id": payment.organization_id.to_string(),
            "merchant_id": context.merchant_id.to_string(),
            "version_id": context.version.id.to_string(),
        }
    });
    if context.version.rail_options["dynamicAmount"].as_bool() == Some(true)
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("amount".into(), json!(payment.amount_minor));
        obj.insert("currency".into(), json!(payment.currency));
    }

    let response = http
        .request(
            Method::POST,
            &context.version.api_url,
            &context.version.destination_policy,
            &["v1", "checkouts"],
        )
        .await
        .map_err(|_| MerchantCheckoutError)?
        .header("x-api-key", context.api_key())
        .json(&payload)
        .send()
        .await
        .map_err(|_| MerchantCheckoutError)?;
    if !response.status().is_success() {
        return Err(MerchantCheckoutError);
    }
    let result: Value = response.json().await.map_err(|_| MerchantCheckoutError)?;
    let id = text(&result["id"]).ok_or(MerchantCheckoutError)?;
    let checkout_url = text(&result["checkout_url"]).ok_or(MerchantCheckoutError)?;
    Ok(MerchantCheckoutHandle {
        provider_payment_id: id,
        client_secret: None,
        checkout_url: Some(checkout_url),
    })
}

/// Verifies Creem's lowercase-hex HMAC-SHA256 `creem-signature` header over exact raw bytes.
#[must_use]
pub fn verify_signature(secret: &str, signature: &str, body: &[u8]) -> bool {
    let Some(tag) = decode_hex(signature.trim()) else {
        return false;
    };
    let Ok(mut mac) = <SimpleHmac<Sha256> as KeyInit>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&tag).is_ok()
}

/// Normalizes a signature-verified Creem webhook payload into a domain event.
pub(crate) fn normalize_event(
    value: &Value,
    body: &[u8],
) -> Result<(VerifiedMerchantEvent, [u8; 32]), MerchantEventError> {
    let event_type = value["eventType"]
        .as_str()
        .or_else(|| value["type"].as_str());
    let event_id = text(&value["id"]).ok_or(MerchantEventError::Malformed)?;
    let object = if value["object"].is_object() {
        &value["object"]
    } else {
        &value["data"]
    };

    let (kind, provider_payment_id, amount_minor, currency, refund_id) = match event_type {
        Some("checkout.completed") => (
            Kind::Succeeded,
            text(&object["id"]),
            object["order"]["amount"]
                .as_i64()
                .or_else(|| object["amount"].as_i64()),
            text(&object["order"]["currency"]).or_else(|| text(&object["currency"])),
            None,
        ),
        Some("refund.created") => (
            Kind::RefundSucceeded,
            text(&object["checkout_id"])
                .or_else(|| text(&object["checkout"]["id"]))
                .or_else(|| text(&object["order_id"])),
            object["refund_amount"]
                .as_i64()
                .or_else(|| object["amount"].as_i64()),
            text(&object["refund_currency"]).or_else(|| text(&object["currency"])),
            text(&object["id"]),
        ),
        Some("dispute.created") => (
            Kind::Dispute,
            text(&object["checkout_id"])
                .or_else(|| text(&object["checkout"]["id"]))
                .or_else(|| text(&object["order_id"])),
            object["amount"].as_i64(),
            text(&object["currency"]),
            text(&object["id"]).or_else(|| text(&object["dispute_id"])),
        ),
        _ => (Kind::Unsupported, text(&object["id"]), None, None, None),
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
    fn creem_hmac_verifies_valid_and_rejects_tampered() {
        let secret = "creem_whsec_test_123456";
        let body = br#"{"id":"evt_1","eventType":"checkout.completed"}"#;
        let mut mac = <SimpleHmac<Sha256> as KeyInit>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(body);
        let sig: String = mac
            .finalize()
            .into_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert!(verify_signature(secret, &sig, body));
        assert!(!verify_signature(secret, &sig, br#"{"id":"evt_2"}"#));
        assert!(!verify_signature(secret, "deadbeef", body));
    }
}
