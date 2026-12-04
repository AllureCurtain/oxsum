//! One direct Hold/Settle exchange in the client's wire protocol.
use super::limits::Activity;
use super::{admission, wire};
use crate::AppState;
use crate::gateway::billing::request::Surface;
use crate::gateway::billing::{Charge, tail};
use crate::gateway::error::GatewayError;
use axum::body;
use axum::http::StatusCode;
use axum::response::IntoResponse as _;
use envoy_types::pb::envoy::extensions::filters::http::ext_proc::v3::processing_mode::BodySendMode;
use envoy_types::pb::envoy::service::ext_proc::v3 as proto;
use envoy_types::pb::envoy::service::ext_proc::v3::processing_request::Request as Input;
use envoy_types::pb::envoy::service::ext_proc::v3::processing_response::Response as Output;
use envoy_types::pb::envoy::r#type::v3::HttpStatus;
use oxsum_core::{Claim, SettlementKind};
use serde_json::{Value, json};
use tokio::sync::mpsc::Sender;
use tonic::{Status, Streaming};
use uuid::Uuid;

const MAX_BODY: usize = 16 * 1024 * 1024;
type InputStream = Streaming<proto::ProcessingRequest>;

async fn send(tx: &Sender<proto::ProcessingResponse>, response: Output) -> Result<(), Status> {
    tx.send(proto::ProcessingResponse {
        response: Some(response),
        ..Default::default()
    })
    .await
    .map_err(|_| Status::cancelled("proxy disconnected"))
}
async fn next(input: &mut InputStream, activity: &Activity) -> Result<Input, Status> {
    let frame = input
        .message()
        .await?
        .and_then(|m| m.request)
        .ok_or_else(|| Status::cancelled("proxy stream ended"))?;
    activity.touch();
    Ok(frame)
}
async fn refuse(tx: &Sender<proto::ProcessingResponse>, error: GatewayError) -> Result<(), Status> {
    let (head, body) = error.into_response().into_parts();
    let bytes = body::to_bytes(body, MAX_BODY)
        .await
        .map_err(|_| Status::internal("error encoding failed"))?;
    send(
        tx,
        Output::ImmediateResponse(proto::ImmediateResponse {
            status: Some(HttpStatus {
                code: i32::from(head.status.as_u16()),
            }),
            headers: Some(proto::HeaderMutation {
                set_headers: head
                    .headers
                    .iter()
                    .map(|(k, v)| wire::field(k.as_str(), v.as_bytes()))
                    .collect(),
                ..Default::default()
            }),
            body: bytes.to_vec(),
            ..Default::default()
        }),
    )
    .await
}
fn surface(path: &str) -> Result<(Surface, Option<&str>), GatewayError> {
    let kind = match path {
        "/v1/chat/completions" => Surface::OpenAi,
        "/v1/messages" => Surface::Anthropic,
        "/v1/responses" => Surface::Responses,
        "/v1/images/generations" => Surface::Images,
        "/v1/audio/transcriptions" => Surface::Audio,
        "/v1/embeddings" => Surface::Embeddings,
        "/v1/rerank" => Surface::Rerank,
        _ => {
            if let Some(target) = path.strip_prefix("/v1beta/models/")
                && let Some((model, action)) = target.split_once(':')
                && !model.is_empty()
                && matches!(action, "generateContent" | "streamGenerateContent")
            {
                return Ok((
                    Surface::Gemini {
                        streamed: action == "streamGenerateContent",
                    },
                    Some(model),
                ));
            }
            return Err(GatewayError::Invalid {
                message: "This endpoint has no admitted billing model".into(),
                param: None,
            });
        }
    };
    Ok((kind, None))
}

