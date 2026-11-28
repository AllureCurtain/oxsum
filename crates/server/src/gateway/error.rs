//! Errors on the OpenAI-compatible surface.
//!
//! An OpenAI SDK shows its caller the `error.message` of an error object, so `/v1/*` answers in
//! OpenAI's shape rather than oxsum's envelope: the same information, in the shape the client on
//! the other side already knows how to read. oxsum's own code travels in `error.code`.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use oxsum_core::WalletError;
use serde_json::{Value, json};

/// The header every response carries, so a caller can find its bill without reading the body.
pub const REQUEST_ID: &str = "x-oxsum-request-id";

/// What the request froze — the most it can cost. On the head of every answer that took the hold.
pub const FREEZE_MINOR: &str = "x-oxsum-freeze-minor";

/// What the settled turn actually charged. A header on a non-streamed answer and on a refusal
/// that settled after the hold; a trailer on a streamed answer, because the head is already
/// out when the settlement lands.
pub const CHARGED_MINOR: &str = "x-oxsum-charged-minor";

/// `hit` on an answer the semantic cache served instead of upstream (issue
/// #497): the bill it settles under carries the `cache` block naming the
/// original turn's entry, so the header only has to say the replay happened.
pub const CACHE_STATUS: &str = "x-oxsum-cache";

/// An error a gateway request can end in.
#[derive(Debug)]
pub enum GatewayError {
    /// The request itself is wrong: an unknown model, an image, a `max_tokens` of zero.
    Invalid {
        message: String,
        param: Option<&'static str>,
    },
    /// The wallet cannot cover the freeze, or refused the release.
    InsufficientFunds(String),
    /// The acting API key's spend limit is exhausted: settled charges plus outstanding
    /// holds attributed to the key would exceed it. A quota refusal, not a balance one.
    KeyLimitExceeded(String),
    /// The acting API key's rate allowance is used up — the rolling-minute request
    /// cap, or the concurrent-holds cap. The answer is `rate_limit_exceeded` with
    /// `Retry-After` and the `X-RateLimit-*` headers, so a client can back off
    /// without guessing.
    RateLimited {
        message: String,
        /// oxsum's own code on the error object: `RATE_LIMITED` for the minute
        /// window, `TOO_MANY_HOLDS` for the concurrency cap.
        code: &'static str,
        limit: i64,
        retry_after_secs: u64,
    },
    /// A presented spend mandate did not verify against the key's public half
    /// (issue #262): bad base64, bad JSON, or a signature that does not check.
    /// The caller cannot tell which check failed — `invalid_mandate` is one
    /// refusal, because which step caught it is the verifier's business.
    InvalidMandate,
    /// The mandate's window does not cover the request: `notBefore` is still
    /// ahead, or `notAfter` has passed (issue #262).
    MandateOutOfWindow {
        message: String,
        /// `true` when the mandate is not yet valid rather than expired — the
        /// answer's code changes (`MANDATE_NOT_YET_VALID` vs `MANDATE_EXPIRED`).
        not_yet: bool,
    },
    /// The mandate's `capMinor` is spent: the committed usage it delegates is
    /// at or over the ceiling the key minted.
    MandateExceeded { message: String },
    /// A retried request collided with the first run of its idempotency key: the
    /// first turn is still executing (409 `IDEMPOTENCY_IN_FLIGHT`) or the key was
    /// claimed under a different request body (422 `IDEMPOTENCY_MISMATCH`).
    Idempotency {
        status: StatusCode,
        message: String,
        code: &'static str,
    },
    /// An unknown or out-of-scope resource; both have the same 404 response.
    NotFound,
    /// No usable credential.
    Unauthorized,
    /// The credential is not allowed to do this. Unreachable until roles arrive; mapped rather
    /// than dropped so a future role check cannot silently turn into a 500.
    Forbidden(String),
    /// A pre-call policy refusal, retaining every verdict evaluated before it.
    Guardrail {
        message: String,
        notes: Vec<oxsum_core::SettlementGuardrailOwned>,
    },
    /// The request id was already used for a different turn. A caller cannot cause this today —
    /// the id is minted per request — so it maps the wallet's refusal rather than inviting it.
    Conflict(String),
    /// Upstream failed. `body` is upstream's own error object when it sent one.
    Upstream {
        status: StatusCode,
        message: String,
        body: Option<Value>,
    },
    /// The shared connection pool could not hand a connection out in time:
    /// backpressure, not a caller quota — so the answer is 429 `POOL_BUSY`
    /// with `Retry-After`, without the `X-RateLimit-*` headers a caller-owned
    /// limit carries (issue #235).
    PoolBusy,
    /// Execution may have happened, but financial success is not confirmed.
    SettlementUnconfirmed,
    /// Something in oxsum failed. The detail goes to the log, never to the caller.
    Internal,
}

