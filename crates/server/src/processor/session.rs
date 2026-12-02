//! Drive one proxy exchange through the authenticated gateway route.
use std::net::SocketAddr;

use axum::Router;
use axum::body::{self, Body, Bytes};
use axum::http::{Request, StatusCode};
use axum::response::Response;
use envoy_types::pb::envoy::service::ext_proc::v3 as proto;
use envoy_types::pb::envoy::service::ext_proc::v3::processing_request::Request as Input;
use envoy_types::pb::envoy::service::ext_proc::v3::processing_response::Response as Output;
use envoy_types::pb::envoy::r#type::v3::HttpStatus;
use http_body_util::BodyExt;
use tokio::sync::mpsc::Sender;
use tonic::{Status, Streaming};
use tower::ServiceExt;

use super::{Activity, Dispatch, wire};

const MAX_INPUT: usize = 2 * 1024 * 1024;
type InputStream = Streaming<proto::ProcessingRequest>;
struct Sink<'a> {
    tx: &'a Sender<proto::ProcessingResponse>,
    activity: &'a Activity,
}

async fn send(out: &Sink<'_>, response: Output) -> Result<(), Status> {
    out.tx
        .send(proto::ProcessingResponse {
            response: Some(response),
            ..Default::default()
        })
        .await
        .map_err(|_| Status::cancelled("proxy disconnected"))?;
    out.activity.touch();
    Ok(())
}

async fn next(input: &mut InputStream) -> Result<Input, Status> {
    input
        .message()
        .await?
        .and_then(|message| message.request)
        .ok_or_else(|| Status::cancelled("proxy stream ended"))
}

async fn immediate(response: Response, out: &Sink<'_>) -> Result<(), Status> {
    let (head, body) = response.into_parts();
    let headers = proto::HeaderMutation {
        set_headers: head
            .headers
            .iter()
            .map(|(name, value)| wire::field(name.as_str(), value.as_bytes()))
            .collect(),
        ..Default::default()
    };
    let body = body::to_bytes(body, MAX_INPUT)
        .await
        .map_err(|_| Status::resource_exhausted("immediate response too large"))?;
    send(
        out,
        Output::ImmediateResponse(proto::ImmediateResponse {
            status: Some(HttpStatus {
                code: i32::from(head.status.as_u16()),
            }),
            headers: Some(headers),
            body: body.to_vec(),
            ..Default::default()
        }),
    )
    .await
}

