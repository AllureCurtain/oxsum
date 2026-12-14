//! Translate validated HTTP fields and body frames to the Envoy v3 wire format.
use axum::http::{HeaderMap, HeaderName, HeaderValue};
use envoy_types::pb::envoy::config::core::v3 as core;
use envoy_types::pb::envoy::service::ext_proc::v3 as proto;
use envoy_types::pb::envoy::service::ext_proc::v3::processing_response::Response;
use envoy_types::pb::envoy::r#type::v3::HttpStatus;
use tonic::Status;

pub(super) struct Headers {
    pub fields: HeaderMap,
    pub pseudo: std::collections::HashMap<String, String>,
}

impl Headers {
    pub fn read(head: proto::HttpHeaders) -> Result<Self, Status> {
        let mut fields = HeaderMap::new();
        let mut pseudo = std::collections::HashMap::new();
        for h in head.headers.unwrap_or_default().headers {
            let value = if h.raw_value.is_empty() {
                h.value.as_bytes()
            } else {
                &h.raw_value
            };
            if h.key.starts_with(':') {
                let text = std::str::from_utf8(value)
                    .map_err(|_| Status::invalid_argument("invalid pseudo header"))?;
                if pseudo.insert(h.key, text.to_owned()).is_some() {
                    return Err(Status::invalid_argument("duplicate pseudo header"));
                }
            } else {
                let name = HeaderName::from_bytes(h.key.as_bytes())
                    .map_err(|_| Status::invalid_argument("invalid header name"))?;
                let value = HeaderValue::from_bytes(value)
                    .map_err(|_| Status::invalid_argument("invalid header value"))?;
                fields.append(name, value);
            }
        }
        Ok(Self { fields, pseudo })
    }
}

pub(super) fn field(key: &str, raw: &[u8]) -> core::HeaderValueOption {
    let mut header = core::HeaderValue::default();
    header.key = key.into();
    header.raw_value = raw.to_vec();
    let mut option = core::HeaderValueOption::default();
    option.header = Some(header);
    option.append_action =
        core::header_value_option::HeaderAppendAction::OverwriteIfExistsOrAdd.into();
    option
}

pub(super) fn immediate(
    code: i32,
    fields: Vec<core::HeaderValueOption>,
    body: Vec<u8>,
) -> Response {
    let mut status = HttpStatus::default();
    status.code = code;
    let mut headers = proto::HeaderMutation::default();
    headers.set_headers = fields;
    let mut message = proto::ImmediateResponse::default();
    message.status = Some(status);
    message.headers = Some(headers);
    message.body = body;
    Response::ImmediateResponse(message)
}

pub(super) fn headers(request: bool, mutation: proto::HeaderMutation) -> Response {
    let mut common = proto::CommonResponse::default();
    common.header_mutation = Some(mutation);
    let mut message = proto::HeadersResponse::default();
    message.response = Some(common);
    if request {
        Response::RequestHeaders(message)
    } else {
        Response::ResponseHeaders(message)
    }
}

fn body_message(
    headers: Option<proto::HeaderMutation>,
    mutation: proto::body_mutation::Mutation,
) -> proto::BodyResponse {
    let mut body = proto::BodyMutation::default();
    body.mutation = Some(mutation);
    let mut common = proto::CommonResponse::default();
    common.header_mutation = headers;
    common.body_mutation = Some(body);
    let mut message = proto::BodyResponse::default();
    message.response = Some(common);
    message
}

pub(super) fn request_body(headers: proto::HeaderMutation, bytes: Vec<u8>) -> Response {
    Response::RequestBody(body_message(
        Some(headers),
        proto::body_mutation::Mutation::Body(bytes),
    ))
}

pub(super) fn response_body(bytes: Vec<u8>, end_of_stream: bool) -> Response {
    let mut streamed = proto::StreamedBodyResponse::default();
    streamed.body = bytes;
    streamed.end_of_stream = end_of_stream;
    Response::ResponseBody(body_message(
        None,
        proto::body_mutation::Mutation::StreamedResponse(streamed),
    ))
}
