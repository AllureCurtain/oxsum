//! Generic EPay protocol adapter (strict opt-in domestic China aggregators),
//! hardened with pure integer money formatting, constant-time MD5 verification,
//! exact amount checking, and server-to-server order query confirmation.

use std::collections::BTreeMap;

use oxsum_core::{
    MerchantEventKind as Kind, MerchantPaymentBinding, MerchantSigningContext,
    VerifiedMerchantEvent,
};
use reqwest::Method;
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::merchant_checkout::{MerchantCheckoutError, MerchantCheckoutHandle, ReturnUrls};
use crate::merchant_events::{MerchantEventError, decimal_minor_text};
use crate::provider_http::ProviderHttp;

/// Verdict returned by EPay's active `act=order` confirmation lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpayQueryVerdict {
    /// Gateway confirmed paid with matching `out_trade_no`, `trade_no`, and amount.
    Confirmed,
    /// Gateway reported unpaid, mismatched amount, mismatched `trade_no`, or failed status.
    Rejected,
}

/// Transport/upstream availability failure during active EPay verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpayQueryError {
    /// Upstream gateway unreachable or returned 5xx; caller should return 503 so webhook retries.
    Unavailable,
}

/// RFC 1321 MD5 digest formatted as 32 lowercase hexadecimal characters.
#[must_use]
pub fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut buf = data.to_vec();
    buf.push(0x80);
    while buf.len() % 64 != 56 {
        buf.push(0);
    }
    buf.extend_from_slice(&bit_len.to_le_bytes());

    let mut a0: u32 = 0x6745_2301;
    let mut b0: u32 = 0xefcd_ab89;
    let mut c0: u32 = 0x98ba_dcfe;
    let mut d0: u32 = 0x1032_5476;

    for chunk in buf.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (idx, word) in m.iter_mut().enumerate() {
            let off = idx * 4;
            *word =
                u32::from_le_bytes([chunk[off], chunk[off + 1], chunk[off + 2], chunk[off + 3]]);
        }
        let mut a = a0;
        let mut b = b0;
        let mut c = c0;
        let mut d = d0;
        for i in 0..64 {
            let (f, g) = if i < 16 {
                ((b & c) | ((!b) & d), i)
            } else if i < 32 {
                ((d & b) | ((!d) & c), (5 * i + 1) % 16)
            } else if i < 48 {
                (b ^ c ^ d, (3 * i + 5) % 16)
            } else {
                (c ^ (b | (!d)), (7 * i) % 16)
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = String::with_capacity(32);
    for word in [a0, b0, c0, d0] {
        for byte in word.to_le_bytes() {
            out.push_str(&format!("{byte:02x}"));
        }
    }
    out
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn canonical_query_string(params: &BTreeMap<String, String>) -> String {
    params
        .iter()
        .filter(|(k, v)| k.as_str() != "sign" && k.as_str() != "sign_type" && !v.is_empty())
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// Computes EPay's canonical lowercase hex MD5 signature over ASCII-sorted non-empty params.
#[must_use]
pub fn sign_params(params: &BTreeMap<String, String>, key: &str) -> String {
    let mut preimage = canonical_query_string(params);
    preimage.push_str(key);
    md5_hex(preimage.as_bytes())
}

/// Verifies an incoming EPay callback's `sign` parameter in constant time.
#[must_use]
pub fn verify_params(params: &BTreeMap<String, String>, key: &str) -> bool {
    let Some(presented) = params.get("sign").map(|s| s.trim().to_ascii_lowercase()) else {
        return false;
    };
    if presented.len() != 32 {
        return false;
    }
    let expected = sign_params(params, key);
    ct_eq(presented.as_bytes(), expected.as_bytes())
}

fn integer_yuan_string(minor: i64) -> String {
    format!("{}.{:02}", minor / 100, minor % 100)
}

/// Creates an EPay checkout session (`mapi` POST or `submit` GET redirect URL).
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
    let pid = context.client_id().ok_or(MerchantCheckoutError)?;
    let key = context.api_key();
    let out_trade_no = payment.payment_id.simple().to_string();
    let money = integer_yuan_string(payment.amount_minor);
    let base_origin = public_url.trim_end_matches('/');
    let notify_url = format!(
        "{base_origin}/api/v1/webhooks/merchants/{}/versions/{}/epay",
        context.merchant_id, context.version.id
    );
    let return_url = urls.resolve(public_url, payment.payment_id, "");
    let pay_type = context.version.rail_options["allowedChannels"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("alipay");

    let mut params = BTreeMap::new();
    params.insert("pid".into(), pid.to_owned());
    params.insert("type".into(), pay_type.to_owned());
    params.insert("out_trade_no".into(), out_trade_no.clone());
    params.insert("notify_url".into(), notify_url);
    params.insert("return_url".into(), return_url);
    params.insert("name".into(), description.to_owned());
    params.insert("money".into(), money);

    let submit_mode = context.version.rail_options["submitMode"]
        .as_str()
        .unwrap_or("mapi");
    let sign = sign_params(&params, key);
    params.insert("sign".into(), sign);
    params.insert("sign_type".into(), "MD5".into());

    if submit_mode == "submit" {
        let base_submit = format!(
            "{}/submit.php",
            context.version.api_url.trim_end_matches('/')
        );
        let mut parsed = reqwest::Url::parse(&base_submit).map_err(|_| MerchantCheckoutError)?;
        {
            let mut qp = parsed.query_pairs_mut();
            for (k, v) in &params {
                qp.append_pair(k, v);
            }
        }
        return Ok(MerchantCheckoutHandle {
            provider_payment_id: out_trade_no,
            client_secret: None,
            checkout_url: Some(parsed.to_string()),
        });
    }

    let form_pairs: Vec<(String, String)> = params.into_iter().collect();
    let response = http
        .request(
            Method::POST,
            &context.version.api_url,
            &context.version.destination_policy,
            &["mapi.php"],
        )
        .await
        .map_err(|_| MerchantCheckoutError)?
        .form(&form_pairs)
        .send()
        .await
        .map_err(|_| MerchantCheckoutError)?;
    if !response.status().is_success() {
        return Err(MerchantCheckoutError);
    }
    let body: Value = response.json().await.map_err(|_| MerchantCheckoutError)?;
    let ok_code = body["code"].as_i64() == Some(1) || body["code"].as_str() == Some("1");
    if !ok_code {
        return Err(MerchantCheckoutError);
    }
    let checkout_url = ["payurl", "qrcode", "urlscheme"]
        .iter()
        .find_map(|field| body[*field].as_str().filter(|s| !s.is_empty()))
        .map(str::to_owned)
        .ok_or(MerchantCheckoutError)?;
    let provider_payment_id = body["trade_no"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or(out_trade_no);
    Ok(MerchantCheckoutHandle {
        provider_payment_id,
        client_secret: None,
        checkout_url: Some(checkout_url),
    })
}

/// Normalizes a signature-verified EPay callback param map into a [`VerifiedMerchantEvent`].
pub fn normalize_callback(
    context: &MerchantSigningContext,
    params: &BTreeMap<String, String>,
) -> Result<(VerifiedMerchantEvent, [u8; 32]), MerchantEventError> {
    let expected_pid = context.client_id().ok_or(MerchantEventError::Malformed)?;
    let pid = params
        .get("pid")
        .map(String::as_str)
        .ok_or(MerchantEventError::Malformed)?;
    if pid != expected_pid {
        return Err(MerchantEventError::Malformed);
    }
    let trade_status = params
        .get("trade_status")
        .map(String::as_str)
        .ok_or(MerchantEventError::Malformed)?;
    let trade_no = params
        .get("trade_no")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && s.len() <= 200)
        .ok_or(MerchantEventError::Malformed)?;
    let out_trade_no = params
        .get("out_trade_no")
        .map(|s| s.trim())
        .ok_or(MerchantEventError::Malformed)?;
    let payment_id = Uuid::parse_str(out_trade_no).map_err(|_| MerchantEventError::Malformed)?;
    let money_raw = params
        .get("money")
        .map(|s| s.trim())
        .ok_or(MerchantEventError::Malformed)?;
    let amount_minor = decimal_minor_text(money_raw).ok_or(MerchantEventError::Malformed)?;
    let currency = context.version.rail_options["currency"]
        .as_str()
        .filter(|c| c.len() == 3 && c.bytes().all(|b| b.is_ascii_uppercase()))
        .unwrap_or("CNY")
        .to_owned();

    let kind = if trade_status == "TRADE_SUCCESS" {
        Kind::Succeeded
    } else {
        Kind::Unsupported
    };
    let canonical = params
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");

    let event = VerifiedMerchantEvent {
        event_id: format!("epay:{trade_no}"),
        kind,
        payment_id: Some(payment_id),
        provider_payment_id: Some(trade_no.to_owned()),
        organization_id: None,
        provider_account_id: None,
        mode: None,
        amount_minor: Some(amount_minor),
        currency: Some(currency),
        refund_id: None,
    };
    Ok((event, Sha256::digest(canonical.as_bytes()).into()))
}

/// Performs server-to-server `act=order` lookup against EPay to defeat fake-callback
/// "0-yuan purchase" attacks.
pub async fn verify_order_by_query(
    context: &MerchantSigningContext,
    out_trade_no: &str,
    trade_no: &str,
    expected_minor: i64,
    http: &ProviderHttp,
) -> Result<EpayQueryVerdict, EpayQueryError> {
    let pid = context.client_id().ok_or(EpayQueryError::Unavailable)?;
    let key = context.api_key();
    let req = http
        .request(
            Method::GET,
            &context.version.api_url,
            &context.version.destination_policy,
            &["api.php"],
        )
        .await
        .map_err(|_| EpayQueryError::Unavailable)?
        .query(&[
            ("act", "order"),
            ("pid", pid),
            ("key", key),
            ("out_trade_no", out_trade_no),
        ]);
    let response = req.send().await.map_err(|_| EpayQueryError::Unavailable)?;
    if response.status().is_server_error() {
        return Err(EpayQueryError::Unavailable);
    }
    if !response.status().is_success() {
        return Ok(EpayQueryVerdict::Rejected);
    }
    #[derive(serde::Deserialize)]
    struct QueryResponse {
        code: Option<Value>,
        status: Option<Value>,
        trade_no: Option<String>,
        money: Option<Box<serde_json::value::RawValue>>,
    }
    let body: QueryResponse = response
        .json()
        .await
        .map_err(|_| EpayQueryError::Unavailable)?;
    let ok_code = body
        .code
        .as_ref()
        .is_some_and(|v| v.as_i64() == Some(1) || v.as_str() == Some("1"));
    let paid_status = body
        .status
        .as_ref()
        .is_some_and(|v| v.as_i64() == Some(1) || v.as_str() == Some("1"));
    if !ok_code || !paid_status {
        return Ok(EpayQueryVerdict::Rejected);
    }
    let remote_trade_no = body.trade_no.as_deref().map(str::trim).unwrap_or("");
    if !remote_trade_no.is_empty() && remote_trade_no != trade_no {
        return Ok(EpayQueryVerdict::Rejected);
    }
    let Some(money_raw) = body.money.as_deref() else {
        return Ok(EpayQueryVerdict::Rejected);
    };
    let Some(remote_minor) = decimal_minor_text(money_raw.get().trim()) else {
        return Ok(EpayQueryVerdict::Rejected);
    };
    if remote_minor != expected_minor {
        return Ok(EpayQueryVerdict::Rejected);
    }
    Ok(EpayQueryVerdict::Confirmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc1321_md5_vectors_match() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"a"), "0cc175b9c0f1b6a831c399e269772661");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"message digest"),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
        assert_eq!(
            md5_hex(b"abcdefghijklmnopqrstuvwxyz"),
            "c3fcd3d76192e4007dfb496cca67e13b"
        );
    }

    #[test]
    fn epay_signing_sorts_keys_skips_empty_and_verifies_ct() {
        let mut params = BTreeMap::new();
        params.insert("pid".into(), "1001".into());
        params.insert("money".into(), "12.50".into());
        params.insert("empty_field".into(), "".into());
        params.insert("trade_status".into(), "TRADE_SUCCESS".into());
        params.insert("sign_type".into(), "MD5".into());
        let expected = md5_hex(b"money=12.50&pid=1001&trade_status=TRADE_SUCCESSsecretkey");
        let sig = sign_params(&params, "secretkey");
        assert_eq!(sig, expected);
        params.insert("sign".into(), sig);
        assert!(verify_params(&params, "secretkey"));
        assert!(!verify_params(&params, "wrongkey"));
    }
}