impl GatewayError {
    /// The request names a model this deployment does not serve.
    pub fn model_not_served(model: &str) -> Self {
        Self::Invalid {
            message: format!("the model {model:?} is not served by this deployment"),
            param: Some("model"),
        }
    }

    /// The freeze is more than the wallet holds.
    ///
    /// The caller sees the requested bound but no customer-wide balance.
    pub fn freeze_refused(freeze: i64, asked: Option<i64>) -> Self {
        let ceiling = match asked {
            Some(asked) => format!(", or ask for fewer than {asked} output tokens"),
            None => ", or set max_tokens".to_owned(),
        };
        Self::InsufficientFunds(format!(
            "this request freezes {freeze} minor units and the account cannot cover it: \
             lower max_tokens{ceiling}"
        ))
    }

    /// Upstream answered with an error, or could not be reached.
    pub fn upstream(status: StatusCode, message: String, body: Option<Value>) -> Self {
        Self::Upstream {
            status,
            message,
            body,
        }
    }

    /// The first request under this idempotency key is still running.
    pub fn idempotency_in_flight() -> Self {
        Self::Idempotency {
            status: StatusCode::CONFLICT,
            message: "a request with this idempotency key is still in flight".to_owned(),
            code: "IDEMPOTENCY_IN_FLIGHT",
        }
    }

    /// The caller-facing words an admission refusal carries — what the billing
    /// record keeps as `failureReason` (issue #233). `None` for the errors a
    /// refusal record must not carry: an upstream failure is a settled turn
    /// with its own reason path, an idempotency answer or a conflict is not a
    /// billing event, and an internal fault has no caller-facing cause.
    pub fn refusal_reason(&self) -> Option<&str> {
        match self {
            Self::Invalid { message, .. }
            | Self::InsufficientFunds(message)
            | Self::KeyLimitExceeded(message)
            | Self::RateLimited { message, .. }
            | Self::Forbidden(message)
            | Self::Guardrail { message, .. } => Some(message),
            Self::InvalidMandate => Some("the presented mandate is not valid for this key"),
            Self::MandateOutOfWindow { message, .. } | Self::MandateExceeded { message } => {
                Some(message)
            }
            Self::Upstream { .. }
            | Self::Idempotency { .. }
            | Self::Unauthorized
            | Self::NotFound
            | Self::Conflict(_)
            // A saturated pool refuses before any hold — nothing to record but
            // the 429 itself; the variant carries no message by design.
            | Self::PoolBusy
            | Self::SettlementUnconfirmed
            | Self::Internal => None,
        }
    }

