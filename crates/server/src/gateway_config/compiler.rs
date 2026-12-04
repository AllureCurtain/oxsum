//! Deterministic compilation of one committed Business snapshot.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::SocketAddr;

use oxsum_core::gateway_config::{GatewayConfigSnapshot, GatewayRoute};
use oxsum_core::{CloudProviderConfig, ProviderDestinationPolicy, SecretKey};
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
    internal: SocketAddr,
    stats: SocketAddr,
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
        if !processor.ip().is_loopback()
            || listener.port() == 0
            || processor.port() == 0
            || listener.port() == processor.port()
            || token.len() < 32
            || !token.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Err(io::Error::other(
                "gateway compiler requires a private processor and distinct sockets and a dedicated token of at least 32 alphanumeric characters",
            ));
        }
        let internal_port = [
            listener.port().checked_add(1),
            listener.port().checked_sub(1),
        ]
        .into_iter()
        .flatten()
        .find(|port| *port != 0 && *port != processor.port())
        .ok_or_else(|| invalid("no distinct private listener port"))?;
        Ok(Self {
            listener,
            processor,
            internal: SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), internal_port),
            stats: "127.0.0.1:0"
                .parse()
                .map_err(|_| invalid("invalid stats default"))?,
            processor_token: token.to_owned(),
            secret,
        })
    }

    /// Configure the private LLM hop, which makes proxy-generated errors observable to ExtProc.
    pub fn with_internal_listener(mut self, address: SocketAddr) -> io::Result<Self> {
        if !address.ip().is_loopback()
            || address.port() == 0
            || address.port() == self.listener.port()
            || address.port() == self.processor.port()
        {
            return Err(invalid(
                "internal LLM listener must be private and distinct",
            ));
        }
        self.internal = address;
        Ok(self)
    }

    /// Configure private Prometheus metrics without exposing supplier labels publicly.
    pub fn with_stats_listener(mut self, address: SocketAddr) -> io::Result<Self> {
        if !address.ip().is_loopback()
            || address.port() == 0
            || [
                self.listener.port(),
                self.processor.port(),
                self.internal.port(),
            ]
            .contains(&address.port())
        {
            return Err(invalid("stats listener must be private and distinct"));
        }
        self.stats = address;
        Ok(self)
    }

    /// Compile a private configuration without provider I/O or financial writes.
    pub fn compile(&self, snapshot: &GatewayConfigSnapshot) -> io::Result<CompiledGatewayConfig> {
        snapshot
            .policy
            .validate()
            .map_err(|_| invalid("invalid protection policy"))?;
        let mut routes = BTreeMap::<String, Vec<(String, u32)>>::new();
        let mut models = BTreeMap::new();
        let mut grants = BTreeMap::new();
        let mut pools = BTreeMap::<(String, Uuid), Vec<(String, u32)>>::new();
        for route in &snapshot.routes {
            validate_route(route)?;
            let name = backend_name(route);
            grants.insert(name.clone(), route_grant(route));
            let key = self
                .secret
                .open(&route.api_key_sealed)
                .map_err(|_| invalid("cannot open gateway credential"))?;
            if key.is_empty() || key.chars().any(char::is_control) {
                return Err(invalid("invalid gateway credential"));
            }
            let (provider, params) = compile_provider(route)?;
            models.insert(
                name.clone(),
                json!({
                    "name": name, "visibility": "internal", "provider": provider,
                    "params": params,
                    "auth": {"key": key},
                    "authorization": {"rules": [{"allow": format!("request.headers['x-oxsum-admitted-routes'].contains('|{}|')", route_grant(route))}]},
                    "requestHeaders": {"remove": ["x-oxsum-backend", "x-oxsum-processor-token", "x-oxsum-admitted-routes", "x-oxsum-route", "x-oxsum-route-seed"]},
                    "responseHeaders": {"set": {"x-oxsum-backend": route.channel_id.to_string(), "x-oxsum-route":route_grant(route)}},
                    "health": {"unhealthyExpression": "response.code in [401, 402, 403, 429] || response.code >= 500",
                        "eviction": {"consecutiveFailures": snapshot.policy.consecutive_failures,
                            "duration": format!("{}s", snapshot.policy.eviction_seconds)}}
                }),
            );
            routes
                .entry(route.public_model.clone())
                .or_default()
                .push((name.clone(), route.weight));
            pools
                .entry((route.public_model.clone(), route.channel_id))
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
        let mut scoped_weights = BTreeMap::new();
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
                let targets: Vec<_> = pools
                    .iter()
                    .filter(|((public, _), _)| public == name)
                    .map(|((public, channel), members)| {
                        let pool_name = format!(
                            "oxsum-pool-{}",
                            Uuid::new_v5(channel, public.as_bytes()).simple()
                        );
                        let targets: Vec<_> = members
                            .iter()
                            .map(|(model, _)| json!({"model":model,"priority":0}))
                            .collect();
                        virtual_models.push(
                            json!({"name":pool_name,"routing":{"failover":{"targets":targets}}}),
                        );
                        json!({"model":pool_name,"weight":members[0].1})
                    })
                    .collect();
                scoped_weights.insert(name.to_owned(), targets.clone());
                json!({"weighted":{"targets":targets}})
            };
            virtual_models.push(json!({"name":name,"routing":routing}));
        }
        super::scoped::restrict_weights(&mut virtual_models, &scoped_weights, snapshot)?;
        super::scoped::restrict_failovers(&mut virtual_models, &grants, &snapshot.business_id)?;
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
        let retry = json!({"attempts":1,"backoff":"100ms","codes":[429,502,503,504], "precondition":"request.method == 'GET' || request.method == 'HEAD'"});
        let ext_proc = json!({
            "host":self.processor.to_string(),"failureMode":"failClosed",
            "metadataContext":{"agentgateway.dev.grpc_initial_metadata":{
                "x-oxsum-processor-token":format!("'{}'",self.processor_token)}},
            "processingOptions":{"requestHeaderMode":"send","responseHeaderMode":"send",
                "requestBodyMode":"buffered","responseBodyMode":"fullDuplexStreamed", "allowModeOverride":false}
        });
        let config = json!({
            "config":{"adminAddr":"off","statsAddr":self.stats.to_string(),"readinessAddr":"127.0.0.1:0", "session":{"key":session_key}},
            "gateways":{
                "default":{"port":self.listener.port(),"bindAddress":self.listener.ip().to_string()},
                "models":{"port":self.internal.port(),"bindAddress":self.internal.ip().to_string()}
            },
            "routes":[{"name":"financial-ingress", "gateways":["default"],
                "backends":[{"host":self.internal.to_string()}],
                "policies":{"extProc":ext_proc,"retry":retry}}],
            "llm": {"gateways":["models"], "models": models.into_values().collect::<Vec<_>>(), "virtualModels": virtual_models,
                "policies": {"localRateLimit":limits, "retry":retry}}
        });
        serde_json::to_vec_pretty(&config)
            .map(CompiledGatewayConfig)
            .map_err(io::Error::other)
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::other(message)
}

