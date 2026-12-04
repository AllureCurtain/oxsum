//! Financial usage helpers and the authenticated model catalog.
//! Agentgateway serves paid AI requests through the private ExtProc service.

pub(crate) mod billing;
pub(crate) mod error;
pub(crate) mod evidence;
pub(crate) mod models;
mod transport;
pub(crate) use transport::client;

use crate::AppState;
use axum::routing::get;
use axum::{Router, middleware};

pub(crate) const MANDATE_HEADER: &str = "x-oxsum-mandate";

/// The authenticated catalog on the management listener.
pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/models", get(models::models))
        .layer(middleware::from_fn_with_state(
            state,
            crate::auth::require_key_gateway,
        ))
}

#[cfg(test)]
mod tests {
    // The tests may unwrap: a panic here is a failing test, which is what a test is for.
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::config::{Config, Signup};
    use axum::body::Body;
    use axum::http::StatusCode;
    use http_body_util::BodyExt;
    use oxsum_core::Db;
    use serde_json::Value;
    use tower::ServiceExt;

    /// An app with no channel configured: the wallet is served, the gateway is not.
    fn wallet_only_app() -> Router {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://unused")
            .expect("the placeholder URL parses");
        crate::app(Db::from_pool(pool), Config::new(Signup::Invite, None))
    }

    #[tokio::test]
    async fn a_request_without_a_key_is_refused_in_openais_shape() {
        // The key is resolved before the database is reached, so this needs neither a connection
        // nor a channel: what it checks is that `/v1` answers in the format an OpenAI SDK parses.
        let response = wallet_only_app()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/v1/models")
                    .body(Body::empty())
                    .expect("the test's own request"),
            )
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let body = response
            .into_body()
            .collect()
            .await
            .expect("collects the body")
            .to_bytes();
        let body: Value = serde_json::from_slice(&body).expect("the error body is JSON");
        assert_eq!(body["error"]["type"], "authentication_error");
        assert_eq!(body["error"]["code"], "UNAUTHORIZED");
    }
}
