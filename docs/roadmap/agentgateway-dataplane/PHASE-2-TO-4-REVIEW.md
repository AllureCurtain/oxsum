# Agentgateway phases 2–4 review evidence

> Historical handoff: implementation through Phase 4, multi-cloud channels and
> the Solana Kit migration merged in PR #1312 on 2026-12-05. The original
> branch restrictions, pending checks and phase-specific limitations below
> describe that handoff, not the current main branch. Current acceptance and
> remaining external gates are recorded in the
> [operator execution checkpoint](../operator-launch/EXECUTION.md).

This report records executed evidence on `refactor/agentgateway-dataplane`.
Work continues in the designated worktree; no main merge is authorized.
The requested phase sequence is recorded below. This is local implementation
evidence, pending overseeing architect and QA acceptance; it is not a release certificate.

## Step 0

Commit `7235689c027a73eadb0c292d11050c64769ff7b0` joins HTTP, ExtProc and config
publication drains, retaining the bounded shutdown deadline, and removes
unconditional streaming usage overrides. The pinned process reproduced the
non-streaming leak before the fix: 0 passed, 1 failed, 871 skipped. After fixing,
shutdown regressions passed 2/2 and configuration conformance passed 10/10,
with 946 skipped. Formatting and strict server Clippy exited 0.

## Phase 2 implementation — `c6a83df7`

- Direct core/Cala admission replaces Axum `oneshot` reinjection in `processor/`.
  Shared runtime holds HTTP/processor event, metric and rate-limit state.
- Pinned terms, conservative media Holds, request authentication, access scopes,
  idempotency, guardrails and pre-dispatch route grants run before supplier I/O.
- Whole/SSE client usage drives settlement and evidence. Success suffixes wait
  for durable closure. Missing usage cannot produce terminal success.
- Response attribution binds channel, credential, public model and upstream
  model; stale/revoked configuration cannot authorize a supplier call.
- One proxy process uses public financial ingress and a private native LLM hop,
  making locally generated proxy errors observable to ExtProc as well.
- Published aggregate media pricing reserves the full declared input context;
  image generation and multipart transcription require complete token reports.
- Removed the Rig dependency and server implementation; extracted reusable
  billing modules and deprecated legacy forwarding pending Phase 4 deletion.
- Updated OpenAPI, generated TypeScript schema, operator configuration, support
  boundaries, architecture/product documentation and process runner.

### Tested support boundary

The pinned binary supports 18 successful whole/SSE combinations in the 4-client
by 3-provider matrix. Six combinations are pre-dispatch refusals: Responses to
Anthropic and Gemini clients to OpenAI/Anthropic. No replacement protocol bridge
was written. Messages to OpenAI uses Responses upstream. Cross-protocol cache TTL
components can aggregate; this limit is disclosed in the pricing documentation.

Paid POST retry is excluded on both proxy hops. A 503 causes zero charge and no
same-request secondary dispatch; a later independent request uses the available
fallback and records its actual channel. Unknown transport outcomes never imply
a safe retry. A missing response cannot establish a guessed winning supplier:
ordinary-policy candidates/terms are recorded before dispatch and concrete
attempt attribution is recorded from response headers. Accepted native OpenAI
provider policies retain the existing pre-dispatch recovery attempt.

The public listener can be non-loopback; ExtProc and the inner LLM listener must
remain loopback. Supplier egress isolation must be enforced by deployment network
policy; the retired oxsum DNS-pinning transport is not in the Agentgateway path.

### Phase 2 validation

Raw transcripts are in `local-notes/agentgateway-phase2-to4/` (gitignored local
evidence). Skipped counts below are runner filters/ignored tests, not passes.