    /// The caller-facing message this error carries — the settlement's own
    /// `failureReason` for a turn that errored after its hold (issue #233):
    /// an upstream error's bill proves the refusal upstream gave.
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Upstream { message, .. } => Some(message),
            _ => self.refusal_reason(),
        }
    }

    /// The exact typed verdicts a pre-call refusal must retain in its marker.
    pub fn guardrail_notes(&self) -> &[oxsum_core::SettlementGuardrailOwned] {
        match self {
            Self::Guardrail { notes, .. } => notes,
            _ => &[],
        }
    }

    /// The idempotency key was claimed under a different request body.
    pub fn idempotency_mismatch() -> Self {
        Self::Idempotency {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            message: "this idempotency key was already used for a different request".to_owned(),
            code: "IDEMPOTENCY_MISMATCH",
        }
    }

    /// The HTTP status this error answers — the same mapping `into_response`
    /// applies, exposed so the request-log row can record the answer's status
    /// beside the refusal (issue #505).
    pub fn http_status(&self) -> StatusCode {
        match self {
            Self::Invalid { .. } => StatusCode::BAD_REQUEST,
            Self::InsufficientFunds(_) => StatusCode::PAYMENT_REQUIRED,
            Self::KeyLimitExceeded(_)
            | Self::RateLimited { .. }
            | Self::MandateExceeded { .. }
            | Self::PoolBusy => StatusCode::TOO_MANY_REQUESTS,
            Self::InvalidMandate
            | Self::MandateOutOfWindow { .. }
            | Self::Forbidden(_)
            | Self::Guardrail { .. } => StatusCode::FORBIDDEN,
            Self::Idempotency { status, .. } => *status,
            Self::Upstream { status, .. } => *status,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::SettlementUnconfirmed => StatusCode::SERVICE_UNAVAILABLE,
            Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl From<WalletError> for GatewayError {
    fn from(error: WalletError) -> Self {
        match error {
            WalletError::InvalidInput(message) => Self::Invalid {
                message,
                param: None,
            },
            WalletError::Unauthenticated => Self::Unauthorized,
            // Unreachable on the gateway path: there is no login here. A 401 either way.
            WalletError::InvalidCredentials => Self::Unauthorized,
            WalletError::Forbidden(message) => Self::Forbidden(message),
            WalletError::Conflict(message) => Self::Conflict(message),
            // The gateway books on the current day, which the anchor never
            // seals; a sealed-day settle here would be an internal defect, but
            // it is answered as a conflict in the client's native shape (#340).
            WalletError::DaySealed => {
                Self::Conflict("the settlement's billing day is sealed".to_owned())
            }
            WalletError::InsufficientFunds => {
                Self::InsufficientFunds("the wallet cannot cover this request".to_owned())
            }
            // The numbers are the key's own, so they are safe to show — and naming the
            // limit is what lets the caller act on it, like the freeze refusal does.
            WalletError::KeyLimitExceeded {
                limit_minor,
                committed_minor,
            } => Self::KeyLimitExceeded(format!(
                "this API key has committed {committed_minor} of its {limit_minor} \
                 minor-unit spend limit"
            )),
            WalletError::RateLimited {
                limit,
                retry_after_secs,
            } => Self::RateLimited {
                message: format!("this API key is limited to {limit} requests per minute"),
                code: "RATE_LIMITED",
                limit,
                retry_after_secs,
            },
            WalletError::TokensPerMinute {
                limit,
                retry_after_secs,
            } => Self::RateLimited {
                message: format!("this API key is limited to {limit} tokens per minute"),
                code: "TOKENS_PER_MINUTE",
                limit,
                retry_after_secs,
            },
            WalletError::TooManyHolds { limit, open } => Self::RateLimited {
                message: format!(
                    "this API key has {open} requests in flight, at or over its cap of {limit}"
                ),
                code: "TOO_MANY_HOLDS",
                limit,
                retry_after_secs: 1,
            },
            WalletError::InvalidMandate => Self::InvalidMandate,
            WalletError::MandateOutOfWindow { not_yet } => Self::MandateOutOfWindow {
                message: if not_yet {
                    "the presented mandate is not yet valid".to_owned()
                } else {
                    "the presented mandate has expired".to_owned()
                },
                not_yet,
            },
            WalletError::MandateExceeded {
                cap_minor,
                committed_minor,
            } => Self::MandateExceeded {
                message: format!(
                    "the mandate has committed {committed_minor} of its {cap_minor} \
                     minor-unit cap"
                ),
            },
            // The gateway settles the hold it took itself in this turn; a hold it cannot find
            // is an internal inconsistency, not a caller error.
            WalletError::HoldNotFound(key) => {
                tracing::error!(%key, "gateway settled a hold the ledger does not have");
                Self::Internal
            }
            // Membership management is not on this surface and never names anything a
            // gateway request looks up; reaching here would be a wiring mistake.
            WalletError::NotFound(message) => {
                tracing::error!(%message, "gateway path resolved a resource that is not there");
                Self::Internal
            }
            WalletError::PoolBusy => {
                tracing::warn!("the connection pool is saturated; answering 429 POOL_BUSY");
                Self::PoolBusy
            }
            WalletError::Storage(error) => {
                tracing::error!(%error, "storage failure on the gateway path");
                Self::Internal
            }
            // A channel credential that does not open, or a key that is not there: the deployment is
            // broken, and the caller can do nothing about it but is told so honestly.
            WalletError::Misconfigured(detail) => {
                tracing::error!(%detail, "this deployment is misconfigured");
                Self::Internal
            }
        }
    }
}

impl IntoResponse for GatewayError {
    fn into_response(self) -> Response {
        match self {
            Self::Invalid { message, param } => error_response(
                StatusCode::BAD_REQUEST,
                &message,
                "invalid_request_error",
                "VALIDATION_ERROR",
                param,
            ),
            Self::InsufficientFunds(message) => error_response(
                StatusCode::PAYMENT_REQUIRED,
                &message,
                "insufficient_quota",
                "INSUFFICIENT_FUNDS",
                None,
            ),
            Self::KeyLimitExceeded(message) => error_response(
                StatusCode::TOO_MANY_REQUESTS,
                &message,
                "insufficient_quota",
                "KEY_LIMIT_EXCEEDED",
                None,
            ),
            Self::RateLimited {
                message,
                code,
                limit,
                retry_after_secs,
            } => {
                let body = json!({
                    "error": {
                        "message": message,
                        "type": "rate_limit_exceeded",
                        "param": null,
                        "code": code,
                    }
                });
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    [
                        ("retry-after", retry_after_secs.max(1).to_string()),
                        ("x-ratelimit-limit", limit.to_string()),
                        ("x-ratelimit-remaining", "0".to_owned()),
                        ("x-ratelimit-reset", retry_after_secs.max(1).to_string()),
                    ],
                    Json(body),
                )
                    .into_response()
            }
            Self::InvalidMandate => error_response(
                StatusCode::FORBIDDEN,
                "the presented mandate is not valid for this key",
                "permission_error",
                "INVALID_MANDATE",
                None,
            ),
            Self::MandateOutOfWindow { message, not_yet } => error_response(
                StatusCode::FORBIDDEN,
                &message,
                "permission_error",
                if not_yet {
                    "MANDATE_NOT_YET_VALID"
                } else {
                    "MANDATE_EXPIRED"
                },
                None,
            ),
            Self::MandateExceeded { message } => error_response(
                StatusCode::TOO_MANY_REQUESTS,
                &message,
                "insufficient_quota",
                "MANDATE_EXCEEDED",
                None,
            ),
            Self::Idempotency {
                status,
                message,
                code,
            } => error_response(status, &message, "invalid_request_error", code, None),
            Self::NotFound => error_response(
                StatusCode::NOT_FOUND,
                "resource not found",
                "invalid_request_error",
                "NOT_FOUND",
                None,
            ),
            Self::Unauthorized => error_response(
                StatusCode::UNAUTHORIZED,
                // One message for every way a key can fail: unknown, revoked, expired and missing
                // are indistinguishable to the caller, on purpose.
                "missing or invalid API key",
                "authentication_error",
                "UNAUTHORIZED",
                None,
            ),
            Self::Forbidden(message) | Self::Guardrail { message, .. } => error_response(
                StatusCode::FORBIDDEN,
                &message,
                "permission_error",
                "FORBIDDEN",
                None,
            ),
            Self::Conflict(message) => error_response(
                StatusCode::CONFLICT,
                &message,
                "invalid_request_error",
                "CONFLICT",
                None,
            ),
            Self::Upstream {
                status,
                message,
                body,
            } => match body {
                // Upstream already speaks this format, so its error object is passed through rather
                // than paraphrased: the caller sees exactly what upstream said was wrong.
                Some(body) if body.get("error").is_some() => (status, Json(body)).into_response(),
                _ => error_response(status, &message, "api_error", "UPSTREAM_ERROR", None),
            },
            Self::PoolBusy => {
                let body = json!({
                    "error": {
                        "message": "the service is briefly saturated; retry after a moment",
                        "type": "rate_limit_exceeded",
                        "param": null,
                        "code": "POOL_BUSY",
                    }
                });
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    [("retry-after", "1".to_owned())],
                    Json(body),
                )
                    .into_response()
            }
            Self::SettlementUnconfirmed => error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "Financial closure is not confirmed. The provider may have executed; check the charge receipt and retain the original Idempotency-Key.",
                "api_error",
                "SETTLEMENT_UNCONFIRMED",
                None,
            ),
            Self::Internal => error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
                "api_error",
                "INTERNAL_ERROR",
                None,
            ),
        }
    }
}

