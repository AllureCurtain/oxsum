# Agentgateway Dataplane Refactor Specification

> **Branch:** `refactor/agentgateway-dataplane` (isolated worktree `.worktrees/agentgateway-dataplane`)  
> **Status:** Locked architecture & Phase 0 PoC baseline; ready for Phase 1–4 execution.  
> **Merge policy:** **Do NOT merge into `main`.** All work stays on `refactor/agentgateway-dataplane` until QA and the overseeing architect approve all phases.

---

## 1. Scope, Branch Discipline & Non-Negotiable Rules

1. **Workspace & Branch Isolation**
   - Execute exclusively inside `/Users/yao/dev/projects/oxsum/.worktrees/agentgateway-dataplane` on branch `refactor/agentgateway-dataplane`.
   - **Never commit on `main` and never merge into `main`.**
   - Keep commits clean, small, and logically split per step/phase. **Stop at the end of every Phase** and report for Architect Review before starting the next Phase.
2. **Repository Standards (`AGENTS.md`)**
   - Follow `AGENTS.md` strictly: Rust stable (MSRV `rust-version = "1.98"`), English-only code/comments/docs/commit messages.
   - Format via `scripts/fmt.sh` and verify with `scripts/fmt-check.sh` (never bare `cargo fmt`).
   - Run strict Clippy on changed crates: `cargo clippy -p oxsum-<crate> --all-targets -- -D warnings`.
   - Interface fields are contract-first via `crates/server/openapi.yaml`.
   - New environment variables must be added to `.env.example` and `docs/development.md` in the same change.
   - Money is **always** an integer in minor units (`1 credit = 1_000_000`), never floating point.
   - Cala tables are managed exclusively by Cala's pinned migrations; oxsum tables use `crates/core/migrations` and DDL runs only under `--migrate-only`.
   - Non-leaf modules only declare/re-export; implementations live in leaf modules, and every public item/module has `///`/`//!` docs (`missing_docs` lint).
3. **Local Container Runtime (Kiri)**
   - Docker Desktop has been replaced by **Kiri (`kiri 0.3.0`)**.
   - `/Users/yao/.kiri/bin/docker` provides drop-in `docker` (29.9.2) and `docker compose` (v5.8.0) compatibility.
   - Start the container engine with `kiri engine start` and PostgreSQL with `docker compose up -d`.
4. **Pinned Agentgateway Binary**
   - Pinned Agentgateway **v1.8.0** (`131238ca603537775c76456586825f280f00a32f`) is already installed at `/Users/yao/dev/projects/oxsum/.worktrees/agentgateway-tools/agentgateway` (can also be verified/reinstalled via `python3 scripts/agentgateway.py install`).
   - Shared Cargo target directory is configured automatically via `.worktrees/.cargo/config.toml`.

---

## 2. Locked Architectural Decisions

1. **Agentgateway v1.8.0 is the sole external AI data plane**
   - Agentgateway handles all customer-facing AI traffic: multi-protocol ingress and bidirectional translation, virtual model weighted/failover routing, passive health eviction, token rate limiting, upstream credential injection, and zero-downtime hot reload.
2. **Remove `rig-core` from the gateway data plane**
   - `rig-core 0.47.1`'s `Wire` trait is unidirectional client-side only (`CompletionRequest -> upstream HTTP` and `upstream response -> CompletionResponse`). It does not translate inbound client dialects back out to client SSE dialects.
   - Do **not** use Rig and do **not** hand-write a replacement protocol matrix. Agentgateway natively owns bidirectional protocol translation.
   - Remove `rig-core` from `crates/server/Cargo.toml` and delete `crates/server/src/gateway/rig.rs`.
3. **No legacy cargo-culting**
   - Preserve sound core foundations: Cala ledger (`crates/core/src/accounting/`), `financial_facts.rs`, `evidence.rs`, `crates/verify/`, multi-tenant commercial/customer/team/billing/payment/portal surfaces.
   - Mark superseded hand-written gateway forwarding/translation modules `#[deprecated]` during branch transition, and delete them cleanly once replaced and verified in Phase 2/4.
4. **Standard deployment topology**
   - **`Agentgateway + oxsum + PostgreSQL`** (Kiri / Compose compatible).