| Command / log | Actual result |
| --- | --- |
| `scripts/fmt-check.sh` / `phase2-fmt-check.log` | exit 0 |
| `cargo clippy -p oxsum-core -p oxsum-server --all-targets -- -D warnings` / `phase2-clippy9.log` | exit 0, zero warnings, 40.88 s |
| `python3 scripts/agentgateway.py test-config` / `v2-config7.log` | 19 passed, 0 failed, 944 skipped, 31.494 s |
| Real-process safety additions / `v2-safety2.log` | 5 passed, 0 failed, 878 skipped, 10.026 s; includes 2 additions after the 19-test run |
| Core/server library and pricing integration selection / `phase2-focused.log` | 426 passed, 2 failed, 748 skipped, 123.431 s; failures selected the stopped old Docker container |
| Correct Kiri-container reconciliation / `phase2-kiri-reconcile.log` | 2 passed, 0 failed, 296 skipped, 2.885 s; both environment failures reconciled without code changes |
| `npm --prefix web run codegen` / `phase2-codegen.log` | exit 0; generated media schema |
| `npm --prefix web run build` / `phase2-web-build.log` | exit 0 |
| `npm --prefix web run test:contract` / `phase2-contract.log` | 16 passed, 0 failed, 0 skipped |
| `python3 -m py_compile scripts/agentgateway.py` | exit 0 |

Safety coverage includes financial closure before `[DONE]`, exact idempotency
replay, stale credentials, no-header POST ambiguity, passive 503 eviction,
midstream interruption, client disconnect, idle expiry, post-call guardrail
refund, conditional `stream_options` and unpriced/insufficient media refusal.

## Phase 3 implementation and validation — `dcfd4e90`

- Persisted per-credential isolation (401/402/403), durable sanitized alerts,
  429 cooldown and 5xx/network exponential backoff. Explicit reactivation clears
  alerts; stale endpoint/key outcomes cannot mutate current configuration.
- Compile all eligible pool keys while preserving channel-level weights.
  No paid POST replay. Cooled primary models retain authorized fallback admission,
  with the initial operation model matching the pinned available route.
- Bounded catalog probe worker and authenticated manual channel/model endpoint,
  shared database leases/spacing, private label-free proxy metrics aggregation.
- Contract-first admin health/policy/probe interfaces, generated frontend types,
  Channels operations panel, media price controls, pricing/routing and plan/key
  limit disclosures. Public container ingress with private internal listeners.

| Command / log | Actual result |
| --- | --- |
| `scripts/fmt-check.sh` / `phase3-fmt.log` | exit 0 |
| Strict core/server all-target Clippy / `phase3-clippy3.log` | exit 0, zero warnings, 15.00 s |
| `python3 scripts/agentgateway.py test-config` / `phase3-process6.log` | 27 passed, 0 failed, 945 skipped, 50.485 s |
| Channels, migration inventory and metrics selection / `phase3-core.log` | 19 passed, 0 failed, 2049 skipped, 4.284 s |
| Frontend codegen / `phase3-codegen-final.log` | exit 0 |
| Frontend build / `phase3-web-final.log` | exit 0 |
| Frontend contract / `phase3-contract-final.log` | 17 passed, 0 failed, 0 skipped |
| Kiri Compose graph / `phase3-compose.log` | exit 0 |

The earlier process4 run was 22 passed / 2 failed / 945 skipped: a bad test
expected 422 instead of contracted 400, and cooled-model fallback exposed an
admission identity mismatch. Both were corrected. Process5 was 25 passed /
1 failed / 945 skipped: the new worker fixture asserted a funded balance without
funding it. Process6 is the reconciled complete result. Worker tests prove catalog
GET only and zero holds; actual request limiting proves the second request causes
no supplier dispatch. No browser screenshot review was executed in this phase.

## Phase 4 implementation

The Phase 4 commit containing this report is the final local handoff commit;
resolve its SHA with `git log -1 --format=%H -- docs/roadmap/agentgateway-dataplane/PHASE-2-TO-4-REVIEW.md`.
The chat handoff records that SHA after committing.

- Deleted the deprecated paid Axum handlers, hand-written Chat/Messages bridge,
  streaming relay, legacy processor reinjection and response-cache forwarding.
  The management listener retains the authenticated catalog and asynchronous task
  lifecycle. The redundant process-local core routing statistics are removed.
- Split `config.rs`, `billing.rs`, `channels.rs` and `solana.rs` into documented
  leaf modules. Non-leaf modules declare/re-export; public domain paths remain
  stable except deliberately removed legacy gateway/routing APIs. Cala-owned
  migrations, vendored doubleentry and verification algorithms are unchanged.