impl GatewayError {
    /// The same error in Anthropic's envelope, for `/v1/messages`: an Anthropic SDK
    /// reads `{"type": "error", "error": {"type": …, "message": …}}`, so the variant
    /// maps to Anthropic's spelling while `code` keeps oxsum's own. Statuses and the
    /// rate-limit headers are unchanged — the shapes differ, the answer does not.
    pub fn into_anthropic_response(self) -> Response {
        let (status, message, kind, code) = match self {
            Self::NotFound => (
                StatusCode::NOT_FOUND,
                "resource not found".to_owned(),
                "not_found_error",
                "NOT_FOUND",
            ),
            Self::Invalid { message, .. } => (
                StatusCode::BAD_REQUEST,
                message,
                "invalid_request_error",
                "VALIDATION_ERROR",
            ),
            Self::InsufficientFunds(message) => (
                StatusCode::PAYMENT_REQUIRED,
                message,
                "invalid_request_error",
                "INSUFFICIENT_FUNDS",
            ),
            Self::KeyLimitExceeded(message) => (
                StatusCode::TOO_MANY_REQUESTS,
                message,
                "invalid_request_error",
                "KEY_LIMIT_EXCEEDED",
            ),
            Self::RateLimited {
                message,
                code,
                limit,
                retry_after_secs,
            } => {
                let body = anthropic_error(&message, "rate_limit_error", code);
                return (
                    StatusCode::TOO_MANY_REQUESTS,
                    [
                        ("retry-after", retry_after_secs.max(1).to_string()),
                        ("x-ratelimit-limit", limit.to_string()),
                        ("x-ratelimit-remaining", "0".to_owned()),
                        ("x-ratelimit-reset", retry_after_secs.max(1).to_string()),
                    ],
                    Json(body),
                )
                    .into_response();
            }
            Self::InvalidMandate => (
                StatusCode::FORBIDDEN,
                "the presented mandate is not valid for this key".to_owned(),
                "permission_error",
                "INVALID_MANDATE",
            ),
            Self::MandateOutOfWindow { message, not_yet } => (
                StatusCode::FORBIDDEN,
                message,
                "permission_error",
                if not_yet {
                    "MANDATE_NOT_YET_VALID"
                } else {
                    "MANDATE_EXPIRED"
                },
            ),
            Self::MandateExceeded { message } => (
                StatusCode::TOO_MANY_REQUESTS,
                message,
                "invalid_request_error",
                "MANDATE_EXCEEDED",
            ),
            Self::Idempotency {
                status,
                message,
                code,
            } => (status, message, "invalid_request_error", code),
            Self::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "missing or invalid API key".to_owned(),
                "authentication_error",
                "UNAUTHORIZED",
            ),
            Self::Forbidden(message) | Self::Guardrail { message, .. } => (
                StatusCode::FORBIDDEN,
                message,
                "permission_error",
                "FORBIDDEN",
            ),
            Self::Conflict(message) => (
                StatusCode::CONFLICT,
                message,
                "invalid_request_error",
                "CONFLICT",
            ),
            Self::Upstream {
                status,
                message,
                body,
            } => match body {
                // Upstream already speaks this format — Anthropic's error object carries
                // `error` just like OpenAI's — so its own answer is passed through.
                Some(body) if body.get("error").is_some() => {
                    return (status, Json(body)).into_response();
                }
                _ => (status, message, "api_error", "UPSTREAM_ERROR"),
            },
            Self::PoolBusy => {
                return (
                    StatusCode::TOO_MANY_REQUESTS,
                    [("retry-after", "1".to_owned())],
                    Json(anthropic_error(
                        "the service is briefly saturated; retry after a moment",
                        "overloaded_error",
                        "POOL_BUSY",
                    )),
                )
                    .into_response();
            }
            Self::SettlementUnconfirmed => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Financial closure is not confirmed. Check the charge receipt and retain the original Idempotency-Key.".to_owned(),
                "api_error",
                "SETTLEMENT_UNCONFIRMED",
            ),
            Self::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error".to_owned(),
                "api_error",
                "INTERNAL_ERROR",
            ),
        };
        (status, Json(anthropic_error(&message, kind, code))).into_response()
    }
}