---

## 3. Phase 0 Empirical Findings on Pinned Agentgateway v1.8.0

All behaviors below were verified live against the pinned v1.8.0 binary and a Rust `tonic` + `envoy-types = 0.7.7` Envoy v3 `ExternalProcessor` probe:

### Verified v1.8.0 Configuration Schema Keys
- **Top-level `llm`:** `providers`, `models`, `virtualModels`, `policies`, `port`, `gateways`, `tls`, `pathPrefix`, `discovery`.
- **`llm.models[]`:** `name`, `provider` (`openAI`, `anthropic`, `gemini`, `vertex`, `bedrock`, `azure`, `copilot`, `custom`), `params` (`model`, `hostOverride`, `pathOverride`, `pathPrefix`), `auth`, `health` (`unhealthyExpression`, `eviction: {consecutiveFailures, duration}`), `responseHeaders`, `requestHeaders`, `promptCaching`, `backendTLS`.
- **`llm.virtualModels[]`:** `name`, `routing` (`weighted`, `failover: {targets: [{model, priority}]}`, `conditional`, `callout`).
- **`policies.ai.routes`:** `completions`, `messages`, `responses`, `embeddings`, `rerank`, `realtime`, `anthropicTokenCount`, `generateContent`, `geminiCountTokens`, `models`, `passthrough`, `detect`.
- **`policies.retry`:** `attempts`, `backoff`, `codes`, `precondition`, `condition`.

### Mandatory Implementation Constraints from Live Observations
1. **`extProc` sits on the client-facing side and executes once per client request**
   - Request frames arrive in the **client's original protocol** (before `ai` backend translation); response frames arrive in the **Agentgateway-translated client protocol**.
   - During internal `retry`/`failover` (observed 503 on primary -> 200 on secondary), `extProc` runs **only once** for the request, preventing duplicate holds or double charges.
2. **SSE `metadataContext` does NOT populate token counts (CRITICAL)**
   - On SSE streams, Agentgateway writes `usage` into the terminal client SSE JSON chunk, **but `metadataContext.filter_metadata` does NOT update with `inputTokens` / `outputTokens`**.
   - **Constraint:** `ExtProc v2` **MUST parse final `usage` from the client-protocol response body / terminal SSE frame** rather than relying solely on `metadataContext`. Configure `policies.ai.defaults` so streaming requests include usage (`stream_options: {"include_usage": true}`).
3. **`llm.virtualModels` request metadata & backend attribution (CRITICAL)**
   - Under `llm.virtualModels`, `metadataContext` is `{}` during the request phase and does not expose the winning concrete backend name on the response.
   - **Constraint:**
     - `ExtProc v2` **MUST parse `model` directly from the client request JSON body**.
     - `GatewayConfigCompiler` **MUST attach an internal response header** (e.g., `responseHeaders` adding `x-oxsum-backend: <channel_id>`) to every `llm.models[]` entry. `ExtProc v2` reads this header for upstream cost/audit attribution and strips it before releasing response headers to the client.
4. **Anthropic -> OpenAI translation dialect**
   - Agentgateway v1.8.0 translates Anthropic `/v1/messages` targeting an `openAI` provider into **OpenAI Responses API** (`input`, `max_output_tokens`, `instructions`), **not** Chat Completions. Do not hardcode `pathOverride: "/v1/chat/completions"` for generic `openAI` channels.
5. **Cross-protocol Anthropic cache TTL aggregation**
   - Native Anthropic -> Anthropic preserves `cache_creation: {ephemeral_5m_input_tokens, ephemeral_1h_input_tokens}`. Cross-protocol translation aggregates them into unified `cache_creation_input_tokens` / `cache_write_tokens` (while `providerInputTokens` keeps non-cached input). Price books and customer disclosures must state this explicitly.
6. **Zero-drop atomic hot reload**
   - Atomic file replacement (`tmp` + `rename`) reloads routes/models in place without interrupting in-flight SSE streams.

---

## 4. Target Three-Layer Architecture & Contracts