- Migrated financial regression fixtures onto a test-only entry adapter running
  the pinned Agentgateway and production ExtProc. CI installs the binary before
  financial shards. The adapter implements neither billing nor translation.
- Preserved refusal evidence/logs, request IDs, exact replay, guardrail reasons,
  subscription/quota funding, supplier exposure, completion identity lookup and
  transactional settlement. An invalid/missing whole usage report cannot produce
  a successful paid result; refunded provider work retains actual supplier cost,
  while missing supplier counts remain unknown.
- Streaming completion is withheld until durable financial closure. Interrupted
  transport is incomplete, because this proxy cannot reliably distinguish client
  cancellation from supplier disconnect. Valid checkpointed components may be
  charged under explicitly accepted provider terms; invalid quantities are never
  restored after an invalidation checkpoint write fails.
- Corrected v1.8.0 selection-before-authorization behavior. Weighted channels use
  native CEL intervals restricted to admitted grants and a private random seed.
  Fully admitted key/fallback pools retain native health selection. Restricted
  subsets use conditional priority groups over admitted targets, with durable
  credential cooldown/quarantine governing later requests. No paid POST replay
  or replacement provider-protocol bridge is introduced.
- Responses and nonstream Chat carry no Chat-only `stream_options`; streaming
  Chat alone requests usage. Gemini streaming requires exactly one `alt=sse`.
- Removed retired environment knobs, reconciled OpenAPI/generated types and
  product/operator/API documentation, and marked historical comparison runbooks
  archival. Historical semantic-cache settings/proofs remain readable, but only
  explicit Idempotency-Key replay avoids a new supplier execution.

### Execution environment and reproducible commands

All commands ran in the designated worktree on the refactor branch. The database
is Kiri PostgreSQL with test-created scratch databases, not a production account.

```sh
export DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/oxsum
export DOCKER_HOST=unix:///Users/yao/.kiri/run/docker.sock
export OXSUM_CALA_TEST_CONTAINER=agentgateway-dataplane-postgres-1
scripts/fmt-check.sh
cargo clippy --workspace --all-targets -- -D warnings
cargo check -p oxsum-verify --target wasm32-unknown-unknown --features wasm
cargo nextest run --workspace --test-threads 4 --no-fail-fast
cargo nextest run -p oxsum-server --test-threads 4 --no-fail-fast
python3 scripts/agentgateway.py test-config
python3 scripts/agentgateway.py test
npm --prefix web run codegen
npm --prefix web run build
npm --prefix web run test:contract
```

The workspace run preceded the final regression corrections. Per repository
policy, affected suites were then rerun rather than relabelling that red run or
repeating unrelated crates. The complete final server run covers the common
processor changes. Core's four baseline failures are reconciled in the focused
core/server run. All result counts below are runner counts, not a sum of unique
coverage across overlapping commands. Filters and ignored tests are skips.

### Validation history and reconciliation

| Command / transcript | Passed | Failed | Skipped | Result |
| --- | ---: | ---: | ---: | --- |
| Full workspace nextest / `phase4-workspace1.log` | 2668 | 62 | 32 | exit 100; 1391.791 s, baseline before corrections |
| Migrated financial selection / `phase4-migrated-tests1.log` | 75 | 48 | 737 | exit 100 |
| Same selection / `phase4-migrated-tests2.log` | 86 | 37 | 737 | exit 100 |
| Same selection / `phase4-migrated-tests3.log` | 115 | 8 | 737 | exit 100 |
| Remaining native surfaces / `phase4-migrated-tests4.log` | 7 | 2 | 851 | exit 100 |
| First reconciliation / `phase4-reconcile1.log` | 40 | 6 | 806 | exit 100 |
| Expanded reconciliation / `phase4-reconcile2.log` | 89 | 12 | 751 | exit 100 |
| Core/server reconciliation / `phase4-reconcile3.log` | 97 | 7 | 1918 | exit 100 |
| Core/server reconciliation / `phase4-reconcile4.log` | 104 | 0 | 1918 | exit 0; 78.029 s |
| Gateway/operations/scopes/guardrails/logs/cache/metrics / `phase4-server-final.log` | 226 | 1 | 707 | exit 100; obsolete cancellation-classification assertion |
| Initial Phase 4 process suite / `phase4-process1.log` | 27 | 0 | 912 | exit 0 |
| Later process suite / `phase4-process-final.log` | 26 | 1 | 907 | exit 1 from Python; test still awaited the old failover JSON shape |
| Corrected `test-config` / `phase4-process-final2.log` | 27 | 0 | 907 | exit 0; 109.951 s |

