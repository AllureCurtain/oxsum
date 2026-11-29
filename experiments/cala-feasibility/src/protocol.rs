//! Narrow local HTTP fixture: real durable operations with a scripted supplier.
use crate::flow::{Request, Service};
use crate::proof;
use anyhow::{Context, Result, ensure};
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing};
use serde_json::{Value, json};
use std::convert::Infallible;
use std::time::{Duration, Instant};
use uuid::Uuid;

pub(crate) async fn serve(service: Service, port: u16) -> Result<()> {
    let workers = service.clone();
    let worker = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if let Err(error) = crate::recover(&workers).await {
                eprintln!("recovery worker: {error:#}");
            }
        }
    });
    let router = Router::new()
        .route("/readyz", routing::get(|| async { StatusCode::OK }))
        .route("/v1/chat/completions", routing::post(handle))
        .with_state(service);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    worker.abort();
    Ok(())
}
async fn handle(State(s): State<Service>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    match admit(&s,&headers,&body).await {
        Ok((r,true))=>Json(json!({"replayed":true,"operation":r.id(),"charge":s.confirm(&r).await.ok().and_then(|o|o.charge)})).into_response(),
        Ok((r,false))=>respond(s,r,body["stream"]==true).await,
        Err(error)=> {
            let text=error.to_string();
            let status=if text.contains("authentication") {StatusCode::UNAUTHORIZED} else if text.contains("conflict") {StatusCode::CONFLICT} else {StatusCode::SERVICE_UNAVAILABLE};
            (status,Json(json!({"error":text}))).into_response()
        }
    }
}
async fn admit(s: &Service, headers: &HeaderMap, body: &Value) -> Result<(Request, bool)> {
    let token = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .context("authentication")?;
    let customer: Uuid = sqlx::query_scalar("SELECT customer FROM cf_api_keys WHERE digest=$1")
        .bind(proof::digest(token.as_bytes()))
        .fetch_optional(s.ledger.pool())
        .await?
        .context("authentication")?;
    ensure!(
        body["model"] == "baseline-chat"
            && body["max_tokens"] == 64
            && body["stream"].is_boolean()
            && body["messages"].is_array(),
        "unsupported fixture request"
    );
    let key = headers
        .get("idempotency-key")
        .context("missing operation key")?
        .to_str()?
        .to_owned();
    let r = Request {
        customer,
        key,
        hold: 1024,
        price: 1,
        quantity: 192,
        input_digest: proof::digest(&serde_json::to_vec(body)?),
    };
    let prior = s.reserve(&r).await?;
    if prior.state == "closed" {
        s.confirm(&r).await?;
        return Ok((r, true));
    }
    let changed=sqlx::query("UPDATE cf_operations SET state='dispatched',lease_until=now()+interval '30 seconds' WHERE id=$1 AND state='admitted'")
        .bind(r.id()).execute(s.ledger.pool()).await?.rows_affected();
    ensure!(changed == 1, "SETTLEMENT_UNCONFIRMED");
    // The simulated supplier independently records acceptance exactly where it executes.
    sqlx::query("INSERT INTO cf_provider_receipts(operation,quantity) VALUES ($1,192)")
        .bind(r.id())
        .execute(s.ledger.pool())
        .await?;
    Ok((r, false))
}
async fn finish(s: &Service, r: &Request) -> Result<()> {
    sqlx::query(
        "UPDATE cf_operations SET state='checkpoint',usage=192 WHERE id=$1 AND state='dispatched'",
    )
    .bind(r.id())
    .execute(s.ledger.pool())
    .await?;
    let result = s.close(r, "usage").await;
    s.confirm(r)
        .await
        .with_context(|| format!("SETTLEMENT_UNCONFIRMED: {result:?}"))?;
    Ok(())
}
fn frame(id: Uuid, choices: Value, usage: Value) -> Bytes {
    Bytes::from(format!(
        "data: {}\n\n",
        json!({"id":format!("chatcmpl-{id}"),"object":"chat.completion.chunk","created":1795824000,"model":"baseline-chat","choices":choices,"usage":usage})
    ))
}
async fn respond(s: Service, r: Request, stream: bool) -> Response {
    let usage = json!({"prompt_tokens":128,"completion_tokens":64,"total_tokens":192});
    if !stream {
        return match finish(&s,&r).await {
            Ok(())=>Json(json!({"id":format!("chatcmpl-{}",r.id()),"object":"chat.completion","model":"baseline-chat","choices":[{"index":0,"message":{"role":"assistant","content":"OK"},"finish_reason":"stop"}],"usage":usage})).into_response(),
            Err(error)=>(StatusCode::SERVICE_UNAVAILABLE,Json(json!({"error":error.to_string()}))).into_response(),
        };
    }
    let body = async_stream::stream! {
        let start=Instant::now();
        yield Ok::<Bytes,Infallible>(frame(r.id(),json!([{"index":0,"delta":{"role":"assistant"},"finish_reason":null}]),Value::Null));
        for i in 0..100 {
            tokio::time::sleep_until((start+Duration::from_millis(200+i*40)).into()).await;
            yield Ok(frame(r.id(),json!([{"index":0,"delta":{"content":"x"},"finish_reason":null}]),Value::Null));
        }
        tokio::time::sleep_until((start+Duration::from_secs(5)).into()).await;
        match finish(&s,&r).await {
            Ok(())=>{
                yield Ok(frame(r.id(),json!([{"index":0,"delta":{},"finish_reason":"stop"}]),Value::Null));
                yield Ok(frame(r.id(),json!([]),usage));
                yield Ok(Bytes::from_static(b"data: [DONE]\n\n"));
            },
            Err(error)=>yield Ok(Bytes::from(format!("data: {}\n\n",json!({"error":error.to_string()})))),
        }
    };
    (
        [("content-type", "text/event-stream")],
        Body::from_stream(body),
    )
        .into_response()
}