pub(super) async fn run(
    state: AppState,
    mut input: InputStream,
    tx: &Sender<proto::ProcessingResponse>,
    activity: &Activity,
) -> Result<(), Status> {
    let first = input
        .message()
        .await?
        .ok_or_else(|| Status::cancelled("missing request"))?;
    if first.observability_mode
        || !first.protocol_config.is_some_and(|c| {
            c.request_body_mode == BodySendMode::Buffered as i32
                && c.response_body_mode == BodySendMode::FullDuplexStreamed as i32
        })
    {
        return Err(Status::failed_precondition(
            "buffered request and duplex response required",
        ));
    }
    let Some(Input::RequestHeaders(head)) = first.request else {
        return Err(Status::invalid_argument("expected request headers"));
    };
    let headers = wire::Headers::read(head)?;
    let Some(path) = headers
        .pseudo
        .get(":path")
        .and_then(|p| p.parse::<axum::http::Uri>().ok())
    else {
        return refuse(tx, GatewayError::NotFound).await;
    };
    if headers.pseudo.get(":method").map(String::as_str) != Some("POST") {
        return refuse(tx, GatewayError::NotFound).await;
    }
    let (surface, path_model) = match surface(path.path()) {
        Ok(v) => v,
        Err(e) => return refuse(tx, e).await,
    };
    if ["authorization", "x-api-key", "x-goog-api-key"]
        .iter()
        .any(|name| headers.fields.get_all(*name).iter().count() > 1)
    {
        return refuse(tx, GatewayError::Unauthorized).await;
    }
    let presented = if headers.fields.contains_key("authorization") {
        crate::auth::bearer(&headers.fields)
    } else {
        ["x-api-key", "x-goog-api-key"]
            .iter()
            .find_map(|k| headers.fields.get(*k).and_then(|v| v.to_str().ok()))
    };
    let identity = match presented {
        Some(secret) => state.db.authenticate(secret).await,
        None => Ok(None),
    };
    let (organization, key) = match identity {
        Ok(Some(v)) => v,
        Ok(None) => return refuse(tx, GatewayError::Unauthorized).await,
        Err(e) => return refuse(tx, e.into()).await,
    };
    send(
        tx,
        wire::headers(
            true,
            proto::HeaderMutation {
                remove_headers: vec![
                    "authorization".into(),
                    "x-api-key".into(),
                    "x-goog-api-key".into(),
                    "cookie".into(),
                    "x-oxsum-backend".into(),
                    "x-oxsum-route".into(),
                    "x-oxsum-admitted-routes".into(),
                    "x-oxsum-processor-token".into(),
                    "x-oxsum-mandate".into(),
                    "x-oxsum-experiment".into(),
                    "idempotency-key".into(),
                ],
                ..Default::default()
            },
        ),
    )
    .await?;
    let Input::RequestBody(body) = next(&mut input, activity).await? else {
        return Err(Status::invalid_argument("expected buffered request"));
    };
    if body.body.len() > MAX_BODY || !body.end_of_stream {
        return Err(Status::resource_exhausted("request body bound"));
    }
    let (parsed, original_multipart) =
        match super::request::parse(&body.body, &headers.fields, surface, path_model).await {
            Ok(value) => value,
            Err(error) => return refuse(tx, error).await,
        };
    let fingerprint = oxsum_core::credential_fingerprint(
        key.key_id,
        &format!("{surface:?}"),
        path_model,
        &body.body,
    );
    let request_id = Uuid::new_v4().to_string();
    let claim = headers
        .fields
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok());
    if let Some(idempotency) = claim {
        match state
            .db
            .claim_request(organization.id, idempotency, &fingerprint, &request_id)
            .await
        {
            Ok(Claim::Fresh { .. }) => {}
            Ok(Claim::Mismatch) => return refuse(tx, GatewayError::idempotency_mismatch()).await,
            Ok(Claim::Replay {
                request_id,
                status,
                body,
            }) => {
                return send(
                    tx,
                    Output::ImmediateResponse(proto::ImmediateResponse {
                        status: Some(HttpStatus { code: status }),
                        headers: Some(proto::HeaderMutation {
                            set_headers: vec![
                                wire::field("content-type", b"application/json"),
                                wire::field("x-oxsum-request-id", request_id.as_bytes()),
                                wire::field("x-oxsum-replayed", b"true"),
                            ],
                            ..Default::default()
                        }),
                        body: serde_json::to_vec(&body)
                            .map_err(|_| Status::internal("replay encoding"))?,
                        ..Default::default()
                    }),
                )
                .await;
            }
            Ok(Claim::InFlight) => {
                return refuse(tx, GatewayError::idempotency_in_flight()).await;
            }
            Err(e) => return refuse(tx, e.into()).await,
        }
    }
    let mut admitted = match admission::admit(
        &state,
        &organization,
        &key,
        parsed,
        &request_id,
        &headers.fields,
        surface,
        &fingerprint,
    )
    .await
    {
        Ok(v) => v,
        Err(e) => {
            if let Some(key) = claim {
                let admitted = state
                    .db
                    .operation(
                        organization.id,
                        Uuid::parse_str(&request_id).map_err(|_| Status::internal("request id"))?,
                    )
                    .await;
                if matches!(admitted, Ok(None)) {
                    state
                        .db
                        .release_request(organization.id, key)
                        .await
                        .map_err(|_| Status::internal("claim release failed"))?;
                }
            }
            return refuse(tx, e).await;
        }
    };
    if surface == Surface::Responses
        && let Some(options) = admitted
            .body
            .get_mut("stream_options")
            .and_then(Value::as_object_mut)
    {
        options.remove("include_usage");
    }
    if surface == Surface::OpenAi {
        if admitted.stream {
            admitted.body["stream_options"] = json!({"include_usage":true});
        } else if let Some(obj) = admitted.body.as_object_mut() {
            obj.remove("stream_options");
        }
    }
    let bytes = match original_multipart {
        Some(bytes) => bytes,
        None => serde_json::to_vec(&admitted.body)
            .map_err(|_| Status::internal("request encoding failed"))?,
    };
    send(
        tx,
        Output::RequestBody(proto::BodyResponse {
            response: Some(proto::CommonResponse {
                header_mutation: Some(proto::HeaderMutation {
                    set_headers: vec![wire::field(
                        "x-oxsum-admitted-routes",
                        admitted.grants.as_bytes(),
                    )],
                    remove_headers: vec!["content-length".into()],
                }),
                body_mutation: Some(proto::BodyMutation {
                    mutation: Some(proto::body_mutation::Mutation::Body(bytes)),
                }),
                ..Default::default()
            }),
        }),
    )
    .await?;
    let Input::ResponseHeaders(head) = next(&mut input, activity).await? else {
        return Err(Status::invalid_argument("expected response headers"));
    };
    let empty = head.end_of_stream;
    let response = wire::Headers::read(head)?;
    let status: StatusCode = response
        .pseudo
        .get(":status")
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| Status::invalid_argument("missing status"))?;
    admitted.turn.note_response_status(status);
    let backend = response
        .fields
        .get("x-oxsum-backend")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| Uuid::parse_str(v).ok());
    let route = response
        .fields
        .get("x-oxsum-route")
        .and_then(|v| v.to_str().ok());
    if let Some(selected) = admitted
        .routes
        .iter()
        .find(|r| Some(r.serving.channel_id) == backend && Some(r.grant.as_str()) == route)
    {
        if let Err(error) = state
            .db
            .note_gateway_outcome(&selected.configured, Some(status.as_u16()), 0, false)
            .await
        {
            tracing::warn!(%error, "gateway credential health update failed");
        }
        let serving = &selected.serving;
        let model = &selected.model;
        admitted
            .turn
            .reroute(serving, model, serving.upstream_model.clone());
        admitted.turn.note_attempts(1);
        if !admitted.provider_reported {
            let attempt = state
                .db
                .record_gateway_attempt(
                    Uuid::parse_str(&request_id).map_err(|_| Status::internal("request id"))?,
                    &serving.channel,
                    selected.credential_id,
                    serving.upstream_model.as_deref().unwrap_or(model),
                    &serving.protocol,
                )
                .await
                .map_err(|_| Status::internal("attempt evidence failed"))?;
            admitted.turn.note_winning_attempt(attempt);
        }
    } else if status.is_success() {
        admitted
            .turn
            .settle(
                SettlementKind::UpstreamError,
                Charge::Nothing,
                Some("missing backend attribution"),
            )
            .await;
        return refuse(tx, GatewayError::Internal).await;
    }
    if !status.is_success() || empty {
        admitted
            .turn
            .settle(
                SettlementKind::UpstreamError,
                Charge::Nothing,
                Some("upstream refusal"),
            )
            .await;
        return refuse(
            tx,
            GatewayError::upstream(
                if status.is_success() {
                    StatusCode::BAD_GATEWAY
                } else {
                    status
                },
                "The provider did not complete this request".into(),
                None,
            ),
        )
        .await;
    }
    let mutation = proto::HeaderMutation {
        remove_headers: vec![
            "x-oxsum-backend".into(),
            "x-oxsum-route".into(),
            "x-oxsum-admitted-routes".into(),
            "x-oxsum-processor-token".into(),
            "set-cookie".into(),
            "content-length".into(),
        ],
        set_headers: vec![
            wire::field("x-oxsum-request-id", admitted.request_id.as_bytes()),
            wire::field(
                "x-oxsum-freeze-minor",
                admitted.freeze.to_string().as_bytes(),
            ),
        ],
    };
    if admitted.stream {
        send(tx, wire::headers(false, mutation.clone())).await?;
    }
    let adapter = admitted
        .turn
        .adapter()
        .ok_or_else(|| Status::internal("missing adapter"))?;
    let mut events = tail::Events::default();
    let mut reported = crate::gateway::billing::reported_stream::Decoder::default();
    let mut terminal = tail::Tail::default();
    let mut whole = Vec::new();
    let mut terminated = false;
    loop {
        let Input::ResponseBody(chunk) = next(&mut input, activity).await? else {
            return Err(Status::invalid_argument("expected response body"));
        };
        if !chunk.body.is_empty() {
            admitted.turn.note_first_byte();
        }
        let mut outgoing = Vec::new();
        if admitted.stream {
            let mut rest = chunk.body.as_slice();
            while !rest.is_empty() {
                let Some(event) = events.next(&mut rest).map_err(Status::data_loss)? else {
                    continue;
                };
                if admitted.provider_reported {
                    let mut raw = event.as_ref();
                    if let Some(decoded) = reported.next(&mut raw).map_err(Status::data_loss)? {
                        admitted
                            .turn
                            .checkpoint_provider_stream(&reported.observed)
                            .await
                            .map_err(|_| Status::internal("usage checkpoint failed"))?;
                        if decoded.done {
                            admitted.turn.provider_terminal("answered");
                        }
                    }
                }
                terminated |= admitted.turn.observe(&event);
                if terminal
                    .forward(&event, tail::success(&event, adapter))
                    .map_err(Status::data_loss)?
                {
                    outgoing.extend_from_slice(&event);
                }
            }
        } else {
            if whole.len() + chunk.body.len() > MAX_BODY {
                return Err(Status::resource_exhausted("response body bound"));
            }
            whole.extend_from_slice(&chunk.body);
        }
        if chunk.end_of_stream || (terminated && !adapter.closing_frame().is_empty()) {
            if admitted.stream
                && (events.incomplete() || (!terminated && !adapter.closing_frame().is_empty()))
            {
                return Err(Status::data_loss("incomplete stream"));
            }
            if !admitted.stream {
                let value: Value = serde_json::from_slice(&whole)
                    .map_err(|_| Status::data_loss("invalid provider JSON"))?;
                if admitted.provider_reported {
                    admitted.turn.note_provider_evidence(&value);
                }
                if let Some(usage) = adapter.usage(&value) {
                    admitted.turn.note_usage(usage);
                }
                admitted.turn.note_text(&adapter.answer_text(&value));
            }
            admitted.turn.note_upstream_end();
            if admitted.turn.evaluate_guardrails(admitted.stream).await {
                admitted
                    .turn
                    .settle(
                        SettlementKind::Refused,
                        Charge::Nothing,
                        Some("response blocked by guardrail"),
                    )
                    .await;
                return refuse(
                    tx,
                    GatewayError::Forbidden("The response was withheld by a guardrail".into()),
                )
                .await;
            }
            let (kind, charge) = admitted.turn.closing();
            let result = admitted.turn.settle(kind, charge, None).await;
            if !result.is_success() {
                if !admitted.stream {
                    return refuse(
                        tx,
                        GatewayError::upstream(
                            StatusCode::BAD_GATEWAY,
                            "The response has no confirmed billable usage".into(),
                            None,
                        ),
                    )
                    .await;
                }
                return Err(Status::aborted("financial closure unconfirmed"));
            }
            if let Some(key) = claim
                && !admitted.stream
                && whole.len() <= 64 * 1024
            {
                let value: Value =
                    serde_json::from_slice(&whole).map_err(|_| Status::internal("replay JSON"))?;
                state
                    .db
                    .complete_request(organization.id, key, i32::from(status.as_u16()), &value)
                    .await
                    .map_err(|_| Status::internal("replay persistence"))?;
            }
            if admitted.stream {
                outgoing.extend_from_slice(&terminal.release());
            } else {
                outgoing = whole;
            }
            if !admitted.stream {
                send(tx, wire::headers(false, mutation)).await?;
            }
            send(tx, wire::body(false, &outgoing, true)).await?;
            return Ok(());
        }
        if admitted.stream {
            send(tx, wire::body(false, &outgoing, false)).await?;
        }
    }
}