The 62 baseline failures consist of 4 core and 58 server cases. Core corrections
are limited to historical-schema fixture seeding and sale-price clock fixtures.
The server failures exposed retired relay/cache/retry assertions, incomplete
native Gemini fixture paths/authentication, scoped pool selection, missing
attribution/refusal evidence, and financial recovery/stream completion behavior.
Sixteen failing cache implementation tests are replaced by eight direct-data-plane
cases covering independent paid execution, quota proofs, current guardrails,
permissions, credential revocation, customer isolation, exact replay and distinct
native-surface evidence. Removed relay/bridge implementation tests are superseded
by the real protocol matrix and single-dispatch financial suites. Their removal
is a coverage migration, not a claim that the old behavior passed.

Five additional clock-sensitive fixtures were corrected to compare against the
PostgreSQL clock, or wait for its committed publication instant. Production
financial logic was not changed to hide Kiri's approximately 75–85 ms lead.
The three failures recorded at Phase 1 (`quota_pending_draw...`,
`retained_sold_quota...`, `closing_a_month_seals_it_everywhere`) all passed the
Phase 4 workspace baseline without financial changes.

The final focused core/server selector was:

```sh
cargo nextest run -p oxsum-server -p oxsum-core --no-fail-fast --test-threads 4 \
  -E 'test(/^operations::/) or test(/^fallbacks::/) or test(/^serving::/) or test(/^coordinated::/) or test(/^business::ownership_upgrade/) or test(/^provider_upgrade::/) or test(/^sale_heads::/) or test(/^serving_catalog::the_catalog_omits/) or test(/^invitations::an_owner_invites/)'
```

The 227-case follow-up selector covered `operations`, `groups`, `gateway`,
`guardrails`, `requests_log`, `cache` and `metrics`, including library tests.
Three added real-process regressions passed: authorized fallback subsets,
provider-policy pinning inside a multi-key pool, and rejected invalidation
checkpoint writes without resurrecting billable quantities.

### Final gates

| Gate / transcript | Actual result |
| --- | --- |
| `cargo nextest run -p oxsum-server --no-fail-fast --test-threads 4` / `phase4-server-complete.log` | 903 passed, 0 failed, 31 skipped; exit 0; 494.847 s |
| `cargo clippy --workspace --all-targets -- -D warnings` / `phase4-clippy-final.log` | exit 0, zero warnings; 13.96 s |
| `scripts/fmt-check.sh` / `phase4-fmt-final2.log` | exit 0 |
| `cargo check -p oxsum-verify --target wasm32-unknown-unknown --features wasm` / `phase4-wasm-final.log` | exit 0; 15.85 s |
| `python3 scripts/agentgateway.py test-config` / `phase4-process-final2.log` | 27 passed, 0 failed, 907 skipped; exit 0; 109.951 s |
| `python3 scripts/agentgateway.py test` / `phase4-process-test.log` | 26 passed, 0 failed, 829 skipped; exit 0; 47.044 s |
| Current compiler example publication / `phase4-sample-final.log` | 1 passed, 0 failed, 854 skipped; exit 0; validates and regenerates `examples/agentgateway/dataplane.json` |
| `git diff --check` and `python3 -m py_compile scripts/agentgateway.py scripts/gateway-comparison.py` | exit 0 |
| `npm --prefix web run codegen` / `phase4-codegen-final3.log` | exit 0; includes 17 passing contract checks |
| `npm --prefix web run build` / `phase4-web-final3.log` | exit 0 |
| `npm --prefix web run test:contract` / `phase4-contract-final3.log` | 17 passed, 0 failed, 0 skipped; exit 0 |

