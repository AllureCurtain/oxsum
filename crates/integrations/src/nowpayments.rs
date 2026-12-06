//! NOWPayments multi-chain hosted crypto invoice & IPN webhook adapter.
//!
//! Signature verification recursively sorts all JSON object keys alphabetically,
//! serializes compactly, and checks lowercase-hex HMAC-SHA512 (`x-nowpayments-sig`)
//! against the merchant's IPN secret.

use hmac::{KeyInit, Mac, SimpleHmac};
use oxsum_core::{
    MerchantEventKind as Kind, MerchantPaymentBinding, MerchantSigningContext,
    VerifiedMerchantEvent,
};
use reqwest::Method;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256, Sha512};
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::merchant_checkout::{MerchantCheckoutError, MerchantCheckoutHandle, ReturnUrls};
use crate::merchant_events::{MerchantEventError, decode_hex, text};
use crate::provider_http::ProviderHttp;

fn decimal_cents_string(minor: i64) -> String {
    format!("{}.{:02}", minor / 100, minor % 100)
}

/// Recursively sorts JSON object keys alphabetically in-place order.
#[must_use]
pub fn canonicalize_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k.clone(), canonicalize_json(v));
            }
            let mut out = Map::new();
            for (k, v) in sorted {
                out.insert(k, v);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize_json).collect()),
        other => other.clone(),
    }
}