1. **Data Plane (`Agentgateway v1.8.0`)**
   - Ingress for OpenAI (`/v1/chat/completions`, `/v1/responses`, `/v1/embeddings`, `/v1/rerank`, `/v1/images/*`, `/v1/audio/*`), Anthropic (`/v1/messages`, `/v1/messages/count_tokens`), Gemini (`/v1beta/models/*`), and virtual models.
   - Bidirectional translation, weighted/failover routing, passive outlier eviction (`health`), token rate limiting (`localRateLimit` / `remoteRateLimit`), upstream auth injection.
2. **Financial Admission Hook (`oxsum ExtProc v2` in `crates/server/src/processor/`)**
   - Standalone Envoy v3 `ExternalProcessor` gRPC service calling `oxsum-core` directly (eliminating the `app.oneshot` loopback to legacy Axum chat handlers).
   - Request phase: authenticate customer `oxs-` key, extract `model`, lock published sale terms, compute conservative pre-call Hold (including multimodal upper bounds), return `ImmediateResponse` (401/402/403/429) on refusal with zero upstream calls, or commit Cala Hold, strip customer auth header, and release request.
   - Response phase: read & strip `x-oxsum-backend`, parse final `usage` from response body / terminal SSE chunk, execute Cala Settle (refunding unused hold) + write `financial_facts`/evidence, honor `OXSUM_GATEWAY_IDLE_SECS` / `OXSUM_GATEWAY_TOTAL_SECS`, and integrate with existing durable recovery worker on disconnect/abort.
3. **Control Plane & Commercial Core (`oxsum Core + Server + Portal`)**
   - **Pricing, quota/renewal & Failover boundary:** Operators configure virtual models, failover groups, eviction, rate limits, and sale books; customers transparently inspect published model prices, failover disclosures, quotas/key limits, balances, and receipts and choose usage/funding/renewal actions. Failover is restricted strictly to **pre-first-byte** retryable errors (`429`/`502`/`503`/`504`/connect failure); never retry a paid POST after stream start or uncertain timeout.
   - **Multimodal Hold estimation:** Compute conservative upper-bound Holds for image/audio/document blocks and `/v1/images`, `/v1/audio` endpoints before upstream dispatch; refuse with 402/400 if insufficient funds or unpriced modality; settle to exact reported usage afterward.
   - **Config Compiler & Hot Sync:** `GatewayConfigCompiler` + `GatewayConfigSync` trait compiles DB channels, decrypted credentials, aliases, routing weights/failover, health eviction, and rate limits into Agentgateway JSON, runs validation (`agentgateway --validate-only` or equivalent schema check), and atomically replaces the live config file for in-place reload (abstracted behind `GatewayConfigSync` for future xDS).

---

## 5. Legacy Code Disposition Table

| Status | Path / Module | Action |
| :--- | :--- | :--- |
| **Keep** | `crates/core/src/accounting/`, `crates/verify/`, `financial_facts.rs`, `evidence.rs` | Core Cala ledger & proof engine — preserve untouched except additive multimodal/protocol metadata. |
| **Keep & Extend** | Multi-tenant orgs, customers, teams, keys, sale books, payments, webhooks, `web/` | Extend with channel probe/latency UI, health dashboard, multimodal pricing controls. |
| **Remove** | `crates/server/src/gateway/rig.rs`, `rig-core` in `crates/server/Cargo.toml` | Remove completely from gateway data plane. |
| **Deprecate -> Delete** | `crates/server/src/gateway/chat_bridge.rs` | Mark `#[deprecated]` during Phase 2 transition, delete in Phase 4 once Agentgateway coverage is verified. |
| **Deprecate -> Delete/Extract** | `crates/server/src/gateway/pipeline/mod.rs`, `relay.rs`, `request.rs`, `reported_stream.rs`, `success_tail.rs` | Extract pure reusable usage-parsing & Hold-calculation helpers into `crates/core/src/gateway_billing/` (or clean `gateway/billing/` module); mark legacy HTTP proxy/relay paths `#[deprecated]` and delete in Phase 4. |
| **Replace** | `crates/core/src/routing.rs` | Replace process-local `Mutex<HashMap>` stats with Agentgateway passive eviction + DB-backed active probes & bad-key quarantine state. |
| **Rewrite** | `crates/server/src/processor/` | Rewrite into direct `ExtProc v2` financial hook (remove `app.oneshot` proxy-to-Axum loopback). |
| **Modularize (Phase 4)** | `crates/server/src/config.rs`, `crates/core/src/billing.rs`, `channels.rs`, `solana.rs` | Split oversized files into focused leaf modules per `AGENTS.md`. |

