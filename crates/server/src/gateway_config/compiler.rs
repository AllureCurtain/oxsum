//! Deterministic compilation of one committed Business snapshot.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::SocketAddr;

use oxsum_core::gateway_config::{GatewayConfigSnapshot, GatewayRoute};
use oxsum_core::{ProviderDestinationPolicy, SecretKey};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Secret-bearing JSON. Debug output and serialization are deliberately not implemented.
pub struct CompiledGatewayConfig(pub(super) Vec<u8>);

impl CompiledGatewayConfig {
    /// Private deployment bytes, never suitable for an HTTP response or a log.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// Compile only the pinned schema. The processor endpoint must be a separate v2 service.
#[derive(Clone)]
pub struct GatewayConfigCompiler {
    listener: SocketAddr,
    processor: SocketAddr,
    processor_token: String,
    secret: SecretKey,
}

impl GatewayConfigCompiler {
    /// Configure private sockets and a dedicated alphanumeric processor token.
    pub fn try_new(
        listener: SocketAddr,
        processor: SocketAddr,
        token: &str,
        secret: SecretKey,
    ) -> io::Result<Self> {
        if !listener.ip().is_loopback()
            || !processor.ip().is_loopback()
            || listener.port() == 0
            || processor.port() == 0
            || listener == processor
            || token.len() < 32
            || !token.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Err(io::Error::other(
                "gateway compiler requires distinct loopback sockets and a dedicated token of at least 32 alphanumeric characters",
            ));
        }
        Ok(Self {
            listener,
            processor,
            processor_token: token.to_owned(),
            secret,
        })
    }

