# One Chat model across OpenAI and Anthropic channels

> Historical evaluation evidence. The relay, Rig encoder and processor profiles
> described here are retired. See [current data-plane setup](../../docs/development.md#agentgateway-data-plane-conformance).

Issue #1302 extends the comparison implemented in PR #1301, originally based on
`4c8452a077b5e46c9536f20ae076af82fbdada3b`. The original
`feat/gateway-adapter-comparison` branch and the native deployment remain
available. The relay is opt-in and defaults to disabled. These development
results do not certify a release candidate or real providers.

## Journey and implementation

| Step | Already available | Added or connected here |
| --- | --- | --- |
| Configure supply | Business Channels, encrypted credential pools, supplier model prices, routing groups | One public alias can map to different supplier models on multiple channels of the same Business. Duplicate mappings and unrelated direct-name collisions still fail. |
| Sell and authorize | Versioned sale books, customer assignments, key model grants, channel groups, spend caps | Resolve each alias target independently before opening its credentials. Funding previews consider every authorized target. |
| Call one Chat endpoint | Native Chat and Messages endpoints, Agentgateway ingress, optional Rig encoding | Opt-in Chat-to-Messages request conversion and incremental text/tool response conversion. |
| Trace attempts and money | One operation/hold, retry rules, usage adapters, Cala settlement, receipts and proofs | Pin supplier model/protocol per attempt; meter original supplier usage; expose owner-only supplier attempt details beside the safe receipt. |
| Compare paths | Four profiles and 47 matched scenarios in [COMPARISON.md](COMPARISON.md) | Separate cross-protocol conformance, browser walkthrough, matched first-content and end-of-body timings. |

The workflow reuses channel/model/group concepts from [New API's channel
management](https://docs.newapi.pro/en/docs/guide/feature-guide/admin/channel).
[LiteLLM streaming](https://docs.litellm.ai/docs/completion/stream) and
[fallbacks](https://docs.litellm.ai/docs/proxy/reliability) informed the client
shape and route vocabulary. oxsum retains its own existing financial and retry
rules. The mapping follows the [Anthropic stream event
order](https://platform.claude.com/docs/en/build-with-claude/streaming), including
multiple cumulative `message_delta` updates and fragmented tool JSON.

## Ownership and topology

| Concern | Native control | Combined evaluation |
| --- | --- | --- |
| Public endpoint | oxsum HTTP | Agentgateway 1.8.0 ingress |
| Authorization, route/credential choice, price ceiling, reserve/retry/settle | oxsum | Same oxsum pipeline through authenticated ExtProc |
| Chat-to-Messages conversion | oxsum `gateway/chat_bridge.rs` | Same translator |
| Supplier request encoding | Native encoding | Rig 0.47.1 wire encoding where representable, with existing native extensions |
| Supplier transport | Checked HTTP client | First call through ExtProc; eligible retries through the checked client to the private static Agentgateway relay |
| Billing input | Original supplier usage | Original supplier usage |
| Customer output | Chat chunks | Same Chat chunks through Agentgateway |

Agentgateway has no configured retries, mirrors, model selection or billing
logic. Rig does not own cross-protocol conversion or the network call. The
translated Chat usage counters are a client representation, not replacement
billing evidence. Anthropic cache-read/write dimensions stay in the raw attempt
usage and the existing usage adapter normalizes them for pricing.

## Operator and customer walkthrough

Use a **separate evaluation database**. Build the dashboard and binary as in
[development](../../docs/development.md), run `--migrate-only`, then serve with
`OXSUM_CHAT_RELAY=true`. Its default is `false`. Migration 0151 changes the alias
key to `(alias, channel_id)` and adds nullable supplier identity fields to attempts.
An older binary must not read a database containing several mappings for one
alias; stop admissions and remove duplicate mappings before reverting, or switch
back to the separate control database.

1. In **Business → Channels**, create an `openai` channel and an `anthropic`
   channel, set their base URLs and credentials, and add each supplier model's
   current chat price. A direct Anthropic base normally includes `/v1`; oxsum
   appends `/messages` and uses `x-api-key` plus `anthropic-version`.
2. Add the same public alias, for example `public-chat`, on both channels. Map it
   to the OpenAI supplier model on one and the Anthropic supplier model on the
   other. An alias price on its channel takes precedence over that channel's
   target price. Adding an alias does not copy a price across channels.
3. In **Business → Prices**, create a sale book, save a draft containing
   `public-chat`, publish it and assign the active version to the customer.
   The fixture sets both token rates to 1,000,000 minor units per million tokens
   and `discountPercent=0`, so 11 input + 3 output tokens cost 14 minor units.
   Customer sale terms replace the supplier-side rates for the customer's bill.
   Sale terms exclude fallbacks to different public models before protocol
   validation; an excluded Messages fallback cannot restrict a native Chat call.
4. Give the customer a funded account. In **API keys**, create a consumption key
   with a spend limit and an allowlist containing `public-chat` **and both actual
   supplier model names**. Customer tier grants and any signed mandate must also
   allow every selected target. Channel groups can further narrow eligibility.
   An alias is not a shortcut around target authorization.
5. Enable only the OpenAI channel's credential, make the call below, then disable
   it and enable the Anthropic credential. Repeat with the **same base, key and
   model**, using a new idempotency key. Retrying the same idempotency key replays
   the original outcome and deliberately does not select the newly enabled route.
6. In the customer's **Requests** page, search the returned `x-oxsum-request-id`.
   Inspect the historical usage, price version, sale digest, reservation release
   and charge; open **Verify recorded evidence** and run the verifier. **Bills**
   shows the corresponding ledger history.
7. The owner opens **Business → Customers** and uses its top-level **Charge
   receipt** lookup with the same ID. **Supplier attempts** shows each actual
   channel, supplier model, protocol and outcome. Expand **Usage evidence** for
   the original observations. These diagnostics are omitted for other staff
   roles, from customer receipts and from the readable receipt export. Historical
   attempts may show “Not recorded”.

```sh
# Set these from your evaluation deployment; never commit the key.
export RELAY_BASE=http://127.0.0.1:18080/v1
export RELAY_MODEL=public-chat
# export RELAY_KEY=...  # your restricted consumption key
curl --no-buffer "$RELAY_BASE/chat/completions" \
  -H "Authorization: Bearer $RELAY_KEY" \
  -H 'Content-Type: application/json' \
  -H "Idempotency-Key: $(uuidgen)" \
  -d "{\"model\":\"$RELAY_MODEL\",\"messages\":[{\"role\":\"user\",\"content\":\"Hello\"}],\"max_tokens\":40,\"stream\":true}"
```

For the combined deployment use the [existing processor and static egress
configuration](COMPARISON.md#run-a-persistent-evaluation-deployment), adding
`OXSUM_CHAT_RELAY=true` and `OXSUM_PROVIDER_ADAPTER=rig`. Configure each channel's
base as its own reviewed egress prefix. The native control uses direct supplier
bases and `OXSUM_PROVIDER_ADAPTER=native`. Both keep the same Chat API shape.

## Supported subset and failure boundaries

Supported inputs are leading system/developer text; user/assistant text or text
parts; function tools; assistant tool calls and matching tool results; one choice;
output ceilings; temperature **or** top_p in [0,1]; stops; tool choice and parallel
tool control. Tool results must immediately resolve outstanding call IDs.
`user` and `metadata` stay oxsum attribution. Existing request normalization adds
usage reporting and applies the financial output ceiling. Text and tool JSON
fragments are forwarded incrementally. Tool arguments are validated as an object
at block end, bounded to 256 KiB; the translator accepts at most 128 blocks.

An eligible pool containing any translated route must fit this common subset,
even when a native route leads. Unsupported fields such as image/audio content,
reasoning/thinking, logprobs, response_format, strict tools, multi-choice output,
unknown message fields and unrecognized extensions return the existing Chat
`400 invalid_request_error` before a reservation or supplier dispatch. The
provider-reported text exception policies are also refused for translated pools:
their evidence recovery currently depends on OpenAI-specific semantics. This
version uses existing legacy estimation terms and bypasses semantic response
caching for translated pools. Existing native endpoints remain available.

A pre-body 503 may rotate to another authorized channel under the original
operation and ceiling. A body that has already emitted content is never retried.
Malformed, truncated or unsupported supplier streams emit an error and withhold
`[DONE]`; normal success requires `message_stop` and confirmed settlement. Client
cancellation settles under the admitted legacy rules. A synthetic lost-worker
race ages the outstanding hold, lets the sweeper take its lease and then drops
the old stream: repeated sweep, replay and the stale writer produce one zero-charge
closure. This tests lease fencing; it is not a real process-kill certification.

The inherited Agentgateway 1.8.0 limitation remains: if the first refusal finishes
with headers and no body, the replacement may use a buffered ExtProc immediate
reply (2 MiB bound). That particular failover is not guaranteed incremental.
The acceptance fixture's 503 has a JSON body and exercises the streamed fallback.

## Reproduce the automated acceptance

The suite starts actual HTTP listeners, production management/gateway handlers,
PostgreSQL/Cala and, for the combined case, the checksum-verified Agentgateway
binary. Only supplier responses and initial purchased funding are test fixtures.
It creates and drops isolated scratch databases. No real provider is billed.

```sh
export DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres
python3 scripts/agentgateway.py install
export OXSUM_AGENTGATEWAY_BIN=/absolute/path/printed/by/install/agentgateway
cargo nextest run -p oxsum-server --run-ignored all \
  -E 'test(/^gateway::chat_bridge::/) or test(/^chat_relay::.*conformance$/) or test(/^chat_relay::disabled_relay/)'
cargo nextest run -p oxsum-core --test core \
  -E 'test(/^channels::/) or test(/^serving_access::/) or test(/^funding_preview::/)'
```

Both conformance profiles create channels, prices, shared aliases, retail sale
terms and a restricted customer key through production HTTP APIs. They verify
text, reconstructed tool arguments, whole replies, reported usage/cache dimensions,
normal completion, unsupported options before dispatch, cancellation, post-content
truncation with an available fallback, pre-body failover, raw usage, attempt
identities, customer and owner receipts, owner-only disclosure, idempotent replay
and recovery fencing with no duplicate usage row or remaining hold. A separate
case verifies that disabling the relay keeps Chat on native channels.

For an interactive copy of the same funded fixture, use a fresh private state path:

```sh
OXSUM_RELAY_DEMO=/tmp/oxsum-relay-demo-private.json \
  cargo nextest run -p oxsum-server --test server --run-ignored only --nocapture \
  -E 'test(/^chat_relay::interactive_portal_fixture$/)'
```

The mode-0600 JSON contains the ephemeral `portal`, public `baseUrl`, `model`,
customer `key`, `ownerSession`, `customerSession` and `channels`. It is local test
material, not an artifact to publish. Use the session as the fixture origin's
`oxsum_session` cookie when opening `/app/business` or `/app/keys`. The Anthropic
credential starts active. The fixture stops after 30 minutes or when the sibling
`/tmp/oxsum-relay-demo-private.json.stop` file exists, then drops its scratch DB.
Use a new state filename if the stop file remains from an earlier run.

The browser walkthrough inspected the Business channel mapping, created a second
restricted key in the customer portal, streamed a public Agentgateway request
with it, inspected its 14-minor receipt, and verified its proof. Setup before that
walkthrough used production Business APIs. The screenshots record that concrete
run, before the later owner-only supplier table was added:
[Channels](chat-relay-evidence/channels.png),
[customer receipt](chat-relay-evidence/receipt.png),
[successful proof check](chat-relay-evidence/verified.png).
The supplier table's data and role boundaries are covered by API conformance.

## Matched latency measurement

```sh
OXSUM_RELAY_REPORT=/tmp/oxsum-chat-relay-timings.json \
  cargo nextest run -p oxsum-server --test server --run-ignored only \
  --test-threads 1 -E 'test(/^chat_relay::matched_stream_latency$/)'
```

The [machine-readable report](chat-relay-timings.json) contains every sample.
Both profiles use the same deterministic Anthropic supplier implementation:
seven SSE events, 8 ms between events, each fragmented into 13-byte writes; the
same text, counters, prices, customer grant and serial load. Each profile warms
five calls and measures twenty more. First-content time ends when `Hello` arrives,
not at HTTP headers or the assistant-role chunk. End-to-end time ends at response
EOF after confirmed settlement. Percentiles use nearest rank over 20 samples.

Measured on December 2, 2026 at `8e22c3cd`, using debug test binaries on the
local macOS arm64 host and PostgreSQL. Both profiles finished every measured call
with exactly one usage row, the expected charge and no outstanding hold.

| Profile | First content p50 / p95 | End-to-end p50 / p95 | Errors / calls | Expected / charged minor units |
| --- | ---: | ---: | ---: | ---: |
| Native | 64.438 / 74.362 ms | 137.626 / 152.558 ms | 0 / 20 | 280 / 280 |
| Combined | 60.452 / 72.006 ms | 134.789 / 148.966 ms | 0 / 20 | 280 / 280 |

## Validation evidence

- One complete `cargo nextest run --workspace --no-fail-fast`: **2,731 passed**,
  **33 skipped** in 595.975 seconds. The source matches `8e22c3cd`'s production
  code; the subsequent change extended the conformance test with policy refusal.
- Final focused native/combined relay checks: **6 passed**, including three
  translator unit tests, disabled-switch behavior, and both operator-to-bill
  conformance profiles. These include shared-alias grants, owner/support receipt
  boundaries and explicit refusal of provider-reported text policy.
- Targeted core/receipt checks: **19 passed**, including every funding-preview
  case and the real combined conformance. The earlier channel/permission/provider
  run passed **23** cases; all are also included in the workspace result.
- `scripts/fmt-check.sh`, strict Clippy for core/server with all targets, and
  core/server doctest commands passed (both crates currently contain zero doctests).
- Frontend contract/code generation: **16 checks passed**; TypeScript/Vite build
  passed. Generated distribution assets and local dependencies are not committed.
- The inherited **47 native-protocol conformance scenarios** also passed again
  through the actual combined profile at `8e22c3cd`; the JSON report lists them.
- Final matched latency harness: **1 passed**, covering 50 calls including
  warmups. The report records the measured revision and individual samples.
- Browser receipt/proof walkthrough passed against the actual combined fixture.
  Combined acceptance is also selected by `scripts/agentgateway.py test`, so the
  existing process-test CI entry point exercises it with the pinned proxy.

These are local implementation checks. Remote CI and independent adoption review
remain separate from the passing local evidence; no release promotion is implied.

This small, serial, loopback debug-binary workload does not establish real-provider
compatibility, production throughput or a speedup. Native and combined run in
sequence, so host noise and order affect their distributions. Real OpenAI and
Anthropic certification, Anthropic provider-reported recovery, reverse conversion,
reasoning/media/server tools, translated semantic caching and sustained
cross-protocol capacity remain outside this first slice. Earlier native-protocol
load and long-stream evidence in #1301 remains separately identified.
