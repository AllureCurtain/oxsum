# Agentgateway phases 2–4 review evidence

This report records executed evidence on `refactor/agentgateway-dataplane`.
Work continues in the designated worktree; no main merge is authorized.
Phase 2 validation is recorded below. Phases 3 and 4 are not yet completed.

## Step 0

Commit `7235689c027a73eadb0c292d11050c64769ff7b0` joins HTTP, ExtProc and config
publication drains, retaining the bounded shutdown deadline, and removes
unconditional streaming usage overrides. The pinned process reproduced the
non-streaming leak before the fix: 0 passed, 1 failed, 871 skipped. After fixing,
shutdown regressions passed 2/2 and configuration conformance passed 10/10,
with 946 skipped. Formatting and strict server Clippy exited 0.

## Phase 2 implementation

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

## Remaining phases

Phase 3 governance/observability/UI and Phase 4 deletion/modularization/final
workspace checks remain to be recorded. This draft is not a release certificate.