    /// Compile a private configuration without provider I/O or financial writes.
    pub fn compile(&self, snapshot: &GatewayConfigSnapshot) -> io::Result<CompiledGatewayConfig> {
        snapshot
            .policy
            .validate()
            .map_err(|_| invalid("invalid protection policy"))?;
        let mut routes = BTreeMap::<String, Vec<(String, u32)>>::new();
        let mut models = BTreeMap::new();
        for route in &snapshot.routes {
            validate_route(route)?;
            let name = backend_name(route);
            let key = self
                .secret
                .open(&route.api_key_sealed)
                .map_err(|_| invalid("cannot open gateway credential"))?;
            if key.is_empty() || key.chars().any(char::is_control) {
                return Err(invalid("invalid gateway credential"));
            }
            let provider = match route.protocol.as_str() {
                "openai" => "openAI",
                "anthropic" => "anthropic",
                "gemini" => "gemini",
                _ => return Err(invalid("unsupported gateway provider")),
            };
            models.insert(
                name.clone(),
                json!({
                    "name": name, "visibility": "internal", "provider": provider,
                    "params": {"model": route.upstream_model, "baseUrl": route.base_url},
                    "auth": {"key": key},
                    "requestHeaders": {"remove": ["x-oxsum-backend", "x-oxsum-processor-token"]},
                    "responseHeaders": {"set": {"x-oxsum-backend": route.channel_id.to_string()}},
                    "health": {"unhealthyExpression": "response.code in [429, 502, 503, 504]",
                        "eviction": {"consecutiveFailures": snapshot.policy.consecutive_failures,
                            "duration": format!("{}s", snapshot.policy.eviction_seconds)}},
                    "defaults": {"stream_options": {"include_usage": true}},
                    "overrides": {"stream_options": {"include_usage": true}}
                }),
            );
            routes
                .entry(route.public_model.clone())
                .or_default()
                .push((name, route.weight));
        }
        let mut fallback_map = BTreeMap::<String, Vec<String>>::new();
        for edge in &snapshot.fallbacks {
            fallback_map
                .entry(edge.model.clone())
                .or_default()
                .push(edge.fallback_model.clone());
        }
        // Validate configured graph independently of temporary credential availability.
        for name in fallback_map.keys() {
            expand(name, &fallback_map, &mut BTreeSet::new(), &mut Vec::new())?;
        }
        let mut virtual_models = Vec::new();
        let names: BTreeSet<_> = routes.keys().chain(fallback_map.keys()).collect();
        for name in names {
            if models.contains_key(name) {
                return Err(invalid("public model collides with an internal model"));
            }
            let routing = if fallback_map.contains_key(name) {
                // Preserve the stored list exactly; another model's fallbacks are
                // not implied permission to expand this requested model's routes.
                let chain: Vec<_> = std::iter::once(name.clone())
                    .chain(fallback_map[name].iter().cloned())
                    .collect();
                let targets: Vec<_> =
                    chain
                        .iter()
                        .enumerate()
                        .flat_map(|(priority, model)| {
                            routes.get(model).into_iter().flatten().map(
                                move |(backend, _)| json!({"model":backend,"priority":priority}),
                            )
                        })
                        .collect();
                if targets.is_empty() {
                    continue;
                }
                json!({"failover":{"targets":targets}})
            } else {
                let targets: Vec<_> = routes[name]
                    .iter()
                    .map(|(model, weight)| json!({"model":model,"weight":weight}))
                    .collect();
                json!({"weighted":{"targets":targets}})
            };
            virtual_models.push(json!({"name":name,"routing":routing}));
        }
        let mut limits = Vec::new();
        for (kind, limit) in [
            ("requests", snapshot.policy.requests_per_minute),
            ("tokens", snapshot.policy.tokens_per_minute),
        ] {
            if let Some(limit) = limit {
                limits.push(json!({"maxTokens":limit,"tokensPerFill":limit,"fillInterval":"60s","type":kind}));
            }
        }
        // Without an explicit key v1.8.0 rewrites the source file as YAML on startup.
        // Domain separation keeps this session key distinct from the gRPC credential.
        let mut session = Sha256::new();
        session.update(b"oxsum/agentgateway/session/v1\0");
        session.update(self.processor_token.as_bytes());
        let session_key: String = session
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let config = json!({
            "config":{"adminAddr":"off","statsAddr":"127.0.0.1:0","readinessAddr":"127.0.0.1:0",
                "session":{"key":session_key}},
            "gateways":{"default":{"port":self.listener.port(),"bindAddress":self.listener.ip().to_string()}},
            "llm": {"models": models.into_values().collect::<Vec<_>>(), "virtualModels": virtual_models,
                "policies": {
                    "localRateLimit":limits,
                    "retry":{"attempts":1,"backoff":"100ms","codes":[429,502,503,504],
                        "precondition":"request.method == 'GET' || request.method == 'HEAD'"},
                    "extProc": {
                        "host":self.processor.to_string(),"failureMode":"failClosed",
                        "metadataContext":{"agentgateway.dev.grpc_initial_metadata":{
                            "x-oxsum-processor-token":format!("'{}'",self.processor_token)}},
                        "processingOptions":{"requestHeaderMode":"send","responseHeaderMode":"send",
                            "requestBodyMode":"buffered","responseBodyMode":"fullDuplexStreamed",
                            "allowModeOverride":false}
                    }
                }
            }
        });
        serde_json::to_vec_pretty(&config)
            .map(CompiledGatewayConfig)
            .map_err(io::Error::other)
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::other(message)
}

fn validate_route(route: &GatewayRoute) -> io::Result<()> {
    if route.public_model.is_empty()
        || route.upstream_model.is_empty()
        || route.public_model.contains('*')
        || route.public_model.len() > 200
        || !(1..=1000).contains(&route.weight)
    {
        return Err(invalid("invalid gateway model or routing weight"));
    }
    ProviderDestinationPolicy::from_settings(&route.settings)
        .and_then(|policy| policy.endpoint(&route.base_url))
        .map_err(|_| invalid("invalid gateway destination policy"))?;
    Ok(())
}

fn backend_name(route: &GatewayRoute) -> String {
    format!(
        "oxsum-{}",
        Uuid::new_v5(&route.channel_id, route.upstream_model.as_bytes()).simple()
    )
}

fn expand(
    name: &str,
    edges: &BTreeMap<String, Vec<String>>,
    visiting: &mut BTreeSet<String>,
    result: &mut Vec<String>,
) -> io::Result<()> {
    if visiting.len() >= 16 || !visiting.insert(name.to_owned()) {
        return Err(invalid("cyclic or excessively deep gateway fallback graph"));
    }
    if result.iter().any(|item| item == name) {
        visiting.remove(name);
        return Ok(());
    }
    result.push(name.to_owned());
    if let Some(targets) = edges.get(name) {
        for target in targets {
            expand(target, edges, visiting, result)?;
        }
    }
    visiting.remove(name);
    Ok(())
}