The example publication uses `OXSUM_GATEWAY_CONFIG_SAMPLE` set to the example's
absolute path and `OXSUM_AGENTGATEWAY_BIN` set to the pinned executable, then
`cargo nextest run -p oxsum-server --test server --run-ignored all -E 'test(=gateway_config::validated_publication_is_private_idempotent_and_exclusive)'`.
The example contains synthetic credentials only and reflects the scoped route
conditions and private-header removal of the final compiler.

The complete server run also passes the previously failing truncated-stream
classification assertion. Its 31 ignored cases include 24 real-process/compiler
cases executed explicitly by `test-config`; the remaining seven are two real
commercial-provider tests, two latency/load checks, sustained capacity, fixture
regeneration and the separately built Rig SDK consumer. They are not silently
counted as passing. The full workspace's additional ignored case is likewise
outside its default selection.

Earlier Phase 4 compilation/formatting passes found transient split/import/test
reference errors. `phase4-clippy1` through `phase4-clippy5` failed (unused imports,
obsolete fields, prohibited `expect`, then a boolean assertion); the final strict
workspace command above supersedes them. Earlier codegen/build/contract passes
also succeeded; the `final3` files cover the final OpenAPI descriptions.

### SPEC section 7 red-line self-audit

| Red line | Self-check and executed evidence |
| --- | --- |
| 1. Zero financial drift | Integer minor units and Cala Hold before supplier dispatch; settlement/recovery and zero remaining Hold asserted by protocol, media, refusal, cancellation, checkpoint-failure and lost-acknowledgement tests. Pending/unknown closure is not a terminal success and does not claim a zero charge. |
| 2. SSE usage, not metadata alone | Client-dialect usage parsing tested across all 18 supported whole/SSE protocol combinations; terminal usage and actual response attribution are required. Six unsupported combinations refuse before dispatch. |
| 3. No midstream failover | Both proxy hops exclude paid POST retry entirely, including ambiguous pre-header transport failure. A later independent request may use an available authorized route; 503 eviction and consumed-POST lost-response tests assert one execution. |
| 4. No internal headers/secrets | Strip backend, route grant, seed and processor credential; customer auth is removed before provider dispatch. Stale/revoked grants fail closed. Receipt, error and scoped-access tests check private-data exclusion. |
| 5. Contract/style | OpenAPI-first changes, generated frontend schema, environment/documentation synchronization; final fmt, strict workspace Clippy, wasm and frontend gates recorded above. |
| 6. Branch discipline | Step 0 and Phases 2–4 remain on `refactor/agentgateway-dataplane` in the specified worktree; no main checkout, merge or push. |

### Scope and acceptance limits

- The protocol matrix is constrained by the pinned binary: Responses-to-Anthropic
  and Gemini-to-OpenAI/Anthropic refuse. Media requires explicit aggregate token
  terms and a hard context ceiling; binary/duration-only and video billing refuse.
  Cross-protocol cache TTL aggregation is disclosed. No real commercial provider
  credentials or chargeable external inference were used in these tests.
- No ambiguous or midstream paid retry is enabled. Restricted route subsets use
  persisted credential governance; native health selection remains available for
  fully admitted pools. Config publication is eventually consistent and current
  admission grants remain the authority during reload.
- Supplier DNS/egress isolation must be enforced by deployment networking. The
  retired oxsum DNS-pinning forwarder is not part of Agentgateway's transport.
- Charge trailers and synthesized SSE failure frames are unavailable; clients
  use durable receipts. Protocol success is ordered after financial commitment
  but does not prove complete client delivery.
- Frontend build and API contract checks ran; no browser screenshot/visual QA or
  fresh complete Linux image deployment was executed. Full release CI and
  independent architect/QA acceptance are separate gates.
- Historical caches and estimated receipts remain verifiable. New inference
  never serves semantic response-cache hits or bills local estimates. The
  standalone Rig consumer example is retained as an external SDK compatibility
  fixture; `rig-core` is absent from the server data plane.

The work stops at this local handoff for architect review and QA acceptance.