/// The OpenAI error object.
fn error_response(
    status: StatusCode,
    message: &str,
    kind: &str,
    code: &str,
    param: Option<&'static str>,
) -> Response {
    let body = json!({
        "error": {
            "message": message,
            "type": kind,
            "param": param,
            "code": code,
        }
    });
    (status, Json(body)).into_response()
}

/// The Anthropic error envelope: `{"type": "error", "error": {…}}`, with oxsum's
/// own code kept on `error.code` — extra fields do not disturb an Anthropic SDK.
fn anthropic_error(message: &str, kind: &str, code: &str) -> Value {
    json!({
        "type": "error",
        "error": {
            "type": kind,
            "message": message,
            "code": code,
        }
    })
}

#[cfg(test)]
mod tests {
    // The tests may unwrap: a panic here is a failing test, which is what a test is for.
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use http_body_util::BodyExt;

    async fn body_of(error: GatewayError) -> (StatusCode, Value) {
        let response = error.into_response();
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("collects the test's own body")
            .to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).expect("the error body is JSON"),
        )
    }

    #[tokio::test]
    async fn errors_carry_the_openai_shape() {
        let (status, body) = body_of(GatewayError::model_not_served("nope")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["type"], "invalid_request_error");
        assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
        assert_eq!(body["error"]["param"], "model");
        assert!(body["error"]["message"].as_str().unwrap().contains("nope"));
    }

    #[tokio::test]
    async fn a_refused_freeze_states_the_price_without_customer_balance() {
        let (status, body) = body_of(GatewayError::freeze_refused(2_000_000, Some(4_000))).await;
        assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(body["error"]["code"], "INSUFFICIENT_FUNDS");
        let message = body["error"]["message"].as_str().unwrap();
        assert!(message.contains("2000000"), "{message}");
        assert!(!message.contains("balance"), "{message}");
        assert!(message.contains("max_tokens"), "{message}");
    }

    #[tokio::test]
    async fn an_upstream_error_object_is_passed_through() {
        let upstream = json!({"error": {"message": "model overloaded", "type": "api_error"}});
        let (status, body) = body_of(GatewayError::upstream(
            StatusCode::BAD_GATEWAY,
            "upstream failed".to_owned(),
            Some(upstream.clone()),
        ))
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(body, upstream);
    }

    #[tokio::test]
    async fn an_upstream_failure_without_a_body_is_generated() {
        let (status, body) = body_of(GatewayError::upstream(
            StatusCode::BAD_GATEWAY,
            "no route".to_owned(),
            None,
        ))
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(body["error"]["code"], "UPSTREAM_ERROR");
        assert_eq!(body["error"]["message"], "no route");
    }

    #[tokio::test]
    async fn a_storage_failure_says_nothing_about_storage() {
        let (status, body) = body_of(GatewayError::Internal).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body["error"]["message"], "internal error");
    }

    /// `/v1/messages` answers in Anthropic's envelope: `type: "error"` wrapping an
    /// error object whose type is Anthropic's spelling, with oxsum's code kept.
    #[tokio::test]
    async fn errors_carry_the_anthropic_shape_on_the_messages_surface() {
        let response = GatewayError::model_not_served("nope").into_anthropic_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("collects the test's own body")
            .to_bytes();
        let body: Value = serde_json::from_slice(&bytes).expect("the error body is JSON");
        assert_eq!(body["type"], "error");
        assert_eq!(body["error"]["type"], "invalid_request_error");
        assert_eq!(body["error"]["code"], "VALIDATION_ERROR");

        // A rate-limit refusal keeps its headers and maps to `rate_limit_error`.
        let response = GatewayError::RateLimited {
            message: "slow down".to_owned(),
            code: "RATE_LIMITED",
            limit: 10,
            retry_after_secs: 7,
        }
        .into_anthropic_response();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok()),
            Some("7")
        );
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("collects the test's own body")
            .to_bytes();
        let body: Value = serde_json::from_slice(&bytes).expect("the error body is JSON");
        assert_eq!(body["error"]["type"], "rate_limit_error");
        assert_eq!(body["error"]["code"], "RATE_LIMITED");
    }
}