/// Parses exact decimal string/number JSON value into scaled 12-decimal integer base units (`10^-12`)
/// without using floating-point arithmetic.
fn parse_decimal_12(value: &Value) -> Option<i128> {
    let raw = match value {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    if raw.is_empty() || raw.starts_with('-') || raw.starts_with('+') {
        return None;
    }
    let mut parts = raw.split('.');
    let whole_str = parts.next()?;
    let frac_str = parts.next().unwrap_or("");
    if parts.next().is_some()
        || whole_str.is_empty()
        || !whole_str.bytes().all(|b| b.is_ascii_digit())
        || !frac_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let whole: i128 = whole_str.parse().ok()?;
    let mut padded = frac_str.chars().take(12).collect::<String>();
    while padded.len() < 12 {
        padded.push('0');
    }
    let frac: i128 = padded.parse().ok()?;
    whole.checked_mul(1_000_000_000_000)?.checked_add(frac)
}

/// Parses `price_amount` (in major fiat currency like USD `"12.50"`) into integer cents (`1250`).
fn parse_decimal_minor_cents(value: &Value) -> Option<i64> {
    let raw = match value {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    crate::merchant_events::decimal_minor_text(&raw)
}

/// Creates a NOWPayments hosted multi-chain invoice (`POST /v1/invoice`).
pub async fn create_checkout(
    context: &MerchantSigningContext,
    payment: &MerchantPaymentBinding,
    description: &str,
    http: &ProviderHttp,
    public_url: &str,
    urls: &ReturnUrls,
) -> Result<MerchantCheckoutHandle, MerchantCheckoutError> {
    if payment.amount_minor <= 0 {
        return Err(MerchantCheckoutError);
    }
    let price_amount =
        serde_json::value::RawValue::from_string(decimal_cents_string(payment.amount_minor))
            .map_err(|_| MerchantCheckoutError)?;
    let base_origin = public_url.trim_end_matches('/');
    let ipn_url = format!(
        "{base_origin}/api/v1/webhooks/merchants/{}/versions/{}",
        context.merchant_id, context.version.id
    );
    let success_url = urls.resolve(public_url, payment.payment_id, "&nowpayments=success");
    let cancel_url = urls.resolve_cancel(public_url, payment.payment_id);

    #[derive(serde::Serialize)]
    struct InvoicePayload<'a> {
        price_amount: &'a serde_json::value::RawValue,
        price_currency: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pay_currency: Option<String>,
        order_id: String,
        order_description: &'a str,
        ipn_callback_url: String,
        success_url: String,
        cancel_url: String,
    }

    let single_pay_currency = context.version.rail_options["payCurrencyWhitelist"]
        .as_array()
        .filter(|arr| arr.len() == 1)
        .and_then(|arr| arr[0].as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let payload = InvoicePayload {
        price_amount: &price_amount,
        price_currency: payment.currency.to_ascii_lowercase(),
        pay_currency: single_pay_currency,
        order_id: payment.payment_id.to_string(),
        order_description: description,
        ipn_callback_url: ipn_url,
        success_url,
        cancel_url,
    };

    let response = http
        .request(
            Method::POST,
            &context.version.api_url,
            &context.version.destination_policy,
            &["v1", "invoice"],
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
    let id = match &result["id"] {
        Value::String(s) if !s.is_empty() => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return Err(MerchantCheckoutError),
    };
    let invoice_url = text(&result["invoice_url"]).ok_or(MerchantCheckoutError)?;
    Ok(MerchantCheckoutHandle {
        provider_payment_id: id,
        client_secret: None,
        checkout_url: Some(invoice_url),
    })
}

/// Verifies NOWPayments' lowercase-hex HMAC-SHA512 `x-nowpayments-sig` header over
/// the recursively key-sorted JSON serialization of the IPN payload.
#[must_use]
pub fn verify_ipn_signature(secret: &str, signature_hex: &str, body: &[u8]) -> bool {
    let Ok(parsed) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    let sorted = canonicalize_json(&parsed);
    let Ok(canonical_text) = serde_json::to_string(&sorted) else {
        return false;
    };
    let Some(tag) = decode_hex(signature_hex.trim()) else {
        return false;
    };
    let Ok(mut mac) = <SimpleHmac<Sha512> as KeyInit>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(canonical_text.as_bytes());
    mac.verify_slice(&tag).is_ok()
}

/// Normalizes a signature-verified NOWPayments IPN payload into a [`VerifiedMerchantEvent`].
pub(crate) fn normalize_ipn(
    value: &Value,
    body: &[u8],
) -> Result<(VerifiedMerchantEvent, [u8; 32]), MerchantEventError> {
    let status = value["payment_status"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(MerchantEventError::Malformed)?;

    let payment_ref = match &value["invoice_id"] {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => match &value["payment_id"] {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        },
    };
    let ipn_payment_id = match &value["payment_id"] {
        Value::String(s) if !s.is_empty() => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => payment_ref.clone().ok_or(MerchantEventError::Malformed)?,
    };

    let order_uuid = text(&value["order_id"]).and_then(|s| Uuid::parse_str(s.trim()).ok());
    let amount_minor = parse_decimal_minor_cents(&value["price_amount"]);
    let currency = text(&value["price_currency"]).map(|c| c.to_ascii_uppercase());

    let mut kind = match status {
        "finished" | "confirmed" => Kind::Succeeded,
        "partially_paid" => Kind::PartiallyPaid,
        "failed" => Kind::Failed,
        "expired" => Kind::Expired,
        "refunded" => Kind::RefundSucceeded,
        _ => Kind::Unsupported,
    };

    // Guard against `"finished"` / `"confirmed"` callbacks where `actually_paid < pay_amount`.
    if kind == Kind::Succeeded
        && let (Some(pay_amt), Some(actually_paid)) = (
            parse_decimal_12(&value["pay_amount"]),
            parse_decimal_12(&value["actually_paid"]),
        )
        && actually_paid < pay_amt
    {
        kind = Kind::PartiallyPaid;
    }

    let event = VerifiedMerchantEvent {
        event_id: format!("nowpayments:{ipn_payment_id}:{status}"),
        kind,
        payment_id: order_uuid,
        provider_payment_id: payment_ref,
        organization_id: None,
        provider_account_id: None,
        mode: None,
        amount_minor,
        currency,
        refund_id: (kind == Kind::RefundSucceeded).then_some(ipn_payment_id.clone()),
    };
    Ok((event, Sha256::digest(body).into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sign_body(secret: &str, body: &[u8]) -> String {
        let val: Value = serde_json::from_slice(body).unwrap();
        let canonical = serde_json::to_string(&canonicalize_json(&val)).unwrap();
        let mut mac = <SimpleHmac<Sha512> as KeyInit>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(canonical.as_bytes());
        mac.finalize()
            .into_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    #[test]
    fn recursive_sort_hmac_sha512_verifies_unsorted_json() {
        let secret = "ipn_secret_now_1234";
        let unsorted =
            br#"{"z_field":1,"nested":{"b":2,"a":1},"a_field":"ok","payment_status":"finished"}"#;
        let sig = sign_body(secret, unsorted);
        assert!(verify_ipn_signature(secret, &sig, unsorted));
        assert!(!verify_ipn_signature("wrong", &sig, unsorted));
        assert!(!verify_ipn_signature(secret, "deadbeef", unsorted));
    }

    #[test]
    fn partial_payment_and_underpaid_finished_map_to_partially_paid() {
        let body_partial = json!({
            "payment_id": "55501",
            "invoice_id": "inv_1",
            "order_id": Uuid::new_v4().to_string(),
            "payment_status": "partially_paid",
            "price_amount": "10.00",
            "price_currency": "usd",
            "pay_amount": 10.0,
            "actually_paid": 8.5
        });
        let (ev1, _) = normalize_ipn(&body_partial, body_partial.to_string().as_bytes()).unwrap();
        assert_eq!(ev1.kind, Kind::PartiallyPaid);

        let body_short_finished = json!({
            "payment_id": "55502",
            "invoice_id": "inv_2",
            "order_id": Uuid::new_v4().to_string(),
            "payment_status": "finished",
            "price_amount": "10.00",
            "price_currency": "usd",
            "pay_amount": "10.05",
            "actually_paid": "9.99"
        });
        let (ev2, _) = normalize_ipn(
            &body_short_finished,
            body_short_finished.to_string().as_bytes(),
        )
        .unwrap();
        assert_eq!(ev2.kind, Kind::PartiallyPaid);

        let body_full = json!({
            "payment_id": "55503",
            "invoice_id": "inv_3",
            "order_id": Uuid::new_v4().to_string(),
            "payment_status": "finished",
            "price_amount": "10.00",
            "price_currency": "usd",
            "pay_amount": "10.00",
            "actually_paid": "10.00"
        });
        let (ev3, _) = normalize_ipn(&body_full, body_full.to_string().as_bytes()).unwrap();
        assert_eq!(ev3.kind, Kind::Succeeded);
        assert_eq!(ev3.amount_minor, Some(1000));
        assert_eq!(ev3.currency.as_deref(), Some("USD"));
    }
}
