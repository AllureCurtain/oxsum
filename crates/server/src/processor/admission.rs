//! Direct financial admission; no HTTP router, supplier request or protocol translation.
use crate::AppState;
use crate::billing::BillingEvent;
use crate::gateway::billing::request::{GatewayRequest, Surface};
use crate::gateway::billing::{self as relay, Turn};
use crate::gateway::error::GatewayError;
use crate::gateway::models;
use axum::http::{HeaderMap, StatusCode};
use oxsum_core::{ActingKey, OpenHold, Organization, Serving, hold_description, parse_presented};
use std::collections::HashSet;
use std::time::Instant;
use uuid::Uuid;
const MAX_FALLBACK_CHAIN: usize = 8;
const MANDATE_HEADER: &str = "x-oxsum-mandate";
const EXPERIMENT_HEADER: &str = "x-oxsum-experiment";

pub(super) struct Admitted {
    pub turn: Turn,
    pub routes: Vec<AdmittedRoute>,
    pub grants: String,
    pub body: serde_json::Value,
    pub stream: bool,
    pub request_id: String,
    pub freeze: i64,
    pub text_bound: i64,
    pub provider_reported: bool,
}

pub(super) struct AdmittedRoute {
    pub model: String,
    pub serving: Serving,
    pub grant: String,
    pub credential_id: Uuid,
    pub configured: oxsum_core::gateway_config::GatewayRoute,
}