---

## 6. Phased Execution Plan & Architect Review Checkpoints

### Phase 1: Control-Plane Config Compiler & Hot Sync
- **Deliverables:** `GatewayConfigCompiler` + `GatewayConfigSync` (atomic write + pre-write validation), DB trigger/hook on channel/credential/alias/routing/limit changes, Kiri/Compose topology (`Agentgateway + oxsum + PostgreSQL`), updated `.env.example` & `docs/development.md`.
- **Verification:** Tests proving DB mutations compile valid v1.8.0 JSON (`--validate-only` passes), inject `x-oxsum-backend` per model, and hot-reload running Agentgateway without dropping an in-flight SSE stream.
- **STOP & REPORT for Architect Review.**

### Phase 2: `ExtProc v2` Financial Engine + Multimodal Hold + Remove Rig
- **Deliverables:** Rewritten `crates/server/src/processor/` (`ExtProc v2` direct to `oxsum-core`), pure client-protocol usage/SSE-terminal-frame parsers, multimodal & non-text Hold estimators, removal of `rig-core` from `crates/server`, `#[deprecated]` markers on superseded `gateway/` modules, updated `openapi.yaml` & `docs/unsupported.md` & `docs/decisions.md`.
- **Verification:** Real-process Agentgateway conformance suite covering OpenAI Chat <-> Anthropic Messages <-> Responses <-> Gemini, tools, streaming SSE usage accounting, multimodal images/documents, 402/401 pre-upstream short-circuit, 503 pre-first-byte failover with single charge and exact `channel_id` attribution, and disconnect recovery with zero drift / zero open holds.
- **STOP & REPORT for Architect Review.**

### Phase 3: Channel Governance, Active Probes & Rate-Limit Operations
- **Deliverables:** Error-classified eviction/quarantine (401/402/403 bad-key quarantine & alert, 429 cooldown, 5xx backoff), multi-key pool rotation, active channel/model health probe worker + admin "test connectivity & latency" API, Agentgateway `statsAddr` metrics aggregation into admin health endpoints, transparent pricing/quota/failover UI updates (`web/`).
- **Verification:** Integration tests for 401 bad-key isolation, 429/503 automatic shift, active probe API, metrics aggregation, and frontend build/checks.
- **STOP & REPORT for Architect Review.**

### Phase 4: Dead-Code Removal, Large-File Modularization & Full QA Gate
- **Deliverables:** Delete all `#[deprecated]` legacy gateway forwarding/translation modules; decompose `config.rs`, `billing.rs`, `channels.rs`, `solana.rs` into leaf modules; reconcile docs.
- **Verification:** Full `scripts/fmt-check.sh`, `cargo clippy --workspace --all-targets -- -D warnings`, targeted/full `cargo nextest`, `wasm32` check on `oxsum-verify`, frontend build, and `python3 scripts/agentgateway.py test`.
- **STOP & REPORT for Final Review & QA handoff.**

---

## 7. Architect Review Red Lines (Checked Every Phase)

1. **Zero financial drift:** Integer minor units only; strict `Cala Hold -> Upstream -> Cala Settle`; zero open holds on terminal states.
2. **Never rely solely on `metadataContext` for SSE billing:** Terminal SSE frame `usage` parsing must be tested across all supported streaming dialects.
3. **No mid-stream failover:** Retries/failover strictly pre-first-byte only.
4. **Zero internal header/secret leakage:** Strip `x-oxsum-backend` before client delivery; never expose upstream keys or unauthorized supplier internals in customer receipts.
5. **Contract & style compliance:** `openapi.yaml` first, `.env.example` synced, `scripts/fmt-check.sh` + strict Clippy green, English-only codebase.
6. **Branch discipline:** Stay strictly on `refactor/agentgateway-dataplane`; **never merge to `main`**.
