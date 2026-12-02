//! Translate validated HTTP fields and body frames to the Envoy v3 wire format.
use axum::http::{HeaderMap, HeaderName, HeaderValue};
use envoy_types::pb::envoy::config::core::v3 as core;
use envoy_types::pb::envoy::service::ext_proc::v3 as proto;
use envoy_types::pb::envoy::service::ext_proc::v3::processing_response::Response;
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

    pub fn replace(&self, headers: &HeaderMap) -> proto::HeaderMutation {
        proto::HeaderMutation {
            remove_headers: self.fields.keys().map(ToString::to_string).collect(),
            set_headers: headers
                .iter()
                .filter(|(name, _)| {
                    !matches!(
                        name.as_str(),
                        "transfer-encoding" | "connection" | "content-length"
                    )
                })
                .map(|(k, v)| field(k.as_str(), v.as_bytes()))
                .collect(),
        }
    }
}

pub(super) fn field(key: &str, raw: &[u8]) -> core::HeaderValueOption {
    core::HeaderValueOption {
        header: Some(core::HeaderValue {
            key: key.into(),
            raw_value: raw.to_vec(),
            ..Default::default()
        }),
        append_action: core::header_value_option::HeaderAppendAction::OverwriteIfExistsOrAdd.into(),
        ..Default::default()
    }
}

pub(super) fn headers(request: bool, mutation: proto::HeaderMutation) -> Response {
    let message = proto::HeadersResponse {
        response: Some(proto::CommonResponse {
            header_mutation: Some(mutation),
            ..Default::default()
        }),
    };
    if request {
        Response::RequestHeaders(message)
    } else {
        Response::ResponseHeaders(message)
    }
}

pub(super) fn body(request: bool, bytes: &[u8], end_of_stream: bool) -> Response {
    let streamed = proto::StreamedBodyResponse {
        body: bytes.to_vec(),
        end_of_stream,
        ..Default::default()
    };
    let mutation = proto::BodyMutation {
        mutation: Some(proto::body_mutation::Mutation::StreamedResponse(streamed)),
    };
    let message = proto::BodyResponse {
        response: Some(proto::CommonResponse {
            body_mutation: Some(mutation),
            ..Default::default()
        }),
    };
    if request {
        Response::RequestBody(message)
    } else {
        Response::ResponseBody(message)
    }
}