pub(super) async fn run(
    app: Router,
    supplier: SocketAddr,
    relay_routes: bool,
    mut input: InputStream,
    tx: &Sender<proto::ProcessingResponse>,
    activity: &Activity,
) -> Result<(), Status> {
    let out = &Sink { tx, activity };
    let first = input
        .message()
        .await?
        .ok_or_else(|| Status::cancelled("missing request"))?;
    if first.observability_mode
        || !first
            .protocol_config
            .is_some_and(|c| c.request_body_mode == 4 && c.response_body_mode == 4)
    {
        return Err(Status::failed_precondition(
            "full duplex processing is required",
        ));
    }
    let Some(Input::RequestHeaders(head)) = first.request else {
        return Err(Status::invalid_argument("expected request headers"));
    };
    activity.touch();
    let empty = head.end_of_stream;
    let original = wire::Headers::read(head)?;
    let uri = original
        .pseudo
        .get(":path")
        .and_then(|path| path.parse::<axum::http::Uri>().ok())
        .filter(|uri| uri.scheme().is_none() && uri.authority().is_none())
        .ok_or_else(|| Status::invalid_argument("invalid gateway path"))?;
    let supported = matches!(
        uri.path(),
        "/v1/chat/completions" | "/v1/responses" | "/v1/messages" | "/v1/embeddings" | "/v1/rerank"
    ) || uri.path().starts_with("/v1beta/models/");
    if original.pseudo.get(":method").map(String::as_str) != Some("POST")
        || !supported
        || (!relay_routes && uri.path() != "/v1/chat/completions")
    {
        return Err(Status::invalid_argument("unsupported route"));
    }
    let mut body = Vec::new();
    if !empty {
        loop {
            let Input::RequestBody(chunk) = next(&mut input).await? else {
                return Err(Status::invalid_argument("expected request body"));
            };
            if chunk.body.len() > MAX_INPUT - body.len() {
                let mut response = Response::new(Body::empty());
                *response.status_mut() = StatusCode::PAYLOAD_TOO_LARGE;
                return immediate(response, out).await;
            }
            if !chunk.body.is_empty() {
                activity.touch();
            }
            body.extend_from_slice(&chunk.body);
            if chunk.end_of_stream {
                break;
            }
        }
    }
    let (dispatch, mut pending) = Dispatch::channel(supplier, relay_routes, activity.clone());
    let mut request = Request::post(uri)
        .extension(dispatch)
        .body(Body::from(body))
        .map_err(|_| Status::internal("invalid gateway request"))?;
    *request.headers_mut() = original.fields.clone();
    let answer = app.oneshot(request);
    tokio::pin!(answer);
    let call = tokio::select! {
        biased;
        Ok(response) = &mut answer => return immediate(response, out).await,
        call = pending.recv() => call.ok_or_else(|| Status::internal("missing admitted request"))?,
    };
    let body = call
        .request
        .body()
        .and_then(reqwest::Body::as_bytes)
        .ok_or_else(|| Status::internal("missing admitted body"))?;
    let mut mutation = original.replace(call.request.headers());
    let target = call.request.url();
    let path = match target.query() {
        Some(query) => format!("{}?{query}", target.path()),
        None => target.path().to_owned(),
    };
    mutation
        .set_headers
        .push(wire::field(":path", path.as_bytes()));
    mutation
        .set_headers
        .push(wire::field(":authority", supplier.to_string().as_bytes()));
    send(out, wire::headers(true, mutation)).await?;
    send(out, wire::body(true, body, true)).await?;

    let Input::ResponseHeaders(head) = next(&mut input).await? else {
        return Err(Status::invalid_argument("expected supplier headers"));
    };
    let empty = head.end_of_stream;
    let upstream = wire::Headers::read(head)?;
    let status: StatusCode = upstream
        .pseudo
        .get(":status")
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| Status::invalid_argument("missing supplier status"))?;
    activity.touch();
    let incoming = activity.clone();
    let stream = async_stream::stream! {
        if !empty {
            loop {
                match next(&mut input).await {
                    Ok(Input::ResponseBody(chunk)) => {
                        if !chunk.body.is_empty() { incoming.touch(); yield Ok(Bytes::from(chunk.body)); }
                        if chunk.end_of_stream { break; }
                    }
                    Ok(Input::ResponseTrailers(_)) => break,
                    Err(error) => { yield Err(error); break; }
                    _ => { yield Err(Status::invalid_argument("unexpected supplier frame")); break; }
                }
            }
        }
    };
    let mut response = axum::http::Response::new(reqwest::Body::wrap_stream(stream));
    *response.status_mut() = status;
    *response.headers_mut() = upstream.fields.clone();
    call.response
        .send(response.into())
        .map_err(|_| Status::cancelled("gateway request stopped"))?;
    let Ok(response) = answer.await;
    if empty || !response.status().is_success() {
        return immediate(response, out).await;
    }
    let (head, mut body) = response.into_parts();
    let mut mutation = upstream.replace(&head.headers);
    mutation
        .set_headers
        .push(wire::field(":status", head.status.as_str().as_bytes()));
    send(out, wire::headers(false, mutation)).await?;
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| Status::aborted("billing response interrupted"))?;
        if let Some(data) = frame.data_ref() {
            for chunk in data.chunks(64 * 1024) {
                send(out, wire::body(false, chunk, false)).await?;
            }
        } else if frame.is_trailers() {
            // v1.8 can mutate only supplier-originated trailers. The charge
            // receipt remains available by request ID for every streamed call.
            break;
        }
    }
    send(out, wire::body(false, &[], true)).await
}