#[allow(clippy::too_many_arguments)]
async fn reserve_turn(
    state: &AppState,
    wallet: &oxsum_core::Wallet,
    organization: &Organization,
    key: &ActingKey,
    request: &GatewayRequest,
    request_id: &str,
    primary: &Serving,
    primary_model: &str,
    access: &oxsum_core::ServingAccess,
    surface: Surface,
    fingerprint: &str,
    freeze: i64,
    description: &str,
    mandate: Option<&oxsum_core::PresentedMandate>,
    billing_terms: &oxsum_core::GatewayBillingTerms,
) -> Result<oxsum_core::GatewayAdmission, GatewayError> {
    let watch = OpenHold {
        hold_key: format!("req-{request_id}:hold"),
        tenant_id: organization.tenant_id.clone(),
        request_id: request_id.to_owned(),
        model: primary_model.to_owned(),
        channel: primary.channel.clone(),
        price_version: primary.version,
        input_price: primary.price.input_price_per_million,
        output_price: primary.price.output_price_per_million,
        freeze_minor: freeze,
        key_id: Some(key.key_id),
        mandate_id: mandate.map(|m| m.verified.mandate_id),
        end_user: request.attribution.end_user.clone(),
        service_tier: request.attribution.service_tier.clone(),
        tags: request.attribution.tags.clone(),
        sweep_attempts: 0,
        last_error: None,
        dead_at: None,
    };
    let operation = oxsum_core::NewOperation {
        operation_id: Uuid::parse_str(request_id).map_err(|_| {
            oxsum_core::WalletError::InvalidInput("invalid server request id".into())
        })?,
        organization_id: organization.id,
        key_id: Some(key.key_id),
        surface: surface.operation_name().to_owned(),
        // The HTTP claim owns explicit replay. Independent identical bodies
        // must never share a durable operation or recover each other's watch.
        fingerprint: format!("{fingerprint}/{request_id}"),
        bound_minor: freeze,
        model: primary_model.to_owned(),
        channel: Some(primary.channel.clone()),
        customer_id: None,
        terms_version: Some(primary.version),
    };
    crate::baseline::record("admission_transaction_begin", request_id, None);
    match wallet
        .admit_gateway_with_terms(
            &state.db,
            key,
            &watch,
            &operation,
            access,
            description,
            &state.instance_id,
            crate::today(),
            mandate,
            Some(billing_terms),
        )
        .await
    {
        Ok(admission) => {
            crate::baseline::record("admitted", request_id, None);
            Ok(admission)
        }
        Err(oxsum_core::WalletError::InsufficientFunds) => {
            state
                .db
                .notify_credit_limit_exceeded(organization.id, wallet)
                .await;
            Err(GatewayError::freeze_refused(freeze, request.max_tokens))
        }
        Err(error) => Err(error.into()),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn admit(
    state: &AppState,
    organization: &Organization,
    key: &ActingKey,
    mut request: GatewayRequest,
    request_id: &str,
    headers: &HeaderMap,
    surface: Surface,
    bound_fingerprint: &str,
) -> Result<Admitted, GatewayError> {
    // The turn's OTLP span (issue #224): created once the model is known,
    // held by the settlement plan so it stays open until the charge is
    // written — a streamed turn's span outlives this function by exactly the
    // relay plus its ledger write. It is never entered: `Span::record` works
    // on the handle alone, and holding the guard across awaits would leave
    // the span current on whatever task next polls this thread. The
    // `gen_ai.usage.*` fields land at settle time, when counts exist.
    let turn_span = tracing::info_span!(
        "gen_ai.turn",
        gen_ai.operation.name = surface.gen_ai_operation(),
        gen_ai.system = surface.protocol(),
        gen_ai.request.model = request.model.as_str(),
        gen_ai.usage.input_tokens = tracing::field::Empty,
        gen_ai.usage.output_tokens = tracing::field::Empty,
    );
    let requested_model = request.model.clone();
    let compatible = |s: &Serving| match surface {
        Surface::OpenAi | Surface::Anthropic => {
            matches!(
                s.protocol.as_str(),
                "openai" | "anthropic" | "gemini" | "bedrock" | "vertex" | "azure"
            )
        }
        Surface::Responses | Surface::Embeddings => {
            matches!(
                s.protocol.as_str(),
                "openai" | "gemini" | "azure" | "vertex"
            )
        }
        Surface::Gemini { .. } => matches!(s.protocol.as_str(), "gemini" | "vertex"),
        Surface::Images | Surface::Audio | Surface::AudioSpeech | Surface::Rerank => {
            matches!(s.protocol.as_str(), "openai" | "azure")
        }
    };
    let policy_selection = state.db.billing_policy_selection(organization.id).await?;
    let access = state
        .db
        .serving_access(organization.id, Some(key.key_id))
        .await?;
    if !access.allows_model(&requested_model) {
        return Err(GatewayError::Forbidden(
            "the caller cannot access the requested model".into(),
        ));
    }
    // Validate the original name and channel even when an experiment will
    // choose a different model. An experiment is never an authority grant.
    let (original_candidates, original_upstream) =
        models::servings_named(state, &requested_model, &access).await?;
    if !access.allows_path(&requested_model, original_upstream.as_deref()) {
        return Err(GatewayError::Forbidden(
            "the caller cannot access the resolved model".into(),
        ));
    }
    if !original_candidates.is_empty()
        && !original_candidates.iter().any(|route| {
            access.allows_channel(route.channel_id)
                && compatible(route)
                && route.price.mode == surface.billing_mode()
        })
    {
        return Err(GatewayError::model_not_served(&requested_model));
    }
    // The experiment opt-in (issue #509): `X-Oxsum-Experiment` names an open
    // experiment of the organization, and the variant its weighted pick lands
    // on rewrites the model the rest of admission resolves — a variant is just
    // a model name plus a weight, resolved through the same `servings_named`
    // and priced like any request, so the served model still carries the whole
    // bill's proof. The binding (`{id, variant}`) is what the settlement and
    // the usage row record, so a report can group spend by variant. An
    // unknown or ended name resolves the plain model instead — an experiment
    // is a routing hint, never an admission gate.
    let experiment: Option<oxsum_core::ExperimentBinding> =
        match headers.get(EXPERIMENT_HEADER).and_then(|v| v.to_str().ok()) {
            Some(name) => match state.db.experiment_named(organization.id, name).await? {
                Some(experiment) => {
                    match oxsum_core::pick_variant(&experiment.variants, rand::random::<f64>()) {
                        Some(variant) => {
                            request.model = variant.model.clone();
                            Some(oxsum_core::ExperimentBinding {
                                experiment_id: experiment.id,
                                variant: variant.model.clone(),
                            })
                        }
                        None => None,
                    }
                }
                None => None,
            },
            None => None,
        };
    let requested_upstream = original_upstream.clone();
    let (servings, discount) = tokio::join!(
        async {
            if request.model == requested_model {
                Ok((original_candidates, original_upstream))
            } else {
                models::servings_named(state, &request.model, &access).await
            }
        },
        state.db.discount_percent(organization.id, &request.model),
    );
    let (candidates, upstream_model) = servings?;
    if !access.allows_path(&request.model, upstream_model.as_deref()) {
        return Err(GatewayError::Forbidden(
            "the caller cannot access the selected model".into(),
        ));
    }
    request.upstream_model = upstream_model;
    // The fallback chain this model may serve under (issue #500): resolved at
    // admission alongside everything else, capped and de-duplicated so a
    // misconfigured `a→b→a` cannot cycle. The requested model leads, each
    // configured fallback follows in position order, and a name already in the
    // chain is dropped — `set_fallbacks` refuses a self-loop at write time, but
    // a multi-hop cycle (`a→b→c→a`) only closes at resolve time.
    let mut model_chain: Vec<String> = vec![request.model.clone()];
    let mut seen: HashSet<String> = [request.model.clone()].into_iter().collect();
    for fallback in state
        .db
        .fallbacks_for(&request.model)
        .await?
        .into_iter()
        .take(MAX_FALLBACK_CHAIN)
    {
        if seen.insert(fallback.clone()) {
            model_chain.push(fallback);
        }
    }
    let discount_percent = discount?.map(i64::from);
    if let Some(rpm) = access.requests_per_minute
        && rpm > 0
        && let Err(limited) = state
            .rate_limiter
            .admit(organization.id, rpm as u32, Instant::now())
    {
        crate::metrics::rate_limited(&state.metrics, "gateway");
        return Err(GatewayError::RateLimited {
            message: format!("the organization's tier is limited to {rpm} requests per minute"),
            code: "RATE_LIMITED",
            limit: i64::from(rpm),
            retry_after_secs: limited.retry_after.as_secs(),
        });
    }
    // The key's rolling-minute request allowance is consumed at admission, before
    // any money moves: a refused request never reaches the wallet. A client retry
    // is a new request (the id is minted here), so it rightly spends another slot.
    if let Some(rpm) = key.requests_per_minute
        && rpm > 0
        && let Err(limited) = state
            .rate_limiter
            .admit(key.key_id, rpm as u32, Instant::now())
    {
        crate::metrics::rate_limited(&state.metrics, "gateway");
        return Err(GatewayError::RateLimited {
            message: format!("this API key is limited to {rpm} requests per minute"),
            code: "RATE_LIMITED",
            limit: i64::from(rpm),
            retry_after_secs: limited.retry_after.as_secs(),
        });
    }
    // A presented spend mandate is verified before it may constrain anything:
    // the signature checks against the key's public half, so a blob that fails
    // any step — base64, JSON, the Ed25519 verify — is `invalid_mandate` and the
    // turn is refused before a hold is taken (issue #262). The window and cap
    // checks run later, inside `hold_for_key`'s lock, where the committed sum
    // they are judged against is read.
    let mandate = match headers.get(MANDATE_HEADER).and_then(|v| v.to_str().ok()) {
        Some(blob) => {
            // No configured secret means no key ever carried a seed, so a
            // presented mandate cannot verify — `invalid_mandate`, the same
            // refusal any other unverifiable blob takes.
            let secret = state.config.secret().ok_or(GatewayError::InvalidMandate)?;
            let verifying = state
                .db
                .mandate_verifying_key(&key.key_id, secret)
                .await?
                .ok_or(GatewayError::InvalidMandate)?;
            Some(parse_presented(blob, &verifying).ok_or(GatewayError::InvalidMandate)?)
        }
        None => None,
    };
    let model_permitted = |model: &str, upstream: Option<&str>| -> bool {
        access.allows_path(model, upstream)
            && mandate
                .as_ref()
                .and_then(|m| m.verified.models.as_ref())
                .is_none_or(|names| {
                    names.iter().any(|name| name == model)
                        && upstream.is_none_or(|target| names.iter().any(|name| name == target))
                })
    };
    if !model_permitted(&requested_model, requested_upstream.as_deref())
        || !model_permitted(&request.model, request.upstream_model.as_deref())
    {
        return Err(GatewayError::Forbidden(
            "the mandate does not allow this model path".into(),
        ));
    }
    // Resolve every allowed route before freezing. The opt-in Chat bridge widens
    // protocol compatibility only; channel, model and mandate authority still
    // apply independently to every supplier target.
    let candidates: Vec<Serving> = candidates
        .into_iter()
        .filter(|serving| compatible(serving) && serving.price.mode == surface.billing_mode())
        .collect();
    let candidates: Vec<Serving> = candidates
        .into_iter()
        .filter(|serving| {
            access.allows_channel(serving.channel_id)
                && model_permitted(&request.model, serving.upstream_model.as_deref())
        })
        .collect();
    // One model's resolved routes: the ordered servings a request naming it may
    // take, plus the upstream name its channels relay (its own alias
    // resolution, `None` for a direct name). The attempt loop walks these in
    // chain order — every route of the requested model first, then each
    // fallback's in turn (issue #500).
    struct ModelRoutes {
        /// The served name — what the settlement's `servedModel` records.
        model: String,
        /// The upstream name this model's channels relay, when it is an alias.
        /// The channels serving the name, in attempt order.
        ordered: Vec<Serving>,
    }
    // The requested model leads its own route order, exactly as it always has.
    // The routing-health window (issue #499): the pick folds what upstream has
    // done lately into each serving's effective weight — a slow channel counts
    // as a fraction, an erroring one is skipped for its cool-down.
    let mut model_routes: Vec<ModelRoutes> = vec![ModelRoutes {
        model: request.model.clone(),
        ordered: candidates,
    }];
    // Each fallback resolves independently through `servings_named`: its own
    // channels, its own alias target, its own route order. A fallback the
    // caller may not reach is skipped at resolve time — the chain narrows to
    // the permitted models, so the attempt loop never sees a route it must not
    // serve. A fallback with no servable route on this surface contributes
    // nothing and is skipped the same way.
    for model in model_chain.iter().skip(1) {
        if !model_permitted(model, None) {
            tracing::info!(model = %model, request_model = %request.model,
                "fallback model denied by the caller's constraints; skipped");
            continue;
        }
        let (servings, upstream_model) = models::servings_named(state, model, &access).await?;
        if !model_permitted(model, upstream_model.as_deref()) {
            continue;
        }
        let ordered: Vec<Serving> = servings
            .into_iter()
            .filter(|serving| compatible(serving) && serving.price.mode == surface.billing_mode())
            .filter(|serving| {
                access.allows_channel(serving.channel_id)
                    && model_permitted(model, serving.upstream_model.as_deref())
            })
            .collect();
        if ordered.is_empty() {
            continue;
        }
        model_routes.push(ModelRoutes {
            model: model.clone(),
            ordered,
        });
    }
    // The customer sale terms this turn prices under (issue #600, wired by
    // #603): when a sale book's schedule names this customer and model, the
    // resolved `SalePriceSnapshot` *replaces* the wholesale channel catalog —
    // the customer charge itemizes its `terms.price`, its `discount_percent`
    // is the customer's whole deal, and its digest is what the settlement's
    // `sale` block commits. `resolve_sale_gate` (issue #1052) draws the line
    // `resolve_sale_price` blurred: a business that runs schedules sells only
    // what they cover — a priced-but-uncovered model is refused here rather
    // than billed wholesale — while a deployment with no schedule at all is
    // wholesale-only and every priced model serves.
    let sale = match state
        .db
        .resolve_sale_gate(
            access.business_id,
            organization.id,
            &request.model,
            crate::today_at(),
        )
        .await
    {
        Ok(oxsum_core::SaleGate::Priced(snapshot)) => {
            let canonical = oxsum_core::canonical_sale_snapshot(&snapshot).map_err(|error| {
                tracing::error!(%error, "canonicalizing the resolved sale snapshot failed");
                GatewayError::upstream(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "the resolved sale terms are unreadable".to_owned(),
                    None,
                )
            })?;
            let digest = oxsum_core::sale_snapshot_hash(&canonical).to_hex();
            Some(relay::SalePricing {
                price: snapshot.terms.price.price().clone(),
                discount_percent: snapshot.terms.discount_percent,
                digest,
            })
        }
        Ok(oxsum_core::SaleGate::NotCovered) => {
            return Err(GatewayError::model_not_served(&request.model));
        }
        Ok(oxsum_core::SaleGate::Wholesale) => None,
        Err(error) => return Err(error.into()),
    };
    // A sale-priced turn may not fall back across models: the snapshot binds
    // the served name's terms, and a different model's rates are a different
    // deal — D04's "otherwise refuses that hop". Same-model failover still
    // works: the chain narrows to the requested model's routes only.
    if sale.is_some() && model_routes.len() > 1 {
        model_routes.truncate(1);
    }
    let provider_reported = policy_selection.applies_to(surface.upstream_path(), request.stream)
        && policy_selection.policy.as_ref().is_some_and(|p| {
            matches!(
                p.implementation.as_str(),
                "provider-reported-text-v1" | "provider-reported-text-v2"
            )
        });
    if provider_reported {
        request.validate_provider_text()?;
        model_routes.truncate(1);
        model_routes[0].ordered.retain(|s| s.protocol == "openai");
        model_routes[0].ordered.truncate(1);
        if model_routes[0].ordered.is_empty() {
            return Err(GatewayError::model_not_served(&request.model));
        }
    }
    let adapter = oxsum_core::adapter_for_endpoint(surface.protocol(), surface.upstream_path())
        .ok_or(GatewayError::Internal)?;
    let snapshot = state.db.gateway_config_snapshot().await?;
    let mut grants = String::new();
    let key_models = state.db.key_model_allowlist(key.key_id).await?;
    for model in &mut model_routes {
        model.ordered.retain(|serving| {
            let key_allows = key_models.as_ref().is_none_or(|names| {
                names.contains(&model.model)
                    && serving
                        .upstream_model
                        .as_ref()
                        .is_none_or(|up| names.contains(up))
            });
            let configured: Vec<_> = snapshot
                .routes
                .iter()
                .filter(|route| {
                    route.public_model == model.model
                        && route.channel_id == serving.channel_id
                        && route.upstream_model
                            == serving.upstream_model.as_deref().unwrap_or(&model.model)
                })
                .collect();
            if !key_allows {
                return false;
            }
            for route in &configured {
                grants.push('|');
                grants.push_str(&crate::gateway_config::route_grant(route));
                grants.push('|');
                if provider_reported {
                    break;
                }
            }
            !configured.is_empty()
        });
    }
    model_routes.retain(|model| !model.ordered.is_empty());
    if model_routes.is_empty() {
        return Err(GatewayError::model_not_served(&request.model));
    }
    // The discount was resolved above, beside the servings: the
    // turn settles under the percent in force when it started, whatever the
    // rows do later — the snapshot the settlement description writes
    // (issue #158).
    let texts: Vec<&str> = request.texts.iter().map(String::as_str).collect();
    // The freeze is the conservative bound across every route a failover could
    // land on: the dearest candidate's upper bound, and `max_tokens` forwards
    // at the tightest ceiling so no route can bill what its own price would
    // not have covered. A token-array request already counted its input —
    // `counted_input` is that exact figure, not a text estimate (issue #170).
    // The bound spans every model in the chain, not only the requested one: a
    // failover may land on a fallback's dearest route, so the freeze reserves
    // the dearest serving across the whole chain and `max_tokens` forwards at
    // the tightest output ceiling any route could bill under (issue #500).
    // On a sale-priced turn the reserved figure comes from the sale's own
    // rates — the chain is already narrowed to its model.
    let text_bound = request
        .counted_input
        .unwrap_or_else(|| oxsum_core::input_upper_bound(&texts));
    let freeze = model_routes
        .iter()
        .flat_map(|r| &r.ordered)
        .map(|serving| {
            let price = sale.as_ref().map_or(&serving.price, |sale| &sale.price);
            let input = request.media.input_bound(price, text_bound)?;
            price
                .estimate_minor(
                    input,
                    request.max_tokens,
                    request.attribution.service_tier.as_deref(),
                )
                .map_err(GatewayError::from)
        })
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .max()
        .unwrap_or(0);
    let input_bound = model_routes
        .iter()
        .flat_map(|r| &r.ordered)
        .map(|serving| {
            request.media.input_bound(
                sale.as_ref().map_or(&serving.price, |sale| &sale.price),
                text_bound,
            )
        })
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .max()
        .unwrap_or(text_bound);
    let output_bound = model_routes
        .iter()
        .flat_map(|routes| routes.ordered.iter())
        .map(|serving| {
            let provider_bound = serving.price.output_upper_bound(request.max_tokens)?;
            let customer_bound = sale.as_ref().map_or(Ok(provider_bound), |sale| {
                sale.price.output_upper_bound(request.max_tokens)
            })?;
            Ok::<_, oxsum_core::WalletError>(provider_bound.min(customer_bound))
        })
        .collect::<Result<Vec<i64>, _>>()?
        .into_iter()
        .min()
        .unwrap_or(0);
    let billing_terms = oxsum_core::GatewayBillingTerms {
        business_id:access.business_id,
        organization_id:organization.id,
        operation_id:Uuid::parse_str(request_id).map_err(|_| oxsum_core::WalletError::InvalidInput("invalid request identity".into()))?,
        key_id:key.key_id,
        hold_key:format!("req-{request_id}:hold"),
        estimator:"agentgateway-reported-client-usage-v1/media-full-context-hold".into(),
        version: 1,
        surface: surface.upstream_path().into(),
        stream: request.stream,
        arithmetic_version: "credit-1e6-ceil-discount-cap-v1".into(),
        policy_applies: policy_selection.applies_to(surface.upstream_path(), request.stream),
        selection: policy_selection,
        sale_digest: sale.as_ref().map(|s| s.digest.clone()),
        discount_percent: sale.as_ref().map_or(discount_percent, |s| Some(s.discount_percent)),
        requested_model: requested_model.clone(),
        output_bound,
        ceiling_minor: freeze,
        routes: model_routes.iter().flat_map(|model| model.ordered.iter().map(|route| {
            let mut price = sale.as_ref().map_or(&route.price,|s| &s.price).clone();
            price.upstream = None;
            for rule in &mut price.rules { rule.price.upstream = None; }
            oxsum_core::BillingRouteTerms { channel_id: route.channel_id, channel: route.channel.clone(), price_version: route.version, model: model.model.clone(), upstream_model: route.upstream_model.clone(), price }
        })).collect(),
        arithmetic: "integer-credit-1e6; sum dimensions then discount, one ceiling division, cap at admission ceiling".into(),
    };
    // The token-window allowance is judged at admission, after the bounds that
    // price the turn are known but before any hold is taken (issue #203): the
    // check is `window-actual + this estimate`, where the estimate is the same
    // input bound plus output bound the freeze prices — so a turn admitted here
    // can never settle more than the window already granted it. A refused turn
    // writes nothing: the durable window moves only when a settle lands.
    if let Some(tpm) = key.tokens_per_minute
        && tpm > 0
    {
        let estimate = input_bound.saturating_add(output_bound);
        let (settled, retry_after) = state.db.tpm_window(key.key_id).await?;
        if settled + estimate > i64::from(tpm) {
            crate::metrics::rate_limited(&state.metrics, "gateway");
            return Err(GatewayError::RateLimited {
                message: format!(
                    "this API key is limited to {tpm} tokens per minute \
                     ({settled} settled, this request needs up to {estimate})"
                ),
                code: "TOKENS_PER_MINUTE",
                limit: i64::from(tpm),
                retry_after_secs: retry_after,
            });
        }
    }
    // Tag-scoped buckets bound the key on top of the plain window (issue #209):
    // the turn's `metadata` picks which buckets it lands in, and each is checked
    // `window-actual + estimate ≤ cap` against the same estimate the plain window
    // used. A full per-value bucket refuses only the turns carrying that value —
    // the other values' buckets stay open.
    if let Some(scopes) = &key.tokens_per_minute_scopes {
        let estimate = input_bound.saturating_add(output_bound);
        for (tag, scope) in scopes {
            let tag_scope = oxsum_core::TagScope {
                tag: tag.clone(),
                scope: scope.clone(),
            };
            let Some(name) = tag_scope.scope_name(&request.attribution.tags) else {
                continue;
            };
            let (settled, retry_after) = state.db.tpm_window_scoped(key.key_id, &name).await?;
            if settled + estimate > scope.cap() {
                crate::metrics::rate_limited(&state.metrics, "gateway");
                return Err(GatewayError::RateLimited {
                    message: format!(
                        "this API key is limited to {} tokens per minute on tag \
                         {tag} ({settled} settled, this request needs up to {estimate})",
                        scope.cap()
                    ),
                    code: "TOKENS_PER_MINUTE",
                    limit: scope.cap(),
                    retry_after_secs: retry_after,
                });
            }
        }
    }
    // The intended route: the requested model's leading channel — what the
    // watch row and the live event name, and what a swept turn's settlement
    // records. A failover reroutes the turn before it settles, so the bill
    // always names the channel that answered.
    let primary = &model_routes[0].ordered[0];
    let primary_model = &model_routes[0].model;
    request.upstream_model = primary.upstream_model.clone();

    // The guardrail pipeline's pre_call (issue #502): the turn's policies —
    // the channel's binding, the key's `requiredPolicies`, and a presented
    // mandate's narrowed subset — judge the request's texts before any money
    // moves. A `Block` refuses before the hold is taken, so a blocked request
    // costs nothing and writes only the `refused` marker; a `Flag` is
    // collected to land on the settlement. The policies resolve per request —
    // two indexed reads — so a rule the org writes or binds takes effect on
    // the next call, never on a restart.
    let mandate_policies = match &mandate {
        Some(m) => {
            state
                .db
                .mandate_required_policies(m.verified.mandate_id)
                .await?
        }
        None => Vec::new(),
    };
    let mut guardrails = state
        .guardrails_for(
            &primary.channel,
            key.key_id,
            key.required_policies.as_deref().unwrap_or(&[]),
            &mandate_policies,
        )
        .await?;
    for serving in model_routes.iter().flat_map(|m| &m.ordered) {
        for rule in state
            .guardrails_for(
                &serving.channel,
                key.key_id,
                key.required_policies.as_deref().unwrap_or(&[]),
                &mandate_policies,
            )
            .await?
        {
            if !guardrails
                .iter()
                .any(|existing| existing.name() == rule.name())
            {
                guardrails.push(rule);
            }
        }
    }
    let policy_names: Vec<String> = guardrails
        .iter()
        .map(|policy| policy.name().to_owned())
        .collect();
    for routes in &model_routes {
        for serving in &routes.ordered {
            crate::gateway::evidence::preflight(&crate::gateway::evidence::RouteEvidence {
                request: request_id,
                channel: &serving.channel,
                requested_model: &requested_model,
                served_model: &routes.model,
                upstream_model: serving.upstream_model.as_deref(),
                service_tier: request.attribution.service_tier.as_deref(),
                experiment_variant: experiment.as_ref().map(|binding| binding.variant.as_str()),
                price: sale.as_ref().map_or(&serving.price, |sale| &sale.price),
                policies: &policy_names,
            })?;
        }
    }
    let mut pending_flags: Vec<oxsum_core::SettlementGuardrailOwned> = Vec::new();
    if !guardrails.is_empty() {
        let ctx = oxsum_core::RequestContext {
            organization_id: organization.id,
            key_id: key.key_id,
            model: &request.model,
            texts: &request.texts,
            end_user: request.attribution.end_user.as_deref(),
            channel: &primary.channel,
        };
        for policy in &guardrails {
            match policy.evaluate_request(&ctx).await {
                oxsum_core::Verdict::Allow => {}
                oxsum_core::Verdict::Flag { policy, reason } => {
                    pending_flags.push(oxsum_core::SettlementGuardrailOwned {
                        policy,
                        verdict: "flagged",
                        reason,
                        phase: "pre_call",
                        streamed: false,
                    });
                }
                oxsum_core::Verdict::Block { policy, reason } => {
                    // A blocked turn never takes a hold: refuse now, and the
                    // `refused` marker records it like every other admission
                    // refusal so the billing page sees the policy's verdict.
                    let message = format!("guardrail {policy} refused the request: {reason}");
                    pending_flags.push(oxsum_core::SettlementGuardrailOwned {
                        policy,
                        verdict: "blocked",
                        reason,
                        phase: "pre_call",
                        streamed: false,
                    });
                    return Err(GatewayError::Guardrail {
                        message,
                        notes: pending_flags,
                    });
                }
            }
        }
    }

    let wallet = state.tenants.get(&organization.tenant_id).await?;
    let description = hold_description(request_id, primary_model, freeze)?;
    // Authority, quota, wallet and recovery identity are one admission commit.
    let admission = reserve_turn(
        state,
        &wallet,
        organization,
        key,
        &request,
        request_id,
        primary,
        primary_model,
        &access,
        surface,
        bound_fingerprint,
        freeze,
        &description,
        mandate.as_ref(),
        &billing_terms,
    )
    .await?;
    let wallet_held = admission.wallet_minor > 0;
    let subscription = admission.subscription;
    let operation = Some((admission.operation, true));
    // The hold's landing is the turn's first phase boundary on the OTLP span:
    // span-start → this event is admission+freeze, this → the settle event is
    // relay (issue #224). `in_scope` logs the event *on* the span without making
    // it current — the handle still is not entered.
    turn_span.in_scope(|| {
        tracing::info!(oxsum.hold.freeze_minor = freeze, "hold taken");
    });

    // Only request-attributed cost leaves through the consumption credential.

    let operation_ctx = operation
        .as_ref()
        .map(|(operation, _)| relay::OperationContext {
            operation_id: operation.operation_id,
            lease_owner: state.instance_id.clone(),
        });
    let mut turn = Turn::new(
        state.db.clone(),
        state.tenants.clone(),
        wallet.clone(),
        request_id,
        primary_model,
        request.upstream_model.clone(),
        primary,
        freeze,
        discount_percent,
        request.texts.clone(),
        &organization.tenant_id,
        state.billing.clone(),
        key.key_id,
        request.attribution.clone(),
        adapter,
        state.metrics.clone(),
        turn_span,
        mandate,
        subscription,
        sale,
        wallet_held,
        organization.id,
        guardrails.clone(),
        operation_ctx,
    );
    if provider_reported {
        turn.enable_provider_recovery(billing_terms.provider_stream());
        let route = snapshot
            .routes
            .iter()
            .find(|r| {
                r.public_model == request.model
                    && r.channel_id == primary.channel_id
                    && r.upstream_model
                        == primary.upstream_model.as_deref().unwrap_or(&request.model)
            })
            .ok_or(GatewayError::Internal)?;
        let attempt = state
            .db
            .begin_recovery_attempt(
                billing_terms.operation_id,
                &state.instance_id,
                &oxsum_core::usage_recovery::RecoveryDispatch {
                    route_index: 0,
                    serving: primary,
                    credential_id: route.credential_id,
                    stored: request.stored_completion(),
                    experiment: experiment.as_ref(),
                },
                state.config.secret().ok_or(GatewayError::Internal)?,
            )
            .await;
        let attempt = match attempt {
            Ok(attempt) => attempt,
            Err(error) => {
                turn.provider_terminal("upstream_error");
                turn.settle(
                    oxsum_core::SettlementKind::UpstreamError,
                    relay::Charge::Nothing,
                    Some("dispatch evidence unavailable"),
                )
                .await;
                return Err(error.into());
            }
        };
        turn.note_winning_attempt(attempt);
    } else {
        turn.start_heartbeat();
    }
    turn.note_requested_model(&requested_model);
    // The pre_call flags the pipeline collected land on the settlement — the
    // turn proceeded under them, and the v11 description records which rules
    // saw the request (issue #502).
    for flag in pending_flags {
        turn.note_guardrail(flag);
    }
    // The experiment binding rides the turn to its settlement and usage row
    // (issue #509): `{id, variant}` on the v13 description and the row's
    // `usage_details`, so a report groups spend by variant.
    if let Some(binding) = &experiment {
        turn.note_experiment(binding.clone());
    }
    // The dashboard's live section sees the turn from here: the hold is taken, upstream is
    // next. Best-effort — a missed event is a missed live update, not lost state.
    crate::metrics::hold(&state.metrics, &primary.channel, &request.model);
    let _ = state.billing.send(BillingEvent::TurnStarted {
        key_id: key.key_id,
        tenant_id: organization.tenant_id.clone(),
        request_id: request_id.to_owned(),
        model: request.model.clone(),
        channel: primary.channel.clone(),
        freeze_minor: freeze,
    });
    request.upstream_model = None;
    let forwarded = request.forwarded(output_bound);
    let mut routes = Vec::new();
    for model in model_routes {
        for serving in model.ordered {
            for route in snapshot.routes.iter().filter(|r| {
                r.public_model == model.model
                    && r.channel_id == serving.channel_id
                    && r.upstream_model == serving.upstream_model.as_deref().unwrap_or(&model.model)
            }) {
                routes.push(AdmittedRoute {
                    model: model.model.clone(),
                    serving: serving.clone(),
                    grant: crate::gateway_config::route_grant(route),
                    credential_id: route.credential_id,
                    configured: route.clone(),
                });
                if provider_reported {
                    break;
                }
            }
        }
    }
    Ok(Admitted {
        turn,
        routes,
        grants,
        body: forwarded,
        stream: request.stream,
        request_id: request_id.to_owned(),
        freeze,
        text_bound,
        provider_reported,
    })
}