fn compile_provider(route: &GatewayRoute) -> io::Result<(&'static str, serde_json::Value)> {
    let cloud = CloudProviderConfig::from_settings(&route.settings, &route.protocol)
        .map_err(|_| invalid("invalid gateway cloud provider settings"))?;
    let mut params = serde_json::Map::new();
    params.insert("model".into(), json!(route.upstream_model));
    params.insert("baseUrl".into(), json!(route.base_url));
    let provider = match route.protocol.as_str() {
        "openai" => "openAI",
        "anthropic" => "anthropic",
        "gemini" => "gemini",
        "bedrock" => {
            let cfg = cloud.ok_or_else(|| invalid("missing bedrock cloudProvider settings"))?;
            let region = cfg
                .aws_region
                .as_deref()
                .ok_or_else(|| invalid("missing bedrock awsRegion"))?;
            params.insert("awsRegion".into(), json!(region.trim()));
            if let Some(pref) = cfg.bedrock_endpoint_preference {
                params.insert("bedrockEndpointPreference".into(), json!(pref.as_str()));
            }
            "bedrock"
        }
        "vertex" => {
            let cfg = cloud.ok_or_else(|| invalid("missing vertex cloudProvider settings"))?;
            let region = cfg
                .vertex_region
                .as_deref()
                .ok_or_else(|| invalid("missing vertex vertexRegion"))?;
            let project = cfg
                .vertex_project
                .as_deref()
                .ok_or_else(|| invalid("missing vertex vertexProject"))?;
            params.insert("vertexRegion".into(), json!(region.trim()));
            params.insert("vertexProject".into(), json!(project.trim()));
            "vertex"
        }
        "azure" => {
            let cfg = cloud.ok_or_else(|| invalid("missing azure cloudProvider settings"))?;
            let resource = cfg
                .azure_resource_name
                .as_deref()
                .ok_or_else(|| invalid("missing azure azureResourceName"))?;
            let kind = cfg
                .azure_resource_type
                .ok_or_else(|| invalid("missing azure azureResourceType"))?;
            params.insert("azureResourceName".into(), json!(resource.trim()));
            params.insert("azureResourceType".into(), json!(kind.as_str()));
            if let Some(version) = cfg.azure_api_version.as_deref() {
                params.insert("azureApiVersion".into(), json!(version.trim()));
            }
            if let Some(project) = cfg.azure_project_name.as_deref() {
                params.insert("azureProjectName".into(), json!(project.trim()));
            }
            "azure"
        }
        _ => return Err(invalid("unsupported gateway provider")),
    };
    Ok((provider, serde_json::Value::Object(params)))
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
        Uuid::new_v5(
            &route.channel_id,
            format!(
                "{}/{}/{}",
                route.public_model, route.upstream_model, route.credential_id
            )
            .as_bytes()
        )
        .simple()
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

/// Bind admission to the exact current destination, credential and model configuration.
pub(crate) fn route_grant(route: &GatewayRoute) -> String {
    let bytes = json!([
        route.channel_id,
        route.credential_id,
        route.public_model,
        route.upstream_model,
        route.protocol,
        route.base_url,
        route.api_key_sealed,
        route.settings
    ])
    .to_string();
    let mut hash = Sha256::new();
    hash.update(b"oxsum/agentgateway/route-grant/v1\0");
    hash.update(bytes.as_bytes());
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}
