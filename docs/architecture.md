# Architecture

The synchronous gateway settlement boundary (#1262) confirms the operation
committed with the ledger before emitting whole-response or SSE terminal
success. Its bounded read reconciles lost commit acknowledgements against the
same operation. Pending, unknown and failed outcomes stay explicit. SSE keeps
only a bounded terminal suffix; content is streamed while it is produced.


Business setup readiness (#843) lives in `crates/core/src/business_readiness.rs`.
The HTTP adapter passes only the current personal token, the process encryption
key and public-return-URL presence. The business-locked transaction rechecks current
authority after acquiring the lock, serializes with configuration changes and derives
five actor-scoped facts without writes or external probes. Provider credential
health uses the gateway's pool filter; alias shadowing follows the catalog;
default sale terms must be effective and match usable chat supply. Collection
requires the owner's explicit route, enabled current merchant credentials and
the existing collection-terms validator. The frontend renders restricted/error
states explicitly. Customer readiness remains separate because its key grants,
funding and first-call proof have different authority and evidence.

The personal-customer funding primitive (#912) is
`Wallet::preview_gateway_funding` in `wallet/funding_preview.rs`. Its caller
opens an existing ledger and supplies a server-resolved sale bound and explicit
key/model; this core slice has no HTTP route or customer-price resolver. It
uses one repeatable-read, read-only transaction and shares the actual
admission key/member/team budget and concurrency checks through
`authorize_key_snapshot_in`. The write path retains its advisory and row locks;
the snapshot path takes neither. Customer/key/group/alias target authority and
configured route existence are checked before funding. Recorded quota consumed
includes pending draws; only the wallet remainder enters monetary caps and
plan overage limits. Pool availability subtracts pending reservations.

Readiness cannot close or renew a period. An unprocessed boundary, cancellation
boundary, future quota window or due-but-unburned promotion returns an explicit
transition reason instead of claiming readiness. Recorded uncancelled past-due
quota retains the admission policy. Zero-priced turns need no quota transition
or wallet balance but still obey account restrictions, existing excessive caps
and concurrency. A passing result covers funding and these shared constraints
at the snapshot only; rate windows, policy execution, provider availability and
subsequent changes remain outside it. The actual admission is authoritative.

Gateway admission (#849) joins the quota draw, current authority/budget check,
wallet reservation, watch and operation binding in one core transaction through
`Wallet::admit_gateway`. A new `open_holds.wallet_minor` distinguishes a proven
zero-wallet reservation from a legacy unproven watch (`NULL`). Concurrency counts
monetary pending entries plus explicit zero-wallet watches, once per turn. Normal
settlement and recovery release the watch together with quota, evidence, usage
and terminal operation state. Missing legacy holds still create no receipt.

The lock order is key advisory, organization admission and organization FK share,
customer financial guard, subscription/source lifecycle, then key/member/team constraint rows. Gateway settlement takes
the key advisory before subscription and append so its usage forecast cannot
invert the admission order. Transactional calendar/anchor/hold reads borrow the
same connection, and lazy plan rollover reuses the already-open gateway wallet.
An authority snapshot that changed before reservation refuses before execution;
an admitted turn retains its pinned model/route/price terms through settlement.

Immediate provider-reported recovery retains a clone of the application `Tenants`
registry in the turn (#1261), including its cancellation/drop path. Admission and
closure therefore share the cached wallet; finalization does not reopen and
bootstrap a wallet per request. Background workers retain their own shared
registry. This removes repeated initialization, with one process accounting runtime and shared physical tables.

Team deletion and member reassignment take the organization row `FOR UPDATE`
before changing team/member rows (#859). Admission's earlier `FOR KEY SHARE`
serializes its roster and budget read against both writers. A deletion therefore
cannot own a team row while waiting for a member already held by admission; its
foreign-key `SET NULL` action retains memberships and existing reservations.
Roster changes affect later admissions, with settled and reserved spend still
attributed through the current member roster.

## Self-hosted release target

The accepted [design](roadmap/self-hosted-v1/DESIGN.md) (#591) retains existing Organization IDs as customer billing accounts; the Cala candidate creates a fresh proof generation and adds separate Business ownership/staff scope. There is no second commercial wallet or project wholesale charge. Durable single-customer operations coordinate financial and entitlement effects; sale prices remain independent of provider expense. These changes are planned until their [implementation issues](roadmap/self-hosted-v1/STATUS.md) integrate. [Baseline reconciliation](roadmap/self-hosted-v1/BASELINE.md) records the current source and compatibility boundaries.


## Optional development relay

The [Agentgateway integration](../examples/agentgateway/README.md) uses the existing
channel destination boundary: oxsum's provider HTTP client calls a loopback
Agentgateway v1.8.0 listener, which forwards to one fixed supplier. Admission and
reported-usage attempt persistence precede this hop; the existing relay/recovery
code owns usage checkpoints and confirmed financial closure. SSE content remains
streamed through oxsum, with terminal success withheld until settlement confirms.
There is no second accounting writer or external billing API. Destination policy
checks the first hop; the second hop is trusted, explicitly configured relay
egress. Clients enter through oxsum on this relay route.

On the [external processor route](../examples/agentgateway/PROCESSOR.md), the
client connects to Agentgateway, which owns the supplier connection. A per-request
transport in the normal oxsum chat pipeline passes the admitted request to the
processor and feeds the raw response back into oxsum settlement.

## Overview

```
Browser ──→ React dashboard /app (Vite build, rust-embed'd)         │
          ──→ /verify, server-rendered skeleton + wasm verifier (Topcoat) │
LLM clients ──→ Gateway /v1/chat/completions, /v1/messages, ───────┤  one process, one binary
                /v1/embeddings, /v1/rerank                          │
API callers ──→ axum /api/v1 ──────────────────────────────────────┤
                                                                   ▼
                     oxsum-core (Wallet / Tenants / Db)  ──→ upstream LLM (gateway relay)
                                                                   ▼
                     Cala (bookkeeping) + oxsum financial_evidence (Merkle log)
                                                                   ▼
                     PostgreSQL: shared Cala + jobs/outbox + `oxsum` tables
                     with immutable Business/customer bindings
```

The axum API, core accounting adapter and gateway share one binary, with oxsum's own identity tables in one `oxsum` schema. The user-facing dashboard is the React app under `web/` — built once, embedded into the binary and served at `/app` (issue #234); it reached parity and the server-rendered Topcoat pages retired to it (issue #256), so the legacy page paths now `301` to their `/app` twins and only the public `/verify` check stays server-rendered.

`Db::diagnostic_snapshot` reads only fixed schema/queue/configuration aggregates in a repeatable-read, read-only transaction. The operator-guarded HTTP endpoint adds parsed configuration presence and a six-second deadline; `scripts/operator-diagnostics.py` accepts only allowlisted response fields and optional explicit local env presence. It never reads ledger amounts, copies error bodies, claims jobs or probes external providers. [Diagnostics](operator-diagnostics.md) documents the boundaries.

Business model discovery commits a pending receipt and audit with owner authority
and captures the channel's endpoint, policy and active credential under the
configuration lock. The HTTP handler then calls the fixed model-list path via
`ProviderHttp` after releasing database locks. Only the classified result and
validated candidate IDs are retained in `oxsum.provider_model_discoveries`.
Replay reads that receipt; the serving catalogue still comes from configured
model price versions and customer access rules.

## Modules

| Module | Location | Responsibility |
| --- | --- | --- |
| Accounting | `crates/core/src/accounting` | Cala templates, balances, native controls, immutable scope, bounded queues, one FinancialOp commit and period checkpoints |
| Evidence | `crates/core/src/financial_evidence` | Actual-effect records, shared Merkle nodes, dense customer histories; pure doubleentry primitives only |
| Wallet | `crates/core/src/wallet.rs` + `crates/core/src/wallet/` | One tenant's wallet: top-up, hold, settle, balance, proof bundles, and the transactions the bills page lists and exports (`recent_transactions`). `wallet.rs` keeps the struct and its account handles, `open`/`bootstrap`, the shared types (`Credits`, `Receipt`, `ListPage`) and the free helpers several leaves call, and re-exports each leaf's public types so their paths stay stable; the method families are split into `wallet/` leaf modules by domain — `admission`/`funding_preview`/`transaction_reads` (the gateway-side reads and the atomic admission), `holds`/`keys`/`settle` (reservations, per-key committed sums, discharge), `balances`/`credit` (pool reads and the credit line), `funding` (top-ups, operator adjustments, credit notes and deposit reversals), `append` (the seal-and-append path every ledger entry goes through), `promo`/`plan` (promotional lots and plan-fee journals), `anchors`/`reads` (ledger anchors, evidence bundles, signed heads and the dashboard list surface). Built on the shared pool, never on a pool of its own |
| Pricing | `crates/core/src/billing.rs` | What a turn costs and what the ledger records: the input upper bound, the freeze (the dearest set that could match), the itemized price book — conditional rules resolved most-specific-wins — the priced lines a settlement decomposes into, the fail-closed check that names a metered dimension no set can bill (`unpriced`), the local `o200k_base` estimate, and the settlement record. No I/O, so it is the same arithmetic in a test and in a request |
| Usage records | `crates/core/src/usage.rs` | The normalized `UsageRecord` every upstream is read into, the bounds on the caller's attribution, the `oxsum.usage_records` row written beside each landed settlement (issue #102), the `oxsum.usage_daily` rollup the write maintains transactionally for the usage dashboard (issue #126), and the charged-versus-upstream sums the admin margin view reads (issue #112) |
| Request log | `crates/core/src/request_log.rs` | The per-request operational record `oxsum.request_log` holds (issue #505): one row per gateway request — settled or refused — written *post-settlement and non-blocking*, so a logging failure is traced, never a failed request. `request_log_page` is the keyset-paged read behind `GET /api/v1/requests` (the member's org-scoped read) and `GET /api/v1/admin/requests` (the operator's all-orgs read, `organization_id` carried and filterable); `sweep_request_log` is the retention job's `OXSUM_RETENTION_REQUEST_LOG_DAYS` cleanup. `usage_records` is the settlement's accounting fact; `request_log` is the search surface over it that also names the refusals a ledger join could not |
| Usage day log and anchors | `crates/core/src/usage_anchors.rs`, `crates/core/src/usage_completeness.rs`, `crates/core/src/usage.rs` | The per-customer day leaves `record_usage_balanced` maintains (issue #337), the daily `usage-anchors` pass (issue #338): one ledger entry per organization and closed UTC day committing the sorted-map root over every customer's day-log head, and the completeness proof a usage report carries (issue #339): the anchor entry, the customer's head and its map inclusion, and every day leaf — verified offline by `verify_usage_report`, which rebuilds each leaf from its rows (docs/decisions.md, 2026-10-22). The pass seals only a final map: an organization still owning open `request_operations` created at or before the day's end is *deferred* rather than anchored (issue #603 — the operation can still settle into the day, so the watermark waits; the next pass re-reads and a swept or settled row unblocks it). Serialization with the leaf writers is two locks deep (issue #1088): a per-`(tenant, day)` advisory lock the pass holds across the leaf read and entry pairs with the one `record_usage_day` takes first, and the per-customer locks the leaf rewrite serializes on — taken after the pass's ledger append, append-then-customer order on both sides — make a raced writer wait out the anchor, where its `DaySealed` re-check under the lock refuses a rewrite past the committed `map_root`. One organization's failure is captured into the report's `failed` count, not abort the pass |
| Usage adapters | `crates/core/src/adapters.rs` | The protocol-keyed `UsageAdapter` registry: `adapter_for` resolves the channel's `protocol` column to the adapter that reads its usage reports into the record, extracts a frame's answer text, and knows the protocol's stream terminator. Four implementations — `openai`, `anthropic`, `gemini` (issue #494), and `tasks` (issue #503); a protocol the registry does not know is refused at channel write (D9, issues #104, #142). The `openai` chat adapter tolerates the OpenAI-compatible providers' usage drift (issue #441): a top-level `reasoning_tokens` (sglang/vLLM) fills `completion_tokens_details.reasoning_tokens` when absent, `prompt_cache_hit_tokens`/top-level `cached_tokens` (DeepSeek) fill the cached column the same way, and `total_tokens` plus one side derives the missing side — `total` alone stays no-report, never a guessed split |
| Channels | `crates/core/src/channels.rs`, `crates/core/src/pools.rs` | The channels and their prices: the append-only price versions, the resolution a request prices itself by (channel, version, price, upstream address), and the channel's credential pool — `oxsum.channel_credentials` (issue #444): several sealed upstream keys per channel, each with a `position`, `status` and health state (`cooldown_until`, `last_error`, `last_used_at`), `pools.rs` owning the health filter and the in-channel pick (conversation stickiness → least-recently-used → position). Sealing is AES-256-GCM under `OXSUM_SECRET_KEY`, see docs/decisions.md |
| Tenants | `crates/core/src/tenants.rs` | Facades over the shared pool, cached per tenant: a tenant costs a facade, not connections. See docs/decisions.md "all tenants share one connection pool" |
| Db | `crates/core/src/db.rs` | The process's one pool, plus oxsum's own tables: `migrate` creates the `oxsum` schema and applies `crates/core/migrations/` in order, each file and its recorded version in one transaction |
| Identity | `crates/core/src/users.rs`, `orgs.rs`, `keys.rs` | Registration (user, personal organization, owner membership and first API key, one transaction), organizations and memberships — reading the members, inviting an account with explicit consent, removing one, changing a role, transferring ownership — API keys: mint, resolve, list, revoke, and account deletion by pseudonymization (issue #202): `Db::delete_account` tombstones the user row in one transaction — credentials die, memberships go, the `end_user`/`tags` attribution the account's keys wrote is nulled from `usage_records`/`open_holds`, and a sole-member organization is tombstoned beside it — while the ledger is never touched. The credential names the organization |
| proof | `crates/verify/src/` (`bundle`, `bill`, `head`, `witness`, `price`, `sale`, `anchor`, `usage_report`, `charge`), re-exported by `crates/core/src/proof.rs` | Proof bundle structure and the client-side verify functions: `verify_bundle` on the `/verify` page, `verify_signed_head`/`verify_consistency` for the bills page's archived-head check, and `verify_charge` — the version-dispatched recompute of a settlement description's arithmetic (issue #106) |
| Tree heads | `crates/core/src/heads.rs`, `Wallet::{signed_head, consistency}` | The operator's signed tree heads: the per-tenant origin (`oxsum/ledgers/<tenant_id>`), the C2SP signed-note signed under `oxsum/tree-heads`, and the key publication. The seed is `OXSUM_HEAD_SIGNING_KEY`; signing is on demand and stateless. See docs/decisions.md |
| HTTP | `crates/server/src/` | Routing, API-key middleware, error mapping, the dashboard's own routes outside `/api/v1` (the billing WebSocket and the bills export), and the unauthenticated operational endpoints (issue #619): `/healthz` liveness, `/readyz` readiness (200 only when the database answers and `oxsum._migrations` has reached `Db::latest_schema_version`), `GET /api/v1/version` (the binary's package version, build SHA via `crates/server/build.rs`, schema level) |
| Gateway | `crates/server/src/gateway/` | The `/v1` surface: model list, `chat/completions` in OpenAI's shapes, `messages` in Anthropic's, the input-only `embeddings`/`rerank` surfaces in OpenAI's, and `responses` under the same `openai` protocol — each surface serves only the channels that declare its protocol *and* price the model under the surface's billing mode, and errors come back in the shape that surface's SDK parses. The relay that freezes before upstream and settles however the turn ends is shared by all four. Its own auth middleware, because a refusal here has to look like the client's own protocol's. It resolves the model's routes from the rows in `crates/core` once per request — one per channel, each a `(channel, version, weight, price)` plus the channel's healthy credentials — orders them with a weighted pick followed by descending weight (`route_order_stats`, cost-aware inside an equal weight tier since #438, health-aware since #499 — a process-local `RouteStats` EMA of time-to-first-byte and error rate scales each serving's effective weight, so a slow-but-alive channel counts as a fraction and an erroring one is dropped for a 60 s cool-down, the stats a routing hint on `Db`, never a billing fact), and freezes the dearest candidate's bound so whichever route answers stays inside the hold. A key's request group narrows the resolved serving candidates at admission, before routing, cache lookup and fallback. Ungrouped keys retain access to all channels; a group with no channels denies all. The admission snapshot remains in force for the in-flight request. A refusal before the first answer byte (unreachable, 429, 5xx) rotates to the next attempt — the picked channel's own credential pool first (issue #444: a credential-produced 429/5xx cools that key for a bounded minute while the turn retries on the pool's next key, same model same price), then the next route; a last route's 429 naming a short `Retry-After` is waited out once; a refusal after bytes flow is never retried. When every route of the requested model is exhausted the request may fall to a configured fallback model (issue #500): `oxsum.model_fallbacks` holds the ordered chain per model — mutable config replaced atomically, not ledger, because `channel_prices` is append-only — and the attempt loop walks the flattened `(model, route, credential)` triples, re-judging the key's allowlist, a mandate's `models` and the tier's allowlist for each fallback name (a denied model is skipped, never a refusal). The freeze bounds the dearest serving across the whole chain. The settlement records the answering channel and version plus `upstreamAttempts` (description v5) and, from v12, `requestedModel`/`servedModel` — which credential inside the channel answered stays operational detail, never a billing input — which credential inside the channel answered stays operational detail, never a billing input, and the surface's `(protocol, endpoint)` pair resolves into the `UsageAdapter` that reads its usage reports — `embeddings` reads `usage.prompt_tokens`, `rerank` reads `usage.total_tokens`. Pricing is in core, see docs/decisions.md. It notes each hold in the sweeper's watch table before taking it, and clears the row when the turn settles |
| Task relay | `crates/server/src/tasks.rs`, `crates/core/src/tasks.rs` | The `/v1/tasks` surface (issue #503): `POST` submits a long-running upstream job — a turn on a minutes timescale — freezing the declared bound and relaying `{baseUrl}/tasks`, `GET` reads the row back (the caller's poll is never a second upstream call), `POST …/cancel` asks upstream to stop and releases the hold either way. `oxsum.tasks` (migration 0061) carries the billing side: `hold_key`, `freeze_minor`, `state` (`submitted`/`running`/`succeeded`/`failed`/`cancelled`), `result_json`, `error_json`, `usage_json`. A `poll-tasks` periodic pass asks each open task's `{baseUrl}/tasks/{externalTaskId}` every 30s and settles on the terminal answer through `settle_task` — `succeeded` itemizes the result's `usage` against the channel's price, `failed`/`cancelled` release at zero as `released`, and the webhook (`task.succeeded`/`task.failed`) rides the same transaction. The hold is an ordinary `req-<task id>:hold`, so the sweeper's timeout is the backstop for a task upstream never finishes |
| Hold sweeper | `crates/core/src/holds.rs`, run by the jobs worker | The `sweep-holds` periodic job, two passes: the original settles watched holds older than `OXSUM_HOLD_TIMEOUT` at 0 with kind `swept`, releasing the whole freeze; the second walks `operations_past_lease` — an operation whose lease lapsed without settling — claims it under the `sweeper` owner (the CAS means only one worker does), sweeps the bound `hold_key` through the same `sweep_one`, and closes the operation `timed_out` at 0. The watch table (`oxsum.open_holds`) is a finding aid only: the ledger stays the source of truth, and the derived settlement key is the atomic guard against a late settlement landing alongside the sweep. See docs/decisions.md |
| Request operations | `crates/core/src/operations.rs`, `oxsum.request_operations` + `oxsum.request_attempts` (migration 0086) | The durable parent of every billable turn (issue #601): one `request_operations` row per gateway call or task submit, written before the hold binds under the unique `(organization_id, fingerprint)` — a replayed request re-reads the same operation, so a retry never mints a second turn record. The lifecycle `created → leased → running` is CAS-driven: `bind_hold` leases the row to the serving `AppState::instance_id` for `LEASE_SECS`, the turn's heartbeat extends it every 15 s, `note_running` marks upstream contact, and `settle_operation` closes it `succeeded`/`failed`/`cancelled` once — a raced double-settle answers `AlreadySettled`, never a second charge. One `request_attempts` row per upstream try is the failover audit: `record_attempt` opens it, `complete_attempt` ends it `answered` (carrying the winning usage), `refused` or `unreachable`. Read by `GET /api/v1/operations` (member, org-scoped — a consumption key sees only the operations it admitted), `GET /api/v1/operations/{operationId}` (with attempts) and `GET /api/v1/admin/operations` (all-orgs). Every write is best-effort after the idempotency claim — a lost operation row never fails a request, the sweeper's second pass is what a stranded one is for |
| Response cache | `crates/core/src/cache.rs`, `oxsum.cached_responses` (migration 0064), the gateway's `serve_cache_hit` | The response cache (issues #497, #645): `oxsum.cached_responses` keys `(organization_id, channel_id, model, prompt_digest)` — the historical column now stores a versioned HMAC of the complete admitted context: the exact caller and forwarded bodies, protocol-owned headers, the `ServingAccess` permission snapshot, the selected experiment and mandate, the primary route's price version and connection generation, and the discount — holding the response body, the original turn's usage and `source_entry_id`, the settlement it settled under. The policy lives on `channels.settings.semanticCache` (`{enabled, ttlSeconds}`; absent is disabled; legacy `excludeSystem` is accepted but ignored) and `Serving` carries the blob so the check needs no second read. The gateway fingerprints the context after the route pick and before any freeze, and on a hit runs the same hold-then-settle pipeline with the replay's own bound — `Charge::Cached` folds the stored usage's whole input into `cached_tokens`, so the hit prices at `cache_read` (or the input rate when the book has none), and the v10 settlement's `cache` block names `{sourceEntryId, similarity: 1}` with `upstreamAttempts: 0` — the same provenance lands on the usage row's `details.cache`. A miss's answer writes back after the settle — provider-reported usage only, non-streamed only, and only when the primary route itself answered — through a spawned `cache_store` (`ON CONFLICT DO NOTHING` keeps the first row a race writes). Org-scoping is absolute: the lookup's first filter is the organization, so one tenant's answer can never serve another's |
| Jobs worker | `crates/core/src/jobs.rs` (the table), `crates/server/src/jobs.rs` (the loop) | The durable periodic-work layer (issue #166): one `oxsum.jobs` row per scheduled run, claimed `FOR UPDATE SKIP LOCKED` under a 300-second lease — multi-instance safe, crash-resumable. Leader-required kinds (`sweep-holds`, `witness-checkpoints`, `statements`, `retention`, `sync-upstream-prices`, `upstream-bill-sync`, `usage-anchors`, `subscription-rollovers`, `plan-recognition`, `expire-lots`, `statement-past-due`, `reconcile`, `payment-fulfillment`, `reconcile-financial`, `close-month`) additionally run under a session-scoped advisory lock held on a dedicated connection for the whole pass (issue #281): a worker claiming a leader-required row whose lock is held hands the row back to `pending` — so a pass that outlives its claim lease is never duplicated mid-flight, and a crashed holder's lock frees with its connection. Kinds: `sweep-holds`, `deliver-webhooks` (unleadered: its rows are claimed individually, a second runner is throughput), `poll-tasks` (unleadered — the task relay's per-task upstream status pass; two workers racing one task's settle collide on the derived settlement key, which only one can win — issue #503), `payment-fulfillment` (5 s; recovers accepted merchant events and fulfills paid orders — issue #607), `sync-upstream-prices` (daily; scheduled only when `OXSUM_UPSTREAM_PRICE_SYNC` is set *and* `OXSUM_SECRET_KEY` exists to unseal channel credentials — issue #222), `upstream-bill-sync` (daily; pulls each channel's provider-billed cost for yesterday and diffs it against the day's upstream-cost estimate — issue #283), `witness-checkpoints` (hourly; publishes each organization's latest signed head to the configured witnesses — issue #231), `reconcile`, `statements` (the ended month's `close_month` + draft generation + overdue flip + the dunning sweep — issue #258), `usage-anchors` (daily; commits yesterday's sorted-map root over every customer's day-log head into each organization's ledger — issue #338), `subscription-rollovers` (hourly; rolls every active subscription whose period ended — issue #496), `plan-recognition` (hourly; recognizes completed UTC service days for versioned prepaid plans), `expire-lots` (one-minute; burns an open promo lot's unreserved remainder once its `expires_at` passes — issue #609), `refund-retries` (30 s, unleadered; re-issues `provider_pending` refunds — the refund row's own lock and the provider idempotency key serialize two workers on one refund — issue #608), `recover-deposit-credits` (30 s, unleadered; retries the wallet credit for x402 deposits whose transfer committed but whose `top_up` failed — issue #1089), `statement-past-due` (one-minute; flips an `issued` plan statement `past_due` past `due_at` and stamps `dunning_suspended_at` once `due_at + grace_days` passes — issue #612), `reconcile-financial` (hourly; runs `Db::run_reconciliation` over the day just closed — issue #613), `close-month` (the manual month-close the operator queues through `POST /api/v1/admin/closings` — issues #1090, #1096; the pass runs off the request path so a close that outlives the request timeout still seals fully, writes its per-organization progress to the row's `result` as it walks — what `GET /api/v1/admin/closings/jobs/{jobId}` answers — and re-queuing an already-sealed month seals only what a partial run left), `retention` (the batched `OXSUM_RETENTION_*` cleanup). A run failing five attempts lands `dead` — the `jobs_dead` reconciliation class's evidence — while a periodic kind re-enqueues an hour out; `close-month` has no cadence, so its dead run stays dead |
| Admin | `crates/server/src/admin.rs` | The platform admin's `/api/v1/admin` surface: channels and their price versions, organizations and adjustments, anomalies and the margin view, redemption-code minting — behind `OXSUM_ADMIN_TOKEN` in a middleware of its own, because this is not an organization's credential. The anomalies list scores each row 0–100 at read time (`crates/core/src/anomaly.rs`): the kind's base weighted by the charge ratio, upstream-cost shortfall, failover attempts and the request id's repeat count from `usage_records` — read-only, never an input to the charge. Store and rules are in core, see docs/decisions.md |
| Deposits | `crates/core/src/deposits.rs`, `crates/integrations/src/stripe.rs` | The single record of money arriving: one `oxsum.deposits` row per rail payment, keyed `(rail, organization_id, payment_ref)`, status-walking `pending → confirmed → credited \| reversed \| expired` with `entry_id` naming the ledger entry once credited. Rails today: `manual` (authorized manual receipts), `redemption` (`oxsum.redemption_codes` — SHA-256-only codes, `FOR UPDATE` claim, ledger credit under `redemption:<code_id>`, crash-resumable) and `stripe` (issue #201 — the caller's `idempotencyKey` stays the `payment_ref`, the Checkout session id and hosted URL live in `meta`, and the signed webhook confirms then credits under `stripe:<session_id>`; `stripe.rs` is the narrow client — form-encoded session POST, `Stripe-Signature` HMAC verify — env-gated by the `OXSUM_STRIPE_*` trio all-or-none at boot). The `x402` rail (issues #264, #282) credits a signed payment authorization in one request — `RailVerifier` is the seam with verify and settle legs: the real rail delegates both to an x402-rs facilitator sidecar (`OXSUM_X402_FACILITATOR_*`, all-or-none) that verifies on-chain and settles under the deposit row's `FOR UPDATE` so a `payment_ref` nonce settles at most once (`facilitator_tx_hash` on the row); the `Ed25519RailVerifier` stand-in checks the canonical-body signature against `OXSUM_X402_VERIFYING_KEY` and settles trivially — `payment_ref` is the signed `nonce`, and the credit replays under `x402:<nonce>`. The `hyperswitch` rail (issues #319–#320, `crates/integrations/src/hyperswitch.rs` — the narrow client) walks `pending → confirmed → credited` on the switch's `payment_*` webhooks, and a reversal issues `POST /refunds` whose `refund_*`/`dispute_*` webhooks walk the row's `meta` (`hyperswitchRefundId`, `refundStatus`, `disputedAt` — issue #360). The `solana` rail (issues #1117, #1139, `crates/integrations/src/solana.rs` — a narrow JSON-RPC client, no `solana-sdk`) follows Solana Pay: `POST /topups/solana` opens a `pending` intent whose `payment_ref` is a unique `reference` account key, the paying transaction must carry it as a read-only non-signer account; `/topups/solana/confirm` (or the 15 s `solana-deposits` poll job) runs `findReference` + `validateTransfer` through the `ChainLookup` seam — `SolanaRailVerifier` is the `RailVerifier` impl — and credits under `solana:<signature>` exactly once. Terms come from the `OXSUM_SOLANA_*` set (all-or-none at boot); `finalized` is the commitment default, `confirmed` a devnet flag. A `sol` intent is priced at open through the `PriceOracle` seam (`crates/integrations/src/pyth.rs` — Pyth Hermes): `resolve_rate` converts the `Crypto.SOL/USD` quote to `rateMicro` at 1 USD = 1 credit, refuses a stale (>60 s) or over-wide (>1% conf) quote rather than falling back, and the figure locks into `meta` with `rateSource: "pyth"` — settle only ever reads the locked terms. A USD-pegged intent prices at the fixed parity without an oracle call, and a `sol` devnet whitelist pins the static `OXSUM_SOLANA_RATE_MICRO` behind `OXSUM_SOLANA_DEVNET_STATIC_RATE=1`. The client pools the `OXSUM_SOLANA_RPC_URLS` endpoints (issue #1145): calls round-robin, fail over on transport or RPC-level errors, and a twice-failing endpoint sits out a ~30s cooldown — metric labels carry the endpoint host only, never the API key inside its URL. With two or more endpoints a validated transfer is cross-confirmed before it can credit (issue #1183): the same `getTransaction` re-runs on a second healthy endpoint, which must see the same successful transaction deliver the same amount to the same recipient on the same mint — a disagreement or an unreachable sibling reads as not-yet-verified (`solana_rpc_cross_confirmations_total{endpoint,outcome}` records it), and a lone mainnet-shaped endpoint warns at boot that its word stands alone. Verified-but-unsettlable transfers mark their own status rather than loop `pending` (issue #1142): `underpaid`/`overpaid`/`late` (plus `flagged` the screening writes, `refund_pending`/`refunded` the pull-payment refund walks) — `entry_id IS NOT NULL`, not the status name, is the money-in fact (`financial_facts`' cash-in and the `deposits_unbooked`/`deposits_mismatched` reconciliation predicates read it) — the operator exception queue `GET /api/v1/admin/solana/exceptions` lists them, and a refund is a pull payment repaying in the locked `asset`, never an auto-send. Custody (issue #1143): `OXSUM_SOLANA_MULTISIG_ACCOUNT` names the Squads v4 multisig account the deployment receives into — `crates/integrations/src/squads.rs` derives its `vault index 0` PDA offline (`find_program_address` hand-rolled on sha256 + a `curve25519-dalek` off-curve check, no `solana-sdk`) and the boot refuses a `payTo` that is not that vault, so the server holds no spend key; on a mainnet-shaped endpoint it is required — unset refuses the boot unless OXSUM_SOLANA_ALLOW_HOT_WALLET opts out (issue #1189); devnet boots with a loud hot-wallet warning With `OXSUM_SOLANA_SANCTIONS_ENABLED` (issue #1144 — required on a mainnet-shaped endpoint since issue #1179: unset refuses the boot, an explicit `0` boots under a warn) the `SolanaRailVerifier` also runs each of the validated transfer's debited funding parties — every decreased-balance signer for SOL (the funding source(s) *and* the fee payer, so a sanctioned source cannot hide behind a clean relayer, issue #1178), every decreased token account's `owner` for SPL — through the `SanctionsScreen` seam (`crates/integrations/src/sanctions.rs`: embedded OFAC SDN Solana list + optional file override + the Chainalysis free API behind a TTL cache) before `credit_solana_deposit` books; `flagged` parks the row on `deposits_solana_flagged` with `meta.screening` for the operator queue (`GET /api/v1/admin/deposits/solana/flagged`), an unavailable screen stays `pending` and retries — fail closed, never unscreened credit. Reconciliation (issue #1149): the `ChainLookup` seam also carries `scan_received` — `SolanaRpcClient` walks `getSignaturesForAddress(payTo)` paginated and keeps each transaction that delivered value into the vault in a whitelisted asset (a positive lamport or `payTo`-owned token-account delta, never `validate_transfer`'s marker/amount proof — a `payTo`-signed outbound send drops out on its own); `GET /api/v1/admin/solana/reconciliation/deposits.csv` exports the deposit table's side of the diff as RFC-4180 CSV and `POST …/reconciliation/scan` reports the signatures no `facilitator_tx_hash` records — both read-only | An optional Helius webhook (issue #1150) accelerates confirmation without ever trusting the push: `POST /api/v1/webhooks/solana` verifies Helius's `authHeader` echo in `Authorization` against `OXSUM_SOLANA_HELIUS_WEBHOOK_SECRET` constant-time, matches each entry's account keys to `pending` intents' `payment_ref` markers, dedups by signature in `oxsum.solana_webhook_deliveries` (migration 0138), and runs the same `credit_solana_deposit` walk the poll tick uses — the server credits on its own check; unset, the route is unmounted and polling stays the only confirm path |
| Subscriptions | `crates/core/src/subscriptions.rs`, `crates/server/src/admin/subscriptions.rs` | The entitlement leg beside the prepaid wallet (issue #496, migration 0061): `oxsum.subscription_plans` is the operator's catalogue (quota in credit minor units, `reset_period` `daily`/`weekly`/`monthly`/`never`, `allow_wallet_overflow`, `sort_order` — the order that also decides upgrade versus downgrade on a rebind); `oxsum.org_subscriptions` is one active binding per organization (a unique partial index), carrying `consumed_minor` and snapshots of the plan's `quota_minor` and `allow_wallet_overflow` so a mid-life plan edit never re-meters a running binding. Admission order is subscription first: `admit_subscription_draw` debits the period counter up to the freeze under the org's `pg_advisory_xact_lock` — the draw recorded on `oxsum.subscription_draws` under the hold's key, so a replayed hold draws once — then the wallet holds only `freeze − drawn`, and a fully covered turn holds nothing at all: the ledger refuses a zero hold, so the settle writes a typed zero-cost receipt (`Wallet::usage_receipt`, issue #603) — an evidence-only event under the hold's settlement key — instead of a fabricated hold, and the wallet is never touched. Settle charges the draw `min(charged, drawn)` and the wallet the rest, and the settlement description names the binding at v9 (`subscription.{subscriptionId, periodId, drawnMinor, chargedMinor}`) so `verify_charge` proves which entitlement paid. `oxsum.subscription_periods` is the audit: one row per window, closing `boundary` on rollover, `upgrade`/`downgrade` on rebind, `cancelled` on cancel — with the period's own quota snapshot. Rollover is lazy in `admit_subscription_draw` (an ended window rolls every boundary the quiet gap spanned before the draw lands) and eager on the hourly `subscription-rollovers` job; a `never` plan carries no end and so never rolls. The Stripe rail binds through `checkout.session.completed` (subscription-mode sessions carry `metadata.oxsum_plan_id`), renews on `invoice.paid` and cancels on `customer.subscription.deleted`, keyed on the unique `stripe_subscription_id` |
| Display currency | `crates/core/src/display.rs`, `Config::display_for` | The fiat rendering of a credit amount (issue #257): `DisplayCurrency` — ISO code, a decimal-text `rate_per_credit` and a decimals count — stored as a pair of `text` columns on `oxsum.organizations` (migration 0043). `Display::render` converts a minor-unit amount by pure i128 mantissa/scale arithmetic (half-up at the chosen decimals) — never a float — so the same amount renders identically in the statement PDF, the bills exports and the React dashboard. Resolution order is the organization's stored pair, then the `OXSUM_DISPLAY_*` default, then nothing |
| Credit notes | `crates/core/src/credit_notes.rs`, `Wallet::credit_note` | A reasoned credit the operator issues (issue #352, decision D12): one ledger entry — Revenue debited, Wallet credited, the reason as its description — and an `oxsum.credit_notes` row naming it. It moves no money and reverses no deposit; the refund and chargeback halves of D12 are separate, PSP-dependent work |
| Statements | `crates/core/src/statements.rs`, `crates/core/src/statement_pdf.rs`, `crates/core/src/heads.rs` | The monthly billing documents: `oxsum.statements` (one per organization and UTC `YYYY-MM`, `draft → finalized`, payment standing `pending | paid | overdue | suspended`, terms and due date snapshotted at issue, `log_from_index`/`log_to_index` pinning the ledger window the lines prove) and `oxsum.statement_lines` (the period's usage aggregated by channel and model). A statement's `paid_minor` is derived from the ledger — credit-line repayments settle the oldest draw first — so any money-in reconciles the book and there is no allocation table. `organizations.payment_terms_days` (migration 0013) feeds the due date (issue #124). `render_statement_pdf` (issue #205) renders a finalized statement to PDF bytes in pure Rust — `printpdf`, standard-14 builtin fonts, the `/verify` QR drawn as vector rects — so the export stays inside the single binary and reads only the stored lines. Finalizing appends a ledger anchor (issue #221): a marker entry whose document hash is the `statement-window/v1` digest folded over the covered entries' content hashes in log order, its description carrying the `statement-rollup/v1` digest over the canonical `StatementRollupV1` bytes — the statement row records `anchor_entry_id`, `anchor_log_index`, `window_hash` and `rollup_hash` |
| Usage reports | `crates/core/src/usage_reports.rs`, `crates/core/src/heads.rs`, `Wallet::{anchor_usage_report_in, usage_report_bundle}` | The end-user signed reports (issue #261): an organization bills its downstream customers out of a ledger that mixes every customer's usage, so a customer cannot verify a bill by reading the log. `POST /api/v1/org/usage-reports` mints `{endUser, from, to}` — `usage_report_subset` selects the `status='settled'` `usage_records` attributed to the `endUser` whose settlement entries book inside the (fully ended) span, folds their content hashes under `oxsum/usage-report/v1`, and `anchor_usage_report_in` appends an evidence-only marker with no Cala transaction whose `DocumentRef` binds that digest and whose description commits the canonical `UsageReportV1` `{endUser, from, to, entryCount, chargedTotalMinor, subsetHash}`. `oxsum.usage_reports` + `oxsum.usage_report_rows` (migration 0045) freeze the descriptor and the committed subset — a re-fetch serves the frozen rows, never a re-query — and the marker's `usage-report/<endUser>/<from>/<to>` idempotency key plus the `(tenant_id, end_user, from_date, to_date)` UNIQUE make one report per span ever. `usage_report_bundle` assembles the marker and every shown entry's inclusion proof under one head (each proven at that head's size) so a bundle is self-consistent while the ledger grows; `oxsum_verify::verify_usage_report` runs the offline check. Completeness is the org's signed claim, not a Merkle fact — the marker attests the subset, and the customer detects an omission as a count/total mismatch, recorded in docs/decisions.md. Share links (issue #300) live in `oxsum.report_links` (migration 0052): `scope` is `report` (one minted report) or `end_user` (one customer's issued reports), `token_hash` is the only form stored, and `resolve_report_link` touches `last_used_at` and answers expired, revoked and unknown tokens as the same `None` — the bill page turns that into one 404 |
| Evidence bundles | `crates/core/src/evidence.rs`, `Db::{mint_period_evidence, mint_statement_evidence, create_evidence_share, resolve_evidence_share}` | The version-2 whole-period export (issue #616, task T25): where a usage report commits a *claimed subset* for one `endUser`, an evidence bundle commits the organization's entire closed span — usage records, plan statements, invoice journals, payment orders and fulfillments, refunds, disputes, credit notes and the day-seal digests. `oxsum.evidence_bundles` + `oxsum.evidence_shares` (migration 0096): the mint builds a typed manifest of `{kind, id, digest}` rows (singular kinds — `usageRecord`, `planStatement`, `paymentOrder`, `refund`, `dispute`, `creditNote`, `daySeal`), each artifact digested under `oxsum/evidence-artifact/v1/<kind>` at write time and the manifest folded under `oxsum/evidence-manifest/v1`; an evidence-only marker with no money legs commits `oxsum/evidence-bundle/v1` → `manifestDigest` into the tenant ledger, idempotency-keyed once per `(organization, kind, scope)` so a re-mint replays. `bundle_json` is stored bytea-verbatim — every digest commits mint-time serialization, so downloads splice the stored bytes inside `{"data":` rather than re-serializing. The `scope` block carries the honest exclusions (`covered` the plural class names, `excluded` upstream costs/other orgs/out-of-span history/in-flight ops, `upstreamCostIncluded` recording whether `OXSUM_EVIDENCE_UPSTREAM_COST` exported the supplier figures — default off, `costBasis` always ships). `oxsum_verify::verify_evidence_bundle` re-digests every served artifact, refolds the manifest, checks the marker, adopt-verifies each committed entry into the head and verifies the note. Share tokens (`oxe-…`, SHA-256 stored, `expires_at`/`max_downloads`/`revoked_at`) resolve through one atomic UPDATE that spends a download; every dead-token case answers the same `410` |
| Rate limiting | `crates/core/src/ratelimit.rs`, `oxsum.rate_windows`, `oxsum.tpm_windows` | Three per-key allowances, three mechanisms. `requestsPerMinute`: a `RateLimiter` trait the gateway consults at admission, with two implementations `OXSUM_RATE_LIMIT_BACKEND` selects at startup — `memory` (the default), the in-process sliding window a single binary needs, and `postgres` (issue #498), `PostgresRateLimiter` over `oxsum.rate_windows`, one `FOR UPDATE`-locked row per limited key holding a bounded `timestamptz[]` of hits, so several instances behind a load balancer count one window on the database's `now()` instead of each keeping its own. Both fail open on a storage error — the wallet's `POOL_BUSY` is the real saturation refusal. `maxConcurrentHolds`: not process state — counted from the ledger's pending entries inside `hold_for_key`'s per-key lock (issue #130). `tokensPerMinute` (issue #203): a durable window, because it counts *settled* tokens — `record_usage` rolls each settle's input+output into `oxsum.tpm_windows` in its own transaction, one-second buckets pruned on write, and admission reads the trailing-minute sum plus the request's estimate via `Db::tpm_window`. `tokensPerMinuteScopes` (issue #209) adds a `scope` column to that table — `''` is the plain window, `tag:<name>=<value>`/`tag:<name>` a tag bucket a settle's `metadata` selects — so a `Db::tpm_window_scoped` read sums one bucket while Each/Concrete/Total all ride the same trailing minute and prune |
| Request idempotency | `crates/core/src/idempotency.rs` | The `Idempotency-Key` claims table (`oxsum.idempotency_records`, migration 0016): one row per `(organization, key)` carrying the request fingerprint, the minted request id and the stored answer. The gateway claims before the turn runs; a replay of a streamed turn is answered by the settled receipt the usage-row write completes the record with — the same write the turn, a disconnect's `Drop` and the sweeper all share, so a crash resolves the claim too (issue #132). The claim always completes, even on a turn that finished but whose bytes cannot be stored — a body that does not parse, or one over the `REPLAYABLE_BODY_BYTES` bound — is recorded as a `NOT_REPLAYABLE` marker (issue #1081) carrying the original status but a body that says the work happened and only its bytes were dropped. The marker keeps the row from sitting `in_flight` (where a retry would re-run the turn) and answers honestly: the bill and usage row still prove the turn |
| Guardrail pipeline | `crates/core/src/guardrail.rs` (the engine), `crates/server/src/guardrail.rs` (the callout), `crates/server/src/admin/guardrails.rs`, `oxsum.guardrail_policies` + `guardrail_bindings` (migration 0065) | The org-configured protection layer (issue #502): named policies — `keyword` (a regex list, each pattern `flag` or `block`), `pii` (the built-in scan over the answer's text, always a flag), `moderation` (an HTTP callout whose bearer rides the row as `secret_sealed`, the same AES-256-GCM story `api_key_sealed` uses) — bound by `guardrail_bindings` to a `channel` or `key` scope, plus `api_keys.required_policies` (the key's own requirement) and `mandates.required_policies` (a subset-checked narrowing stored on the row, never the signed blob). Resolution is per request inside `run`: `GuardrailSet::for_turn` folds channel binding → key binding → key required → mandate required into one deduplicated set, so a policy written or bound takes effect on the next call. The admin write paths invalidate the process-local `GuardrailCache` on commit (issue #1084) — a guardrail an operator writes holds on the very next turn, not up to a cache TTL later, so a `block` that should have refused is never a refusal that arrives half a minute late. `pre_call` judges the request's texts after the route pick and before the hold — a `block` answers 403 and costs nothing, a `flag` rides the settlement; `post_call` judges the completed answer — a `block` settles `Charge::Nothing` (the whole hold refunded) and still refuses, while a streamed turn's verdicts can only be recorded, which the v11 settlement's `guardrail` array marks `streamed: true`. Fail doctrine splits by phase: `pre_call` fails closed (a down endpoint must not admit an unscreened prompt), `post_call` fails open (the upstream cost is real either way) — see docs/decisions.md |
| Reconciliation | `crates/core/src/reconcile.rs`, `crates/core/src/financial_facts.rs` | The drift scan behind `GET /api/v1/admin/reconciliation` and the `/admin/reconciliation` page: every organization's ledger read against the oxsum-owned projections — usage rows, deposits, hold watches — one report entry per drift class with a count and a bounded sample. Read-only by design: it reports, it never repairs (issue #134). Beside it, `financial_facts.rs` is the durable financial reconciliation (issue #613): the eight-category read model (`usage`/`rated`/`entitlement`/`funding`/`earned`/`collected`/`refund`/`receivable` under `booking`/`service`/`payment` clocks — the same projection `GET /api/v1/business/financial-facts` and the customer's `GET /api/v1/org/usage-report` share), the `cost_coverage` `cost_basis`/provider-day breakdown, and the `reconciliation_runs`/`reconciliation_exceptions`/`reconciliation_repairs` memory the `reconcile-financial` job and the staff run/resolve/waive/repair endpoints write — a repair is an audited write, never a balance overwrite |
| Upstream price sync | `crates/core/src/upstream_sync.rs`, driven by `crates/server/src/jobs.rs` | The stored-versus-live side of upstream cost (issue #222): the daily `sync-upstream-prices` job probes each channel's `GET {baseUrl}/api/v1/pricing` — the channel must be another oxsum deployment — with the unsealed credential, and diffs every model's live `upstream` block against the stored `upstream_prices`. `oxsum.upstream_price_drift` is open state, not an event log: one row per divergent `(channel, model, field)`, upserted on re-detection, `resolved_at` set the moment the rates agree again — and each open broadcasts `anomaly.detected` at platform scope via `broadcast_event`. `oxsum.upstream_price_probes` records every probe's outcome (`ok`, `unreachable`, `invalid`, `auth`), so a failing channel leaves evidence instead of silence and never fails the pass. Open rows feed reconciliation's `upstream_price_drift` class |
| Upstream bill sync | `crates/core/src/upstream_bills.rs`, `crates/integrations/src/{openai_costs.rs, anthropic_costs.rs, bill_providers.rs}`, driven by `crates/server/src/jobs.rs` | The billed-versus-estimated side of upstream cost (issue #283, Anthropic impl #367): the daily leader-required `upstream-bill-sync` job asks each channel's `UpstreamBillProvider` for the day just closed's billed total — a `CompositeBillProvider` fans the channel's `protocol` out to the OpenAI Costs or Anthropic Usage & Cost admin API — and records it in `oxsum.upstream_bills` beside the day's summed `upstream_cost_minor`, at the `(channel, day)` grain the provider APIs expose. `channels.bill_key_sealed`/`bill_key_last4` hold the admin billing credential, sealed beside `api_key_sealed` and attached separately via the admin channel write's `billKey`. A provider that answers nothing records a coverage-gap day (`provider_billed_minor` NULL), never a false zero; drift over the alert threshold flags `anomaly.detected` once, latched by `reconciliation_entry_id`. The admin margin view surfaces the cumulative total as `providerBilledMinor`, channel-scoped beside `upstreamCostMinor` |
| Telemetry | `crates/server/src/metrics.rs`, `crates/server/src/telemetry.rs` | Two directions out. `/metrics` (issue #136): a per-app `PrometheusRecorder` in `AppState` — not the metrics facade's global slot, so a test reads back the exact counts it caused — rendered behind the operator token; instrumentation is at the call site (the router-edge middleware, the gateway's turn, the sweeper), and gauges that read the database refresh per scrape rather than on a timer. OTLP trace export (issue #224): `telemetry::init` builds the one `Registry` — env filter + fmt + the OTLP layer when `OXSUM_OTLP_ENDPOINT` names a collector — so every span both logs and exports under the same filter. The gateway wraps each turn in a `gen_ai.turn` span (`gen_ai.operation.name`, `gen_ai.system`, `gen_ai.request.model`, usage counts recorded at settlement, `hold taken`/`settle written` events at the phase boundaries); the span is held as a handle in the `Plan`, never entered, so it stays open through the spawned settle task without leaking across tasks. Batches export on the application's own tokio runtime — the async-runtime `BatchSpanProcessor`, not the default one, whose dedicated thread has no reactor for the async reqwest client. Attribute cardinality is the `/metrics` rule again: bounded vocabularies only, never a request id, organization, or key |
| Webhooks | `crates/core/src/webhooks.rs` (the queue), `crates/server/src/webhooks.rs` (the sender) | Outbound signed events (issue #144): `oxsum.webhook_endpoints` (URL, sealed signing secret, subscribed events, `balance_low_minor` latch pair — migration 0030) and `oxsum.webhook_deliveries` (one row per endpoint per event, migration 0018). The queue row is written inside the state change's own transaction — `request.settled` in `record_usage`'s, `org.suspended` in `set_suspended`'s, `deposit.credited` in the credit flip, `statement.*` in finalization/suspend/reconcile, `anomaly.detected` beside the anomalous usage row and the dead-letter mark — so a change and its notification commit or roll back together. `balance.low` arms per endpoint via `balanceLowMinor` and latches `balance_low_sent` on the crossing (cleared when a deposit lifts the balance back over). `budget.exhaustion_forecast` (issue #220) is computed inside `record_usage_balanced`'s own transaction: `forecast_key_budget` sums the window's committed spend off the ledger postings (the same predicate `hold_for_key` enforces), `forecast_exhaustion` projects the crossing in integer minor-days over the window's real length, and `enqueue_budget_forecast` writes the delivery plus the `budget_forecast_sent_for` latch on the key row (migration 0033) — once per key per window, re-armed by `update_key_constraints` or a new window. The keys dashboard renders the same projection as a per-key `budget` line. `org.credit_limit_exceeded` is the one exception: a refused hold has no transaction, so it announces at-least-once from the dispatch layer. The worker claims due rows `FOR UPDATE SKIP LOCKED` (pending → sending with a two-minute lease), opens the secret under `OXSUM_SECRET_KEY`, signs Stripe-style (`t=<unix>,v1=<hmac>` over `"{t}.{body}"`) and POSTs; failures reschedule on a backoff to a ten-attempt budget, after which the row is `failed`. The endpoint CRUD sits on the organization router — the secret is answered once at creation, never listed back |
| Email | `crates/core/src/email_tokens.rs`, `crates/integrations/src/mail.rs` | The verification and password-reset flows (issue #150): `oxsum.email_tokens` (migration 0019) keeps `oxt-` tokens as SHA-256 only, one row per mint with a `purpose` (`verify`/`reset`) gating consumption and `used_at`/`expires_at` enforcing once-ever and lifetime. The mailer is optional — the `OXSUM_SMTP_URL`/`OXSUM_MAIL_FROM`/`OXSUM_PUBLIC_URL` trio, all-or-none at boot — built on lettre's async SMTP; a deployment without it sends nothing and only the resend endpoint reports the absence. The same mailer carries a bill link (issue #315) and an invitation link (issue #567); a send failure is reported in the answer (`delivery: failed`) and never fails the mint. A send failure never fails the request it rode in on; the resend mint's sixty-second cooldown keeps the endpoints from being mail amplifiers |
| Device authorization | `crates/core/src/device.rs` | The device grant (issue #156): `oxsum.device_codes` (migration 0021) holds one row per tool request — the `oxd-` device code and the `XXXX-XXXX` user code both SHA-256 at rest, fifteen-minute-lived. The tool polls `device/token`; the user approves or denies on `/device`, which stamps approver and organization atomically. The key mints inside the successful poll's transaction — a secret is never at rest waiting on a poll — and is an ordinary organization key from then on |
| Anti-bot | `crates/integrations/src/antibot.rs` | The account-creation check (issue #154): Cloudflare Turnstile's `siteverify`, env-gated by the `OXSUM_TURNSTILE_*` pair (all-or-none at boot). Registration and invitation redemption verify the widget's token before any account work — a refused verdict is `FORBIDDEN`, an unreachable verifier `SERVICE_UNAVAILABLE`, and an unconfigured deployment runs both endpoints unchecked. The site key is public by design and reaches the page through `auth/methods`; the secret never leaves the server |
| Tiers and discounts | `crates/core/src/tiers.rs` + `discounts.rs` | Organization terms (issue #158): `oxsum.tier_profiles` — the capability package `organizations.tier` references (a shared requests-per-minute window and a model allowlist, enforced at gateway admission, never priced) — and `oxsum.pricing_discounts` (migration 0022), percent-off rows scoped by organization and/or model inside a validity window, keyed by `idempotency_key`. The most favorable matching row resolves at the turn's start and snapshots `discountPercent` into the settlement description (schema v4), so the mutable table reads "what applies now" while a settled bill recomputes from its own bytes |
| Admin audit | `crates/core/src/audit.rs` | The operator surface's memory (issue #160): `oxsum.admin_audit` (migration 0023), one append-only row per mutating `/api/v1/admin` call — dotted `action`, `target`, allowlisted `detail` (credentials never recorded) and the `idempotency_key` the write carried. The route writes the row after the mutation commits, so the log may omit on a crash but never describes a change that did not happen; a unique `(action, idempotency_key)` index makes a keyed replay the same event. `GET /api/v1/admin/audit` pages it newest-first over `(recorded_at, audit_id)` |
| OAuth | `crates/core/src/oauth.rs` (state and account resolution), `crates/integrations/src/oauth.rs` (the GitHub legs), `crates/integrations/src/oidc.rs` (the OIDC legs) | OAuth login (issues #152, #504): `oxsum.oauth_states` (migration 0020, + PKCE columns in 0066) keeps `oxo-` CSRF states as SHA-256, single-use and ten-minute-lived — an OIDC state's row also carries the `code_verifier`/`nonce` its authorize leg minted, returned by `consume_oauth_state_full` with the spend. `oxsum.oauth_accounts` links a provider identity to a user by `(provider, provider_user_id)`; `provider` is `github` or `oidc:{name}` so each configured IdP's `sub` namespace stays distinct. The callback resolves link → verified-email match → registration (refused in invite mode), then mints the session through the `session_for` the password path shares. The provider legs are plain `reqwest` over configurable or discovered endpoints — GitHub over base URLs a test stubs, OIDC over `.well-known` discovery cached per provider in a `OnceCell` — and the OIDC `id_token` verifies RS256 via `jsonwebtoken` with `iss`/`aud`/`exp`/`nonce` checked and `email_verified` required; an OAuth-registered account holds argon2 over a random secret, so no password ever opens it |
| Second factor | `crates/core/src/totp.rs` | TOTP (issue #504): hand-rolled RFC 6238 — HMAC-SHA1 over the 30-second step, six digits, ±1-step tolerance under `subtle::ConstantTimeEq` — plus the per-user storage the endpoints and the login gate share. `oxsum.user_totp` (migration 0066) keeps the shared secret sealed under `OXSUM_SECRET_KEY` like an upstream credential, gated by `confirmed_at` (an enrolled-but-unproved secret never locks anyone out), and `backup_code_hashes` for the ten single-use `xxxx-xxxx` codes minted at confirm, SHA-256'd like every token the project stores. A confirmed factor turns `Db::login` two-phase: `verify_password`, then rather than mint it answers `LoginOutcome::TotpRequired` behind `oxsum.totp_challenges` — `oxtotp-` hashed, single-use, ten-minute-lived, five-attempt-capped — and `POST /api/v1/auth/totp` trades challenge plus live code (or consumed backup code) for the `session_for` mint; `sessions.totp_verified_at` is stamped, the freshness gate a later issue may read |
| Metering | `crates/core/src/integration_credentials.rs`, `service_credentials.rs`, `metering.rs`; `crates/server/src/metering.rs` | Owner-issued business credentials store only secret hashes and explicit scopes/customer grants (0077). Issuance/revoke use current business authority and atomic immutable receipts/audit. Legacy global secrets are disabled. Core checks current scope/customer before ledger reads/writes; immutable metering authorization pins credential/customer/input/price/discount and finalization body. Opaque scoped hold keys prevent global watch/replay/projection collisions; caller event labels remain in settlement evidence. Price resolution requires the credential's business. Hold/settle use the existing wallet primitives and trusted sweeper, with `svc-<credentialId>` provenance. Each metered event also writes a `request_operations` row (`surface = 'metering'`, `key_id` NULL, fingerprinted by the hold key) closed `metered` on settle so an internal event is never confused with customer-billable usage (issue #604); `operations_past_lease` excludes the surface — a metering op has no heartbeating worker — and the `open_holds` sweep owns its lifecycle, settling it `timed_out`. |
| Pages | `web/` + `crates/web` | The dashboard is the React app under `web/` (issue #234), embedded into the binary and served at `/app` (`crates/server/src/spa.rs`); it owns every page — overview, top-up, bills, requests, usage, keys, members, webhooks, statements, reports, log, chat, settings, the auth pages, device and the admin console. The retired Topcoat dashboard (`crates/web`, issue #256) is reduced to a thin shell: the deliberately server-rendered `/verify` page — whose `?sample` link embeds the fixed public offline-consumer fixture and never looks up a deployment customer by display name (issue #637) — the public `/bill/{token}` page with its `bill.js` verifier script, and their stylesheet, mounted as an axum `fallback_service`, while the server `301`s every legacy `/dashboard/*`, auth and `/admin` path to its `/app` twin. The CSV and JSON export beside the bills list stays a server route (`/dashboard/bills/export.*`), because a download has to be a response (docs/decisions.md) |
| Request groups | `crates/core/src/groups.rs`, `crates/server/src/admin/groups.rs`, `oxsum.groups` + `group_channels` (migration 0070) | The key→channel scoping dimension (issue #508): a group is a named subset of one organization's channels, `PUT`-replaced atomically as mutable config, and `api_keys.group_id` assigns a key to one under a restrictive FK so deletion cannot broaden access. The gateway reads the key's channel scope once at admission (`key_channel_scope`) and filters the requested model, cache, retries and fallbacks; ungrouped keys reach all channels, empty groups reach none. The admin console manages groups in Channels, and the organization Keys page assigns groups and shows their readable channel names. Both group list APIs return stable `channelIds` and `{id, name}` channel identities. |
| Mandates | `crates/core/src/mandates.rs` | Signed spend mandates (issue #262): a key holder delegates a strictly narrower slice of a key's authority to a bearer who does not hold the key. `oxsum.mandates` (migration 0041) is the metadata row — cap, model subset, `not_before`/`not_after` — and `api_keys.mandate_signing_seed` holds the Ed25519 seed the key's mandates sign under, sealed like a channel credential. `POST /api/v1/org/keys/{keyId}/mandates` mints the signed blob; the delegate presents it in `X-Oxsum-Mandate` on `/v1/*`. Admission verifies the signature against the key's public half, then `hold_for_key` enforces window, model subset and cap under the per-key advisory lock — the committed figure summed from the ledger's own postings by the mandate id each entry writes as its provenance correlation, the same derivation `key_committed_in` uses per key. A settled delegated turn's v7 settlement description names the mandate `{id, hash}` so `/verify` proves which delegation authorized it |
| Entitlement | `crates/core/src/entitlement.rs`, `Wallet::entitlement_read` in `crates/core/src/wallet/keys.rs` | The "can this key call now" read (issue #501): `GET /api/v1/org/keys/{keyId}/entitlement` composes admission's own checks read-only — key liveness, org suspension, `modelAllowlist`, the RPM window, the TPM windows, the spend caps, open holds, a presented mandate's bounds — so a client learns the answer without spending a request slot, a window slot or a hold. `entitlement_read` is purely additive beside `hold_for_key`/`settle`/`release`: the ledger-side state read on one unlocked connection, member and team caps folded into one `budget_ok`/`remaining_budget_minor` (the tightest cap in force). Route-side, `RateLimiter::peek` reports the request window `admit` would answer without recording, `Db::tpm_window`/`tpm_window_scoped` read the settled-token windows, and `Entitlement::compose` names the first refusal in the documented order (key state → capability → rate windows → money → concurrency → delegation) with every constraint's verdict in `checks`. A presented `X-Oxsum-Mandate` verifies against the key's public half — an unverifiable blob is the `mandate_invalid` *answer*, not an error. The read is a snapshot, not a reservation: a racing request may spend the reported headroom, and the atomic admission checks stay authoritative. The keys page polls it into a Live column, skipping revoked keys whose answer cannot change |

## Directory plan

What exists today (`crates/doubleentry`, `crates/core`, `crates/verify`, `crates/server`, `crates/web`) stays as is; names and ownership are settled here so no decision is needed while coding:

```
crates/
  doubleentry/          Vendored pure proof primitives and isolated legacy conformance tests
  core/                 Domain layer: wallet, tenants, proof, identity (users, orgs, keys), pricing
    src/
      wallet.rs         exists: the wallet facade — struct, account handles, open/bootstrap,
                        the shared types and helpers; the `impl Wallet` method families live
                        in the `wallet/` leaf modules beside it (admission, funding_preview,
                        transaction_reads, holds, keys, settle, balances, credit, funding,
                        append, promo, plan, anchors, reads), split by domain per the module
                        rules
      tenants.rs        exists, shared-pool facade over many ledger facades
      billing.rs        exists: the input upper bound, the freeze, priced usage, the local
                        estimate, the settlement record, and the price book
      channels.rs       exists: channels, append-only price versions, credential sealing, and
                        the (channel, version, weight, price, upstream) routes a request
                        resolves once — one per channel serving the model (issue #168)
      proof.rs          exists
      heads.rs          exists: operator-signed tree heads (C2SP signed-notes) and the
                        verifying-key publication; the seed is OXSUM_HEAD_SIGNING_KEY
      db.rs             exists: the one pool plus oxsum's own migration runner
      users.rs          exists: registration, password hashing, login/logout sessions (B-4)
      orgs.rs           exists: organizations, memberships, roles, and invitation
                        links (issue #59)
      keys.rs           exists: API key mint, resolve, list, revoke
      sessions.rs       exists: session table reads, writes and renewal; login, logout,
                        and the Principal (key or session) the auth middleware resolves
      usage.rs          exists: the normalized UsageRecord, its attribution bounds,
                        and the oxsum.usage_records persistence beside the settlement
      adapters.rs       exists: the protocol-keyed UsageAdapter registry that reads
                        each channel's usage reports into the record (openai,
                        anthropic, gemini and tasks adapters today)
    migrations/         exists: oxsum's own tables (users/orgs/memberships/keys, channels
                        and their price versions, usage records). Create-table SQL
                        only, applied by oxsum's migration runner; Cala's official
                        migration chain manages shared engine tables
  verify/               Pure verification shared with the browser: the proof bundle,
                        verify_bundle, the signed-head and consistency checks, and the
                        money SCALE; wasm32-clean, re-exported by
                        oxsum-core so one implementation serves the server and the page,
                        and compiled to wasm under its `wasm` feature (src/wasm.rs) so
                        the page can run it in the browser (issue #284)
  server/               HTTP assembly: axum Router, error mapping, auth middleware,
                        exposing core as /api/v1 and the gateway as /v1
    src/gateway/        exists: the /v1 surface — router, OpenAI error shape, request
                        parsing, the SSE relay, and the turn that owns its own settlement
    src/admin.rs        exists: the platform admin's /api/v1/admin surface and its token
    src/bills.rs        exists: the bills export — the dashboard's two GET routes that
                        answer the page's list as CSV and JSON (issue #54)
  web/                  The server-rendered sliver the React app does not own (issue #256):
                        `src/pages_misc.rs` the `/verify` page and its stylesheet plus the
                        wasm-asset routes, `src/verify.js` the page's loader script,
                        `src/views.rs` the one plain layout, `src/bills.rs` the bills-export
                        row shape the server's download routes reuse, `style/main.css` the
                        tokens (see DESIGN.md), `verify-wasm/` the wasm-bindgen output
                        embedded into the binary (placeholders committed, the real
                        bundle from `scripts/build-verify-wasm.sh`, issue #284)
web/                    The React dashboard (issue #234): the whole member/admin surface,
                        Vite-built into `web/dist` and rust-embed'd at `/app`
```

Principle: **domain logic belongs in core; the gateway does protocol and orchestration only; server only assembles**. The litmus test — if the logic survives replacing the axum layer, it is in the right place. That is why the gateway is a module of the server crate rather than a crate of its own: everything it does is HTTP — routing, an OpenAI-shaped error body, request deserialization, and a relay whose lifetime is the response body's — while every number it charges by is computed in `crates/core/src/billing.rs` and every row it charges by is read through `crates/core/src/channels.rs`. Migrations follow the crate that owns the table (core's tables in `core/migrations/`), applied in dependency order at startup.

## Frontend/backend boundary

- External callers use REST/JSON; the contract is `crates/server/openapi.yaml`.
- The dashboard is a single-page React app (`web/`) served at `/app`; it talks to `/api/v1` in the browser, with no server-side page handlers. The bills export (`GET /dashboard/bills/export.csv` and `.json`) stays a server route — a download is a response, not a page — and the platform-admin pages call `/api/v1/admin/*` straight from the browser with the operator token, because that bearer credential is the deployment's and no session could hold it (docs/decisions.md).
- Two public pages stay server-rendered in `crates/web`, outside the React bundle. `/verify` is a plain form whose `verify.js` loader runs the `oxsum_verify` wasm build in the browser when the bundle ships (issue #284) — the verifier's bytes travel to the client rather than the client trusting a verdict the server rendered — and the form's native POST runs the same `oxsum_verify` on the server as the no-JavaScript floor. `/bill/{token}` (issue #302) renders a shared report from the capability token alone, with the same wasm check as a progressive enhancement (issue #305). `crates/verify` is wasm32-clean by design (uuid's wasm32 randomness solved with the `js` feature, see docs/decisions.md); its `wasm` feature exports the `verify_*` functions over wasm-bindgen, and `scripts/build-verify-wasm.sh` produces the bundle `crates/web` embeds — a build without the toolchain ships the committed placeholder and `/verify` stays on the server path.

## Auth and permissions

- API: an organization's API key in `Authorization: Bearer oxs-…`, or a session cookie from web login — both resolved to a principal (the organization, or the user plus their role in it) by middleware; handlers read the principal from the request, never from the path. Neither credential's plaintext is stored: the database keeps SHA-256 hashes and display prefixes.
- Web login: self-built session table (token hash, user id, organization id, expiry, revocation), cookie with HttpOnly, SameSite=Lax, Secure when the deployment says so; password hashing with password-auth (argon2). A session dies with its membership. Rationale in docs/decisions.md. The personal-session middleware resolves the cookie once and hands the verified value to handlers as a `PersonalToken` request extension (issue #1080): a business handler declares `Extension<PersonalToken>` and so cannot run without the check — the credential is enforced per request by the middleware stack, not left for each route to re-derive. An explicit machine credential header on a personal-only route is refused `FORBIDDEN`, so a key can never inherit the browser's ambient rights.
- Role rules: members list and revoke only the keys they created (anything else is 404), owners and admins see and revoke all; roles constrain sessions, not keys. One exception, and it is deliberate: managing memberships needs a session in the owner or admin role, so a key is refused there even though it acts as the whole organization — a key is not a person and names no role (docs/decisions.md, "membership management is a person's action"). The member list itself stays readable by every member.
- Between customers: trusted scoped repositories, immutable compound ownership mappings and least-privilege runtime credentials. No customer RLS claim or direct customer SQL access is made. Qualified oxsum SQL and a fixed engine search path avoid pooled scope leakage. A new customer adds rows, never a schema/table/index/partition family.
- Planned:
  - Last-used timestamps on API keys, see TODO.md.
  - See docs/decisions.md and TODO.md.

## Core data flows

### Billing for one streaming call

1. Before relaying an LLM request, `POST holds` freezes an upper bound.
   - The pool accounts book a debit in the pending layer, split promo → bonus → wallet → credit — `Equity:Promo` (the balance that can expire) funds what it can, `Equity:Bonus` next, `Liabilities:Wallet` carries what it can, and `Liabilities:CreditLine` carries the rest while undrawn credit remains; available balance drops accordingly.
   - All four pools carry native Cala available-balance controls. The adapter additionally requires nonnegative settled, reserved and available amounts, and binds every release to its original remaining per-pool reservation. These checks and the actual-entry evidence append share the customer financial transaction.
   - The hold's promo share pins its funding lots in the same transaction (issue #609): `oxsum.promo_draws` records which `oxsum.promo_lots` rows, in expiry order — soonest-expiring first, never-expiring last — the hold's `remaining_minor` decrement went to, so a settlement debits the rows admission named rather than re-scanning.
   - A gateway request does this itself, before it opens the upstream connection: the freeze is computed in `crates/core/src/billing.rs` from the request text and the output ceiling, and its refusal is answered as OpenAI's 402.
   - Before the freeze, admission enforces the organization's tier (issue #158): the profile's model allowlist refuses a model it does not name (403), and its `requests_per_minute` spends one rolling-minute window keyed on the organization — shared by every key it owns — beside the key's own allowance below. The tier is never a pricing input.
   - Beside the price version, the turn also resolves its discount once at start (`Db::discount_percent`): the single most favorable `pricing_discounts` row matching the organization, the model and the moment. The snapshot rides the turn into the settlement, where it scales the summed numerator down by `percent` — one ceiling division — before the freeze's `min` applies.
   - Suspension gates the same point (issue #162): `organizations.suspended_at` is read inside `hold_for_key` and `hold` — every admission path shares them — under an org-scoped advisory lock the hold takes shared and `Db::set_suspended` takes exclusive, so a hold either observes the flag or committed before it. A suspended organization's in-flight holds still settle and money-in still lands: the flag writes nothing into the ledger. Suspending enqueues `org.suspended` for the organization's subscribed webhook endpoints in the flag's own transaction; a replayed flag emits nothing. The `statements` job's dunning sweep sets the same flag itself (issue #258): an opted-in organization (`dunning_grace_days`) whose finalized statement stands unpaid past `due_date + grace` is suspended with `dunning_suspended_at` marking the sweep as the suspender, and a later pass lifts a sweep-set suspension once nothing unpaid stands past grace — or when the grace is switched off — while a suspension the operator set by hand (`dunning_suspended_at` NULL) is never the sweep's to undo.
   - Key constraints are enforced inside `Wallet::hold_for_key`, in the transaction that holds the per-key advisory lock and the locked key row (issue #120): the model allowlist is checked against the model the gateway names, and the spend limit reads the constraint row in force — a `budget_duration` makes the committed read periodic, counting the current UTC window's settled charges plus every outstanding hold whatever its age. A replayed hold answers before either check, so a retry cannot be refused by a constraint that changed after its first landing. The wait for that per-key lock happens off the pool (issue #486): `hold_for_key` first queues on an in-process semaphore keyed by the same lock hash, so a hold that is only *waiting* holds no pooled connection — one busy key cannot starve the shared pool for every tenant — and a queue wait outlasting 5 s refuses `POOL_BUSY` like a saturated checkout.
   - A member's budget is checked in the same window (issue #162): `memberships.budget_limit_minor` — set on `PATCH /api/v1/org/members/{userId}` — caps the committed spend summed over every key `api_keys.created_by` attributes to the member. The membership row is locked for update inside the hold transaction, so two of the member's keys cannot both slip under the cap; the sum itself is the ledger's — settled charges plus outstanding holds, same provenance `key_committed_in` reads.
   - A team's budget sits between the member and the organization (issue #440): `oxsum.teams` (migration 0059) names a subgroup of members carrying `budget_limit_minor`, `memberships.team_id` assigns a member to at most one. When the minting member's team carries a cap, `team_committed_in` sums the committed spend across every key the team's members minted — the same postings read `member_committed_in` aggregates, grouped by roster — inside the same locked window, so a hold is refused `KEY_LIMIT_EXCEEDED` the moment `committed + minor` crosses it. The check orders key → member → team → organization credit line, each its own bound; a member with no `team_id` reads no team cap, and committed spend follows the roster — moving a member changes which cap their *next* hold sees, the money their keys already spent traveling with them.
   - A presented mandate's bounds run in the same window too (issue #262), after the key's own: the entry writes the mandate id as its provenance correlation, so `mandate_committed_in` sums settled charges plus outstanding holds under that id — the same postings sum, sliced by the delegation instead of the key. A settle copies the hold entry's correlation onto the charge the way it copies the actor, so the mandate's committed total stays ledger-derived across the hold → settle handoff and a racing second delegated hold cannot both fit.
2. When the stream ends, the settle is one transaction (issue #602, D05): the ledger entry — the release-and-charge for a held turn, the typed zero-cost receipt for a fully entitlement-funded one — the subscription draw's consumption, the winning attempt's usage, the operation's terminal row, the `oxsum.usage_records` row and the watch-row clear all commit or roll back together, so a crash mid-settle leaves no money moved without the operation that explains it. The ledger entry still does its two things:
   - Books a reversal in the pending layer, releasing each pool's slice of the hold
   - Charges actual usage in the settled layer, promo pool first, moving pools → revenue
   - The hold's pinned `promo_draws` close in the same transaction (issue #609): each draw's `charged_minor`/`released_minor` sum to its reservation, a released share returns to its lot while the lot is open — and burns `debit Equity:Promo / credit Equity:PromoExpiry` when the lot already closed, so expired promo never returns to refundable money.
   - A turn whose freeze the subscription covered whole holds no wallet reservation to release: `usage_receipt` writes an evidence-only marker with an empty transaction list carrying the same `Settlement` description, so the turn is recorded and provable while no balance, hold or revenue figure moves (issue #602).
   - `FinancialOp` owns Cala's hook-capable `DbOp` and sole COMMIT. Borrowed `_in` helpers use its connection; actual Cala entries are read and validated before evidence is appended. Post failures poison the operation. Customer queue permits span COMMIT; customer SQL guards remain the distributed authority. No helper acquires a second pool connection while holding source locks.
   - The same limit checks the release as a backstop, so the amount it gives back cannot exceed what holds reserved. The pairing itself is one-to-one: a settlement names the hold it releases, and the hold's entry is the amount — see docs/decisions.md.
   - The gateway settles when the relayed stream ends, and the settlement is awaited before the stream closes, so a client that read a stream to its end reads a settled bill. The write runs in a task of its own, so a client that hangs up while it is being appended cannot cancel it; a client that hangs up before that cancels the upstream call and settles what had been forwarded from a local estimate.
   - Inside the settle's transaction, the same path writes the turn's normalized usage row to `oxsum.usage_records` (`crates/core/src/usage.rs`, issue #102): the full dimensions pricing looks at, the caller's attribution, and `usage_details.provider_raw` — the mutable-store data an immutable entry description cannot hold. The entry stays the source of truth; a failed row write rolls the settlement back with it, and the sweeper retries what the turn could not finish.
   - After the settle commits, the turn also writes one `oxsum.request_log` row (issue #505): the per-request operational record a billing dispute or an SRE query actually reads — request id, the settlement `entry_id` it joins, requested and served model, channel, `admissionOutcome`, token counts, `ttft`/`total` latency, charge and `upstreamAttempts`. The write is deliberately *not* inside `record_usage_in`'s transaction — it rides beside the settle's success but free to fail, a logging failure traced and dropped, never a failed request (`crates/core/src/request_log.rs`). A request admission turned away before a hold logs a `refused` row off `record_refusal` — `admissionOutcome: refused`, zero charge, `error_kind` naming the cause — so the surface answers "which requests were turned away" without a ledger join. The retention job sweeps rows past `OXSUM_RETENTION_REQUEST_LOG_DAYS`.
   - The same write also rolls the turn into `oxsum.usage_daily` in the same transaction (issue #126): one row per `(tenant, booking day, key, channel, model)` sums turns, tokens and charge. The day key is the settlement entry's `booking_date` — the ledger's day, not the write's instant — so the rollup agrees with the statement period's seam. A replayed usage write inserts no row and rolls nothing; a usage row whose settlement entry is missing aggregates nothing and stays reconciler-visible drift.
   - The same write also refreshes the customer's **usage day log** (issue #337): one row per `(tenant, endUser, booking day)` holding the day's settlement count, the Merkle root over that day's settlement content hashes in log order, and the domain-tagged day leaf. The root is recomputed from the settled rows rather than appended incrementally, so it can never disagree with the rows it claims; a day with no settled usage has no row. A later stage anchors these leaves in the ledger and carries them in the report bundle, which is what turns "completeness is the organization's claim" into a proof (docs/decisions.md, 2026-10-22).
   - The same write also records `upstream_cost_minor` (issue #112): `Price::upstream_cost` resolves the same set the turn priced under and prices the usage at upstream's rates, so the row holds what the platform paid beside what it charged. The column is nullable by design — untracked, not zero, for a price without an `upstream` block, a swept turn, or history — and `Db::margin` sums the pair per `(channel, model)` for the admin margin view, counting the NULLs as `untrackedTurns`. Beside it `cost_basis` (issue #604, migration 0089) names how the figure was derived — `real_attempt`/`cache_reuse`/`estimate`/`missing`/`provider_reconciled` — so an allocation pass reads provenance directly rather than inferring it from `kind` and the NULL; a `cache_reuse` row made no upstream call (`upstream_attempts` 0), and a released or swept event is `missing`, never a fabricated zero. Upstream cost never enters a settlement description or an organization-facing endpoint.
3. Each step carries its own `idempotencyKey`, so retries are safe. For a gateway turn the hold's key is derived from the request id the response header carries (`req-<id>:hold`), and the settlement's key is derived from the hold's (`oxsum_core::settlement_key_for`).

### The hold sweeper

1. The gateway notes each hold in `oxsum.open_holds` *before* taking it, and deletes the row when the turn settles — however the turn ends, including the `Drop` path for a client that disconnects mid-stream. Historical raw holds retain their watch rows and remain sweepable; customer creation and settlement of raw holds are forbidden (#625). Their gateway context is empty, so a swept legacy hold remains an anomaly rather than a reconstructed turn. A row without a hold (the process died in between) heals itself: the sweeper deletes it when the hold is not there.
2. Every 60 seconds — one `sweep-holds` run off `oxsum.jobs`, whose chain the jobs worker keeps — the pass settles the rows older than `OXSUM_HOLD_TIMEOUT` at 0 with kind `swept`: the whole freeze is released and the settlement record marks the anomaly. The sweep writes the same usage row — zero counts and zero charge, with the attribution the watch row kept, so the row says whose turn timed out. A hold younger than the timeout is never touched — "old but still streaming" is excluded by the timeout contract, which must exceed the longest possible single request.
3. The sweeper and a late settlement share the derived settlement key, so both cannot take effect: whichever appends first wins, the other sees `Conflict("hold already settled")`, and the row is cleared either way.
4. A settle that keeps failing is counted on the row (`sweep_attempts`, `last_error`, `last_attempt_at`): at ten failures the row is dead-lettered — `dead_at` is set, the minute cadence drops to an hourly retry, and the hold surfaces to the operator three ways: the `holds_dead_lettered` reconciliation class, `deadAt` on `GET /api/v1/admin/holds`, and the `oxsum_holds_dead_lettered_total` / `oxsum_dead_holds` series. Dead is a reporting state, not a discard: the freeze stays stranded until a pass finally settles, which is why the hourly retry keeps running. See docs/decisions.md.

### User bill verification

1. Every booking returns a `contentHash` in the receipt; users keep it.
2. To verify, `GET entries/{id}/proof` returns the entry source, inclusion proof and tree head.
3. The client recomputes the hash from the source, checks it against the saved `contentHash`, then links the hash to the tree head with the proof. A single flipped byte in the source fails verification.
4. Why the user should trust the tree head itself: the operator signs each head (`GET /api/v1/log/head`), `GET /api/v1/log/key` publishes the verifying key, and `GET /api/v1/log/consistency?from=` proves that the current head extends one the user archived. The bills page runs that check for the user automatically: it archives the signed head in the browser's `localStorage` keyed by the log's origin, verifies the signature on every visit, and on growth fetches the consistency proof and verifies it in the browser through `oxsum_verify` (`web/` — the React bills page, issue #92; the check moved off the retired Topcoat crate with issue #256). Third-party witness cosignatures close the remaining trust in the operator's own key (issues #231, #259): `OXSUM_WITNESS_URLS` publishes each head to external `tlog-witness` endpoints whose cosigned notes are stored and served on `GET /api/v1/log/checkpoint`, and `OXSUM_WITNESS_KEYS` pins which `cosignature/v1` key each witness's line must verify against — served as `witnessKeys` so `oxsum_verify::verify_witnesses` can check them (see docs/decisions.md and the "Anchored heads" section of docs/user-guide.md). A deployment can also *be* one of those witnesses (issue #260): `OXSUM_WITNESS_SIGNING_KEY` + `OXSUM_WITNESS_TRUST` mount `POST /add-checkpoint`, which cosigns a foreign log's head only when it provably extends the head this witness last vouched for — the served head in `oxsum.witness_served`, every returned note filed append-only in `oxsum.witness_vouched`.
5. The price side of a settlement closes the same way (issue #204): a settlement description names `(channel, model, priceVersion)`, and the bundle carries a `price` link — the canonical row bytes plus a checkpoint the operator signed under `oxsum/price-catalog/<channel>`, `size` = the version, `root` = the tagged-BLAKE3 row hash (`oxsum/price-catalog/v1`), under the same `OXSUM_HEAD_SIGNING_KEY`. Signing is stateless and deterministic over (key, origin, version, row), so `receipt_proof` re-renders the identical note whenever it runs — a v1 bundle still verifies after v2 lands, and `GET /api/v1/log/price-head` serves the same checkpoint on demand; there is no snapshot table to drift. The verifier hashes the bundle's `row` string verbatim — the same pinned-wire rule `verify_charge` applies to descriptions — so the server never gets a second chance to spell the price.
   The *customer* terms of a sale-priced settlement close the same way on their own plane (issue #600): the v14 description may commit a `sale` digest — the resolved `SalePriceSnapshot`'s tagged-BLAKE3 hash under `oxsum/sale-catalog/v1` — and the bundle then carries a `sale` link beside `price`, the canonical snapshot row plus a checkpoint signed under `oxsum/sale-catalog/<businessId>` (`size` = the book version, `root` = the digest). The canonical row binds only the customer-visible identity — organization, model, book/draft/legacy provenance, effective window, and the `SalePrice` (which cannot carry `upstream` costs) plus `discountPercent` — so the evidence can never attest a supplier rate. `oxsum.sale_snapshot_digests` stores the canonical row once, keyed by its content-derived digest, so `receipt_proof` serves the identical bytes the settlement committed and `GET /api/v1/log/sale-head` re-signs the same note on demand. `verify_sale_head` reports `NotSalePriced` on a record committing no digest — a wholesale checkpoint must never be read as proving customer terms — and the gateway resolves and commits the digest at admission: `resolve_sale_price` runs once per request beside the route pick, a resolved snapshot replaces the organization's discount and reprices the freeze on the `SalePrice`, and a sale-priced turn keeps to the requested model (no cross-model fallback — issue #603, D04/D05).
6. A finalized statement closes the loop on the *rollups* too (issue #221): finalizing appends an anchor marker to the organization's ledger whose document hash is the window digest — `oxsum/statement-window/v1` folded over the covered entries' `contentHash` bytes in log order — and whose description carries the rollup digest (`oxsum/statement-rollup/v1` over the canonical `StatementRollupV1` bytes), while the statement row records `anchor_entry_id`/`anchor_log_index` plus the two digests (`windowHash`, `rollupHash`). The detail endpoints (org and admin) serve the anchor object, and `oxsum_verify::verify_statement_anchor` re-runs the client-side check — window fold equality, canonical-rollup digest equality, and on a signing deployment the note attesting the head at exactly `logIndex + 1` — so a verified bill also proves no covered entry was dropped, inserted, reordered or repainted.
7. The whole verification chain runs in the browser (WASM after hydration); the server only hands out raw bundles and never takes part in the verdict.

### The Solana top-up rail

The `solana` deposit rail (the batch under issue #1117) walks one intent from open to credit or exception. The server holds no spend key — `payTo` is the deployment's Squads v4 `vault index 0` when `OXSUM_SOLANA_MULTISIG_ACCOUNT` pins it (issue #1143) — so paying out is always an operator act on the multisig, never a server transaction.

```mermaid
flowchart TD
    open["POST /topups/solana<br/>open intent"] --> price{"asset priced how?"}
    price -->|"sol whitelist"| pyth["Pyth Hermes quote<br/>(issue #1139)"]
    price -->|"pegged / devnet / legacy"| static["static or 1_000_000 parity"]
    pyth --> lock["lock asset + rateMicro into meta"]
    static --> lock
    lock --> pending["deposit pending<br/>payment_ref = reference"]
    pending --> wallet["customer wallet pays<br/>reference as read-only marker<br/>(Solana Pay QR, issue #1141)"]
    wallet --> locate["confirm endpoint or<br/>15s solana-deposits poll<br/>findReference + validateTransfer"]
    locate -->|"provably unpaid"| pending
    locate -->|"lookup failed or<br/>candidate unconfirmable"| defer["deferred — stays pending,<br/>never feeds the sweep"]
    defer -->|"next pass retries"| pending
    locate --> valid{"the located transfer<br/>judged on locked meta"}
    valid -->|"blockTime ≥ expiresAt"| late["late → exception queue"]
    valid -->|"blockTime unreported"| defer
    valid -->|"under-delivered"| under["underpaid → exception queue"]
    valid -->|"honoring, exact or over"| screen{"sanctions screen<br/>(issue #1144)"}
    screen -->|"payer hits a source"| flagged["flagged → operator review"]
    screen -->|"screen unreachable"| defer
    screen -->|"clear or gate off"| credit["credit opened amount<br/>solana:signature — once ever"]
    credit -->|"delivered > expected"| over["overpaid: credit stands,<br/>surplus on the queue"]
    late --> queue["GET /admin/solana/exceptions<br/>customer: /topups/solana/deposits"]
    under --> queue
    flagged --> queue
    over --> queue
    queue --> refund["pull-payment refund (issue #1142)<br/>refund → refund-address →<br/>refund-approve → multisig pays →<br/>refund-complete → refunded"]
    pending -->|"expiresAt lapses unpaid,<br/>verified unpaid this pass"| expired["expired — a payment that<br/>landed before expiresAt still<br/>credits; blockTime judges lateness"]
    expired -->|"re-verified: payment<br/>landed before expiresAt"| credit
    expired -->|"payment landed<br/>after expiresAt"| late
```

The poll is unleadered, so expiry is verify-then-expire keyed per row (issue #1174): the pass collects the ids it itself verified `Unpaid` — and only a located, judged answer counts; a lookup `Err` (`find_reference` or `validate_transfer`), a `TemporarilyUnavailable` screen, a missing `blockTime`, or a settle refusal all return the typed `SolanaCredit::Deferred`, which leaves the row `pending` and never enters the sweep list. The sweep also carries a finality grace: an `Unpaid` verdict expires the row only when the pass's verify began at/after `expiresAt + 120 s`, so a payment that landed just before the deadline but is not yet finalized-visible cannot be swept under it. A second instance may still expire a row mid-verify — that instance's verdict is genuine — so an `expired` row also re-verifies: a payment whose `blockTime` precedes `expiresAt` rescues into the ordinary credit walk, and the poll rescans `expired` rows whose `expiresAt` fell inside the last 24 h (capped at 64) through the same credit path, so a sweep that raced ahead of a landed payment can never strand it.

Two branches run beside it: the RPC failover pool (`OXSUM_SOLANA_RPC_URLS`, issue #1145) that `findReference`/`validateTransfer` call through — round-robin, a twice-failing endpoint sitting out a ~30 s cooldown — and the reconciliation pass that reads every `solana` row against `payTo`'s on-chain signature list (issue #1149). The optional Helius webhook (issue #1150) mounts `POST /api/v1/webhooks/solana` — a push only re-runs the matching intent's own verify sooner, the server still credits on its own check; unset, the route is unmounted and polling stays the only confirm path. The wallet-adapter pay button (issue #1147) mounts beside the QR on the dashboard — a convenience the customer may ignore, not a rail change. The local test-validator e2e suite (issue #1152) is the remaining follow-up.

## Core entities

Cala's pinned official migrations own engine tables; `crates/core/migrations/` owns domain, scope and evidence tables.

- Organization 1-to-1 customer evidence stream and account mapping; tenant IDs remain UUIDs without dashes. The Business credits journal is shared. Counterparty balances are customer-attributed, so a call never writes a Business-wide balance.
- User many-to-many organizations, via memberships carrying a role (owner, admin, member). Registration creates one of each.
- Organization 1-to-many API keys; a key holds no balance itself, it is a credential resolving to its organization.
- Organization 1-to-many invitations (issue #59): a token link that registers a user straight into the inviting organization's memberships.
- User 1-to-many sessions (web login): built; a session acts as the organization the session row names, switched through `POST /api/v1/session/organization` or the dashboard's org switcher (issue #58).
- Every ledger's fixed accounts — the original nine plus the five the plan-fee journals added (issue #611):
  - `Liabilities:Wallet`: purchased balance, overdraft forbidden
  - `Equity:Bonus`: granted credit — the signup bonus and admin grants; settlement draws it after promo
  - `Equity:Promo`: promotional credit in live lots (issue #609) — the balance that can expire, so a hold draws it before everything else
  - `Equity:PromoExpiry`: the sink expired or cancelled promo burns to — a net-zero move out of the spendable pool, never a route back to refundable money
  - `Liabilities:CreditLine`: the drawn-down half of an organization's credit limit (issue #122) — its balance is undrawn credit; a hold or charge debits it exactly as it debits the wallet
  - `Assets:CreditFacility`: the commitment memo paired with the credit line — its debit balance is the granted limit, so what the organization owes is `limit − line balance`
  - `Assets:Cash`: money received from top-ups and plan-fee payments
  - `Income:Usage`: revenue recognized on settlement
  - `Equity:Adjustments`: operator-side money that is neither cash nor usage revenue — admin adjustments and the signup bonus draw on it, so grants and deductions stay out of the income line
  - `Assets:Receivables`: the open plan-fee balance a posted journal carries — what the customer still owes after the close's accrual
  - `Income:PlanFees`: the sold version's period fees, recognized at close — separate from usage revenue so a bill never blurs the two
  - `Income:Discounts`: the contra-revenue a credit-note correction or grant write-off carries
  - `Liabilities:UnearnedPlanFees`: the original `planPeriod` prepay: v1 close reclassifies it into receivable; v2 completed service days release it into revenue
  - `Liabilities:RefundPayable`: what a voided settled journal owes the customer back — the unwind destination when the receivable was already clear
- The pools a hold can draw are Promo, Bonus, Wallet and CreditLine, each carrying native available controls plus adapter layer/source invariants, in promo → bonus → wallet → credit order — most-restricted money first. A hold reserves against what each pool carries — a pending debit on each pool it draws, so no pool's reservation exceeds what it holds — and a settlement releases exactly that split and charges in the same order. A deduction draws Bonus first as well. Granting or resizing the credit limit books the delta `debit CreditFacility, credit CreditLine` under the customer financial guard, and the line's own funding rule refuses a shrink below what is already drawn; a top-up credits the drawn part of the line first and the remainder to the wallet, so paying in repays debt before it adds own funds. What callers see stays one balance: every balance read sums the pools (undrawn credit included in `available`), while `creditLimitMinor`/`creditUsedMinor` report the facility separately. Historical grant reclassification belongs to the previous engine; the fresh Cala generation provisions distinct purpose rows and does not migrate old monetary storage.
- `oxsum.promo_lots` (migration 0092, issue #609) projects the promo pool into per-grant lots — `source` (`admin`/`grant`/`bundle_promo`/`legacy_migration`) and `source_ref` as the idempotency anchor, `remaining_minor` the unreserved fundable part, `expires_at` NULL for never — and `oxsum.promo_draws` pins which lots each hold's promo share took. The `expire-lots` job closes due lots once a minute, burning the unreserved remainder to `Equity:PromoExpiry`; a cancellation does the same for a refund, so promo can never convert back to cash. The bonus pool's aggregate balance migrated lazily into a never-expiring `legacy_migration` lot on the first open under this model, net balances unchanged. Every transaction that writes either projection takes the customer financial guard before its first promo row lock (issue #723): a hold pins its lots under that lock, so expiry, cancellation, settlement, granting and the legacy migration must acquire it first too — otherwise one side holds the append lock while waiting for a lot row the other locked while waiting for the append lock.
- One entry has many postings. Each posting sits in the settled or the pending layer, and the entry must balance within each layer.
- The customer Merkle log's leaves are canonical accounting-evidence record hashes, including actual monetary effects and explicit evidence-only events.

## Deployment

- One binary `oxsum` plus PostgreSQL 17. All configuration from environment variables, see `.env.example`.
- The database runs locally via `compose.yaml`. The production runbook — backup, restore, migration ordering, upgrade/rollback and key rotation — shipped in docs/development.md's "Deployment runbook" (issue #174).


## Authorized manual receipts (#624)

`manual_receipts.rs` stores immutable customer/key/reference/amount/reason and the operator authorization audit in one transaction before money moves. A distinct authority type is supplied by the authenticated deployment handler. Stable receipt UUIDs derive ledger keys, so an interrupted append/deposit/statement reconciliation can be recovered by the identical request. This bounded recovery path precedes T11/T15 transaction and payment-order work; there is no automatic recovery scan yet. Customer topups always refuse. Shared HTTP funding fixtures live only in `tests/support`, outside production routers; financial authority tests use the production router directly.

## Business ownership without ledger migration (#593)

Migration 0072 adds one deployment Business and maps every existing organization to a CustomerProfile keyed by the original organization ID. The profile holds business/external identity and lifecycle fields; membership, API keys and tenant pointers retain their domain roles. The fresh Cala generation uses new account/evidence rows and origins. An organization insert trigger assigns the same business in the creating transaction, covering signup, invitations, teams and seed without changing those identity paths. No customer creates a ledger schema.

Channels and subscription plans acquire the business foreign key, with aliases/credentials/price history inheriting channel ownership and subscription periods inheriting plan ownership. Existing collection history stays with its customer. Environment-based merchant configuration remains the default-business bootstrap until T14. Singleton business storage refuses unsupported second-business creation.

An immutable business_migrations receipt captures counts at migration time. `ownership-preview` reads counts before migration without opening ledgers. Business staff is a separate, initially empty table: migration never promotes customer owners. Setup and staff capabilities are T03; configuration operations remain under deployment authority until that surface integrates.

## Initial owner transaction (#629)

`business_setup.rs` serializes setup on the singleton business row. Setup-token hashes live in `business_setup_tokens` with intended email, expiry, mint idempotency and acceptance. Existing-owner consent locks the live session/user/membership rows; fresh-owner registration uses `users::insert_registration` in the same transaction as staff assignment, profile initialization, token consumption and audit. No ledger is opened. The setup audit is immutable; customer identity mappings and old proofs are unchanged. Business session authorization and saved registration policy are enforced by `business_staff.rs`.

### Business authority and personal sessions (#630)

`business_staff.rs` resolves the live session secret and current staff role under the singleton business lock. Mutating business services must use `require_capability` in their own transaction before applying resource writes; the public read-only `business_capability` probe is not a reusable mutation grant. Staff changes, ownership transfer, account deletion and password reset share business-first locking. This prevents a transfer/delete race from appointing a tombstoned user or removing the last owner. Logout locks the session row directly and serializes with the guard's session share lock. Password verification runs before taking the lock; the password hash is rechecked under it before creating a session or TOTP challenge. TOTP challenge/code consumption and session creation commit in one transaction. Reset invalidates pending challenges as well as live sessions.

Migration 0074 adds the session's selected context and immutable `business_mutations` receipts. Customer organization selection is nullable so identity can survive losing its last customer membership. `authenticate_session` remains the customer resolver, joining current membership and requiring customer context; WebSocket and bill export share it. Business resolution never reads a customer role. Personal account handlers resolve identity separately without granting either commercial authority.

Public password and OAuth registration hold a shared business-policy lock through account creation. Owner policy writes take the exclusive business lock. `Db::register` remains a trusted provisioning primitive used by tests/seed; public signup calls `register_customer`. Legacy HTTP tests explicitly provision an open policy in guarded scratch databases, with no production switch or hidden middleware bypass. Production-router authority tests initialize through the real setup flow.


### Customer lifecycle and admission (#633)

`customers.rs` wraps business-scoped profile reads/writes in the current session capability transaction. Mutations reuse immutable security receipts and audit. Lifecycle and manual-suspension writes take the customer admission advisory lock after the business lock; gateway/key admission takes the matching shared lock, so archive either follows an admitted hold or blocks the next one. Trusted service admission retains its existing checked-admission boundary. Settlement/refund/payment paths do not acquire a new customer-status gate.

Migration 0075 retains organization IDs and ledger pointers, protects customer mapping/external IDs against reassignment, and adds archive timestamps. Legacy `organizations.suspended_at` becomes the manual reason; rows with the old `dunning_suspended_at` marker clear only the duplicated combined timestamp. Dunning marks and clears its own column, rechecking eligibility after the admission lock. Effective admission and compatibility reads combine manual, dunning and archive state. No second balance store, wallet or customer migration is introduced.

The pre-ownership historical fixture temporarily exposes an empty profile view while the current wallet code constructs old ledger evidence, then drops it before snapshot/preview/migration. The tested migration source has the genuine pre-0072 tables and no profile table/view/ownership rows. A separate pre-0075 upgrade fixture checks exact manual/dunning provenance and stable customer/key mapping.

### Invitation consent transactions (#634)

Migration 0076 extends the existing invitation table with business scope, intended email, revocation, creation receipt and a reserved customer identity. Team links reference an existing organization; customer links reserve a UUID/external ID without creating an ownerless organization. The existing organization-insert trigger reads the matching customer invitation to insert the profile with its final immutable external ID. All other signup/team paths retain UUID external IDs. No ledger table changes.

Creation, revocation and acceptance acquire the business lock first. Team management then locks the organization and re-reads the current owner/admin role; personal session state is read in the same transaction. Member removal/role changes also re-read the manager under the organization lock. Acceptance serializes the invitation, inserts membership (and a new customer if offered), records consumption and appends immutable audit/receipt atomically. Registration adds user/key in that same transaction. Existing-user acceptance leaves keys and selected context unchanged. Original invitation records and their token hashes survive upgrade. Secrets never enter audit or receipts.


## Customer capability and evidence boundary (#637)

`customer_authority.rs` defines customer capabilities separately from business roles. `require_principal` resolves explicit machine headers before cookies and checks an exact method/MatchedPath matrix; unknown routes/methods fail closed. Consumption principals use `KeyScope::Key`, never the trusted maintenance `Organization` scope. Key/constraint/revoke/mandate mutations require a personal session and recheck live session/TOTP/context and current membership inside their transaction. They take the business lock before session/organization locks, matching account deletion and invitation authority.

`CustomerRecordScope` is shared by raw proof/entry, transaction, settlement, request-log and usage reads, exports and billing sockets. Ledger scans apply immutable provenance before page selection; SQL request logs constrain key IDs before limit/cursor. Restricted readers cannot access document-bearing account-wide markers through generic evidence routes. Revoked and expired keys retain creator attribution for historical reads. Socket events carry an internal, nonserialized key ID; the consumer reauthenticates before delivery and every 30 seconds when idle.

Task reads constrain both organization and key in SQL. Replay fingerprints bind the key and surface/path/body; the semantic-cache key is a versioned HMAC of the complete request and admitted context under the deployment sealing key (migration 0080 discards pre-v2 rows). Legacy replay fingerprints conflict and legacy cache digests miss. These changes alter authorization without mutating historical ledger bytes or proof formats.


Business provider configuration (`business_providers.rs`, #641) reuses channel prices, aliases and credential pools under the same business identity. New writes hold a configuration advisory lock shared by deployment recovery, then business/session and channel locks, and commit the config, HMAC-bound mutation receipt, stable result and audit together. That lock is independent of Business table migrations for historical upgrade compatibility. Provider reads filter by business before page selection; original Serving objects retain their connection/key/price snapshots through rotation. New direct/alias resolutions read endpoint, price and pool from one short read-only repeatable-read snapshot so rotation cannot mix their versions. No provider network request runs inside a configuration transaction. The shared destination transport below enforces T06.b policy.


Channel network policy lives in core as `ProviderDestinationPolicy`; `integrations::provider_http` resolves once, validates every address and constructs a client pinned to that host/address set with a fallback resolver that always refuses. A bounded 128-client cache retains pooling across requests to identical validated destinations; every request rechecks DNS before reuse. TLS keeps the configured hostname. Proxies, redirects and Referer are disabled; protocol/query/path components are constructed separately. Gateway, task submit/poll/cancel, price sync and OpenAI/Anthropic bill clients all use this transport. Authentication, payments, customer webhooks and deployment moderation callouts remain separate integration contexts.

Connection checks commit current owner authority, immutable audit intent and pending result before network I/O. Only the call which created intent receives private connection coordinates; exact replay returns the pending/terminal result without repeating a request. The terminal status update is first-writer-only. No database transaction spans the HTTP call. Task endpoint snapshots carry the selected sealed credential and are immutable after insertion; routing changes cannot retarget old job IDs.

`ServingAccess` (#644) reads business ownership, customer tier, exact live key and group channels in one repeatable-read snapshot. Customer catalog, estimate/checkpoint reads and inference/task admission reuse it. Core route resolution filters excluded channels before opening sealed keys; alias resolution and connection snapshots remain coherent. Model grants intersect across every public/resolved name in a route; experiment evidence preserves the original caller name. This admission snapshot is distinct from later operation recovery, which must retain original identity and never reassign historical work on a policy edit.


## Versioned customer sale terms (#599)

`core::sale_books` owns the business-scoped model maps, strict preview input and resolution. Migration 0081 creates immutable `sale_books`, append-only `sale_drafts`, `sale_versions` pointing to exact draft revisions, immutable `sale_schedules` and append-only `sale_schedule_ends`. Composite foreign keys bind publications and assignments to the business and customer. A publication preserves its source map without copying/reinterpreting supplier `channel_prices`. The explicit legacy preview adapter reads one exact legacy identity and strips costs from its base/rules without changing stored history.

All sale reads/mutations hold the singleton business lock for a coherent, short database transaction. Mutations re-resolve current personal session/TOTP/context and capability, compare immutable replay terms, perform optimistic draft-save or window-overlap checks, then commit changes, immutable mutation result and audit together. Schedule writes serialize on that lock, including cancellation and replacement, so two overlapping assignments cannot both pass. Effective ends are separate facts; no update to a published version or historical schedule is allowed. Snapshot resolution uses override → assigned book → default book for the requested model; corrupted duplicate active scopes fail closed.

`SalePrice` validates the existing `Price` but disallows supplier costs, and `SalePriceSnapshot::preview` reuses its pure rule selection, itemized lines and integer discount/rounding. Checked accumulator/discount arithmetic and widened subset sums reject extreme inputs without panic or wrap. The preview's typed usage refuses unknown dimensions and provider blobs. Self-contained snapshots retain customer/business/model, source/version/schedule, effective interval and complete selected terms. This interface is ready for later admission to pin; T09–T13 own signed sale evidence and durable serving integration. Current channel billing and old proof formats are preserved.

### Merchant identity and immutable credentials (#648)

Migration 0085 adds `merchant_accounts`, `merchant_versions` and immutable `merchant_mutation_results`. Account identity includes business, rail, mode and provider account ID; test/live namespaces remain distinct. The current-version foreign key is constrained to that account, and database triggers prohibit history or identity rewrites. Version rows store one AES-GCM envelope for API key, webhook secret and optional client ID, separate from explicitly public SDK coordinates. Business mutation receipts retain a keyed fingerprint and reason, never credential material.

`merchants.rs` checks the live business session and owner capability in the same transaction as configuration, receipt and audit. Read queries constrain business ownership before pagination. `merchant_signing_context` requires explicit merchant/version coordinates and opens historical versions only for trusted server operations; it has no serialization or debug implementation. Startup checks every historical secret so lost keys fail before accepting traffic. This establishes T14.a; T14.b supplies durable verified event intake and bootstrap, and T15/T16 consume pinned versions for purpose-specific orders and checkout.


Migration 0087 adds the scoped intake (issue #649): `merchant_payment_bindings` pins the expected payment — local payment UUID, business, customer, merchant/version, exact amount and currency, and an `order`/`legacyDeposit` purpose — committed *before* any provider call so an early signed callback and the later synchronous response resolve the same expectation, and `merchant_payment_refs` gives each provider payment id a single local owner (`UNIQUE (merchant_id, provider_payment_id)`). `merchant_event_inbox` is the durable record: scoped by `(merchant_id, event_id)` across every retained version, holding the raw SHA-256 payload digest plus the normalized coordinates, walking `pending → accepted → applied` (or `rejected`/`ignored`), guarded by a trigger that forbids identity rewrites and terminal-state regressions. `merchant_environment_bootstrap` maps each deployment rail to its one explicit merchant so environment credentials never select a payload's account and later drift never swaps identity.

`merchant_events.rs` classifies: signature verification under the path-selected `MerchantSigningContext` precedes normalization, and a recognized event must match the pinned binding on merchant, version, customer, provider account, mode, amount and currency before `accepted` — mismatches reject, unknown local payments stay `pending` for recovery, refund/dispute kinds are authenticated and retained without establishing a reference or crediting. `receive_merchant_event` dedupes on `(merchant_id, event_id)` under an advisory lock — a replay returns the stored receipt, a reused id with different bytes conflicts. The legacy adapter applies only an `accepted` `legacyDeposit` success: it confirms the deposit and credits under a merchant-scoped ledger key (`<rail>:merchant:<merchant_id>:payment:<provider_id>`), so a verified event idempotently lands once; expiry and dispute kinds drive `expire`/`record_dispute`; Hyperswitch refunds require an exact durable `deposit_refunds` match before changing its external outcome. `merchant_checkout.rs` commits binding and provider reference around the checkout create, and `reconcile`'s job pass retries `pending`/`accepted` work in bounded pages. T15 reuses the local binding UUID as the order UUID and owns paid/fulfilled/outbox; T14.b does not grant entitlement itself.

Migration 0088 adds the payment orders (issue #606): `payment_orders` pins immutable terms before any provider call — the ledger `amount_minor`/`currency`, the quoted `display_amount_minor`/`display_currency`, the server-rated `rate_mantissa`/`rate_scale` conversion, the one `purpose` arm (`wallet_topup`/`bundle`/`plan_period`/`invoice_repayment`) and its `purpose_ref` — reusing the `order`-purpose `merchant_payment_bindings` row under the order's own UUID so T14.b's intake and provider-idempotency dedup apply unchanged, and a `protect_payment_order` trigger freezes the terms and the terminal/`needs_attention` states. `payment_fulfillments` records exactly one grant per order — the `purpose_payload` audit of what was granted — beside its `payment_outbox` dispatch row, written in the same transaction so the grant and the dispatch commit or roll back together.

`payment_orders.rs` separates paid from fulfilled by construction. `create_payment_order` rates `amount_minor` from `display_amount_minor` through the Business's authoritative collection terms (`Display::to_credit_minor`, checked integer conversion); customer display preferences are not a pricing input — `amountMinor`/`rate` are never request fields — and `(organization, idempotency_key)` anchors the replay. `apply_order_event` marks `paid` only from a signed `accepted` event — the return page can never mark paid — and parks an amount/currency re-check mismatch in `needs_attention`, never auto-crediting. `fulfill_payment_order` serializes on the order's advisory lock and dispatches the purpose exhaustively through `grant_order`: `wallet_topup` books wallet cash, `bundle` books purchased credit plus a separate promo lot (`source='bundle_promo'`, anchored on the fulfillment id) under one fulfillment, `plan_period` activates quota through `activate_plan_period` never wallet cash (T19: `purpose_ref` names the `customer_plans` row the order funds), and `invoice_repayment` repays the drawn receivable through `Wallet::repay_credit` (`debit Cash / credit CreditLine`) — no purpose both grants quota and wallet cash. Every grant is idempotent under `payment-order:{order_id}`, so the recovery sweep's `unfulfilled_payment_orders` scan (`kinds::RECONCILE` → `merchant_payments::recover` → `recover_orders`) re-runs a crash-interrupted fulfillment as a single credit.

Migration 0090 adds the sold-plan layer (issue #610, D06): `sold_plans` is the versioned catalogue — one immutable row per `(plan_id, version)` carrying `price_minor`, per-period `quota_minor`, `period_kind` (`calendar_month`/`anniversary`) and the opt-in `overage_enabled`, trigger-immutable once published so a correction mints a new version instead of rewriting a sold form. `customer_plans` is one live binding per organization (partial unique index over the live states) running `pending_payment → active → renewal_pending/past_due → active|expired|cancelled`, with `cancel_at_period_end` and `scheduled_change` as explicit columns. `plan_periods` is the authorization ledger: a period exists only because its authorization does — `(customer_plan_id, period_index)` and `(authorization_kind, authorization_ref)` both unique — `payment_order` naming the fulfilling order for a paid period, `complimentary` naming the grant for a free plan. A timer alone writes no row.

`plans.rs` binds the layer onto the quota engine rather than forking it: `open_subscription_in` mirrors each sold version into a `subscription_plans` row (`reset_period = 'never'`, so the free-rolling cadence cannot also fire) and opens the `org_subscriptions` row under `source = 'plan'`, leaving `admit_subscription_draw`, `settle_subscription_draw_in` and the `subscription_periods` audit unchanged. The seam is `plan_bound_subscription`/`plan_rollover_in`: both the lazy rollover inside `admit_subscription_draw` and the hourly `subscription-rollovers` job delegate when the subscription is plan-bound — either an authorized next `plan_periods` row already stands (a fulfilled renewal order's `activate_plan_period` wrote it, chaining `period_start` off the previous end), or the plan slips `past_due`/`renewal_pending`/`cancelled` while the subscription holds its ended window, the remainder still drawing per the past-due rule. `period_end_for` computes boundaries: `calendar_month` reproduces the legacy first-of-next-UTC-month close, `anniversary` rolls on the activation day-of-month clamped into short months (Jan 31 → Feb 28 → Mar 31 — the anchor stuck, never drifted). Staff catalogue CRUD runs under `personal_token` + `catalogWrite`, customer binds under `customersWrite`; the customer's own reads are `Personal` capability and the catalogue `ScopedRead`.

Migration 0093 adds corrections, refunds and disputes (issue #608). `oxsum.refunds` is the durable record — `requested → declined | provider_pending → succeeded | failed | released`, a `provider_pending` row the reservation an approval commits before any provider call — keyed `(organization_id, request_key)` for the replay and carrying `provider_refund_id`/`provider_payment_id` (the refund's own UUID doubles as the provider's idempotency key) plus the bounded `retry_count`/`next_retry_at` the `refund-retries` sweep drains. The `oxsum.credit_notes` correction is widened to order-linked refunds: `entry_id` goes nullable and `order_id`/`refund_id`/`state` (`issued → applied | reversed`)/`issued_by`/`audit_ref` are added — the `applied` note names the take-back entry the signed `refund_succeeded` booked, a `reversed` one the reservation a released refund freed. `oxsum.disputes` is the contested-charge record — `opened → evidence_due → won | lost | closed`, unique `(merchant_id, provider_dispute_id)`, `recharge_entry_id` the entry a `lost` resolution posted. `oxsum.finance_audit` is the immutable resolution record — `refund.approve`/`refund.decline`/`refund.release`/`dispute.resolve` naming the actor, the reason and the customer-visible note, keyed `(business_id, action, idempotency_key)` — and `credit_notes`/`refunds`/`disputes` carry `audit_ref` back to it so the correction↔refund↔provider-event chain reads end to end. A `protect_*` trigger on each table makes terminal states immutable.

`refunds.rs` separates the review from the outcome by construction. `request_order_refund` records `requested` bounded by the order's funded `amount_minor` minus live refunds — the promo leg never counting — under an order-keyed advisory lock; the customer asks, never grants. `resolve_order_refund` (`RefundsWrite`) either declines or approves — approve re-checks the bound in the locked transaction, then commits the `provider_pending` reservation plus an `issued` credit note in one transaction, *before* `issue_provider_refund` runs the PSP call. `merchant_checkout::create_refund` issues the rail's refund with its durable request identity and `note_refund_provider` records the provider's refund id; `claim_refund_attempt` atomically leases one of five attempts before I/O (1m/2m/5m/15m delays). Hyperswitch retrieves its durable body ID before create; a known historical handle is retrieval-only and an unknown historical operation is fenced. A proven first-attempt pre-creation refusal releases; unknown outcomes stop retrying at the cap but keep their reservation and note. The 60-second first lease exceeds the three bounded ten-second HTTP operations plus DNS lookups. `apply_refund_event` (`merchant_payments::apply_order_event` routes `refund_*`/`dispute_*` kinds here after resolving the order's wallet) is the terminal truth: `refund_succeeded` retains complete Cash under `order-refund/{refund_id}` through the plan or non-plan source policy, applying an issued note atomically. Non-plan source takes only retained original purchased Wallet funding; the remainder is Adjustments suspense. Immutable cash effects remain visible beside old terminal approval/note states and fence another payout. `refund_failed`/`dispute` release or open their records. `resolve_order_dispute` (`RefundsWrite`) now owns one transaction: business/session authority → immutable scoped coordinates → subscription/plan (for plan orders) → dispute → journal → ledger → statement → terminal state/audit. The payment order is not locked after its owner. Non-plan fulfillment holds the `oxsum.nonplan-return:<order>` advisory lock across its independent grant and final immutable fulfillment record. Resolution uses business/session → source → dispute → ledger append → promo row → state/audit. A shared `Db` semaphore admits non-plan fulfillment before holding a pool connection, reserving a three-connection budget per admitted grant. Source locks use try-locks, so contending finance/inbox attempts roll back with `PoolBusy`; fulfillment waits off-pool. The source inspector proves the exact fulfilled `payment-order:<order>` entry/hash, settled USD Cash/Wallet/CreditLine legs and lack of reversal. A complete Cash credit is split between provably retained original Wallet and `Equity:Adjustments` suspense; all later settled Wallet debits and current pending Wallet reservations reduce the original source, while later credits cannot replenish it. Prior actual complete case cash caps source reuse, even when terminal state was interrupted; incompatible old effects and unproven refund history forbid Wallet take-back. Verified prior refund effects count actual Cash once. Under the shared source lock, both refund and chargeback inspection may skip a v1 atomic-writer refund that has not succeeded and has no verified Cash entry; an old v0 row, succeeded row without an effect, orphan entry or corrupt effect remains uncertain. Concurrent confirmed refunds therefore consume only the retained source that remains when they commit. New refund request/approval takes the source lock and refuses a lost source. Bundle promotion cancellation shares the loss transaction. Audit source metadata records the rule and uncertainty. Historical wrong-direction chargebacks use the exact preview/revision/apply correction below (#842); non-plan refund recovery uses its separate source-bound workflow (#841). Retained sequenced entries are checked against the dispute pointer and immutable resolution audit before replay; a historical middle-phase effect without a matching terminal outcome is an explicit source-review conflict. A request key binds actor, target, resolution and trimmed reason; an unchanged key cannot apply another effect. Customer surfaces are `Personal` capability (`POST /orders/{id}/refund-request`, `GET /orders/{id}/refunds`); the finance surface is `personal_token` + `ReportsRead`/`RefundsWrite`. T18's promo-lot cancellation is the seam for refunding promotional grants (`promo_minor` already bounds out); T20 reuses `finance_audit` for plan-fee resolution, T21 the `dispute-recharge` receivable-restore for statement chargebacks.

`journal_closing_period_in` bills only the period fee and its explicit credits. It never aggregates `usage_records.charged_minor` into a new receivable: wallet/credit settlement has already accounted for that usage. The historical `usage_overage` enum and lines remain readable; source-linked historical compensation is a separate explicit repair (#809). This once-only invariant applies to every fee-recognition policy.

Migration 0095 adds the customer-credit layer over T20's journals (issue #612). `oxsum.plan_statements` is the customer-visible document — `open → issued → paid | past_due | void`, with `past_due → issued` the only backward step (a staff extend-grace), and a partial unique over `(customer_plan_id, period_index)` `WHERE state <> 'void'` making the close's issue idempotent. `oxsum.plan_statement_lines` restates the journal's figures in customer vocabulary — `plan_fee`/`usage`/`discount`/`refund_credit` plus the payment-cycle `payment_applied`/`dispute_chargeback` — and `protect_plan_statement*` triggers freeze a `paid`/`void` row the way the journal guards do. The name is `plan_statements` rather than `statements` because that table already names the monthly usage-billing document (issue #205); the wire keeps T20's camelCase vocabulary (`pastDue` parses to `past_due`). `customer_plans` gains `net_terms_days` (14), `grace_days` (7), `credit_limit_minor` (NULL = uncapped) and `dunning_suspended_at` — a timestamp, not a new plan state, so the D06 machine is not forked: the plan row still reads `past_due` while the flag marks the suspension the dunning sweep placed.

`plan_statements.rs` wires the document through T20's seams rather than forking the journal layer. `issue_statement_for_journal_in` runs inside `journal_closing_period_in`'s transaction — the bill and the customer-visible statement are one commit — walking `open → issued` with `due_at = issued_at + net_terms_days`, idempotent on the period's unique slot. `reconcile_statement_for_journal_in` records the closing period's partial or full prepayment as an order-linked `paymentApplied` allocation. Full coverage walks `issued|past_due → paid`; dunning restoration checks all remaining debt past effective grace. Renewal fees never pay older journals; explicit repayment belongs to #777. `chargeback_statement_in` runs inside `recharge_journal_dispute_in`: the restored receivable surfaces as a `disputeChargeback` line on the earliest open statement, or on a fresh `open → issued` statement keyed `journal_id` with `period_index` NULL — the period's slot stays taken by the settled statement the dispute reopened. The `statement-past-due` job (leader-required, one-minute cadence) scans due candidates in keyset pages without row locks, then locks each customer plan followed by its statement with `FOR UPDATE SKIP LOCKED` in one transaction. It rechecks unpaid state, remaining amount, due date, plan state and grace under those locks, flips `issued → past_due` once, and stamps `dunning_suspended_at` only on a new grace-lapse suspension — the flag `hold_inner`/`hold_for_key` read under the org-admission lock (a `to_regclass` existence probe first, so a ledger-only database without `customer_plans` admits as before). Credit-limit enforcement sits in `admit_subscription_draw`: an overage-enabled plan's wallet overflow refuses `InsufficientFunds` when `outstanding + overage > credit_limit_minor` — `outstanding` summing the shared `plan_debt` projection plus `open_holds` — so a plan past its facility cannot keep billing overflow, while subscription-drawn quota is never refused. Staff review runs `POST /api/v1/business/statements/{id}/release-review` under `FundsWrite` + `finance_audit` (`statement.release`): `extendGrace` extends the selected statement, then recomputes aggregate dunning; `void` uses the shared transaction-level financial journal reversal after validating exact ownership, original period, line sources and payments. It reverses journal/ledger/statement/audit together and retains Cash; collected funds become refund payable. Unsupported mixed chargeback/reissued/inconsistent shapes refuse before effects. Customer surfaces are `Personal` reads (`GET /api/v1/org/statements{,/{id}}`, the plan view's `credit` block); staff list/detail is `ReportsRead` (`GET /api/v1/business/statements{,/{id}}`, `state=pastDue` the dunning work list).

Statement lifecycle writers that touch a plan acquire `customer_plans` before `plan_statements` (#811). Staff review reads the immutable, business-scoped owner coordinates first, locks that plan, then re-reads the statement under its lock. Close, refund and chargeback paths already acquire subscription/plan locks before journal, ledger and statement; repayment/reconciliation callers must preserve that order. Journal void also locks the owning plan before journal, ledger and statement because its debt-restoration update touches that plan. The overdue pass commits only current eligibility; a skipped plan or statement is retried by a later pass without retaining another row lock. Keyset pagination passes locked oldest rows so they cannot occupy a fixed candidate prefix forever, and the pass limit bounds changed statements. Already-suspended and still-inside-grace rows do not consume that work bound. The #820 financial review uses this same ordering. `plan_debt` unifies customer credit, credit-limit admission and debt restoration: live issued/past-due documents contribute their remainder, and posted journals without a non-void statement contribute their exact unsettled remainder. The latest retained void's due date takes precedence; a missing document falls back to journal posting time plus the original binding's current configured net terms. Wallet admission tests every current and fallback debt past grace as well as the stored flag, so both ordinary due documents and old document-only voids block spending before a later sweep. A new explicit void may financially reconcile that exact journal without rewriting the retained document. All historical reversal lines must exactly negate one original source each. Replays validate target/action/reason, and audit stores the actual reversal entry ID or null.

Verified payment callbacks durably mark orders paid. The leader-protected
`payment-fulfillment` job runs at startup and every five seconds (plus the
worker poll interval), recovering accepted events and draining up to 100 paid
orders through the existing idempotent fulfillment writer. Customer credit
therefore becomes available promptly without waiting for daily reconciliation.
An interrupted pass retries from durable state; the order-derived ledger key
prevents duplicate credit. Daily reconciliation remains an additional fallback.

Refund recovery retains unresolved authenticated events. The bounded inbox scan
orders by least-recent attempt (`updated_at`, then receipt UUID); reclassification
advances that timestamp without rewriting the immutable event. A refund conflict
is logged by receipt ID and does not abort other customers' recovery. Compatibility
failure reports retain reservations as well: an error string or an exhausted
budget never establishes that a provider did not create a refund (#760).
### Business public identity

`business_profile` owns the seller profile and revision alongside the singleton
business row. It uses the existing business lock, current capability check,
mutation idempotency and immutable audit transaction. The profile revision
receipt is immutable so a lost-response replay can return the exact old result
without overwriting subsequent edits. HTTP public branding resolves the same
profile as the staff read and applies deployment defaults only before a save.
The UI uses generated contract types, re-reads current state after writes and
renders one contact/help component on authentication and both portal shells.
No ledger, invoice snapshot or customer currency is a profile dependency.

### Metadata-poor merchant callbacks (#759)

The authenticated inbox stores the received normalization and payload digest
unchanged. When a provider refund does not copy payment metadata, classification
derives missing payment/customer coordinates from the immutable provider
reference joined to a payment binding under the inbox's merchant and version.
The same join supplies receipt reads and recovery. Supplied contradictions
are rejected; unknown references remain pending until the binding is recorded.
No trigger is relaxed, historical event rewritten, or payload-selected key
trusted. New refund requests obtain metadata directly from the committed
refund reservation's order/customer identity.


Migration 0101 isolates collection authority in `collection_terms` and append-only
`collection_term_revisions`. The Business row lock serializes configuration,
provider/manual order creation and generic/legacy payment binding insertion.
`collection_terms.rs` resolves current policy and retained currency history
inside the order transaction; conversion cannot read a customer display override
or race a revision. The existing immutable order columns keep each exact
mantissa/scale and quote. No old financial data is rewritten. Environment
bootstrap is insert-only, owner mutations require current authority plus audit
and expected revision, and browser quote preconditions protect new intent.
### Legacy deposit refund recovery (#763)

Migration 0100 adds `oxsum.deposit_refunds`; 0098 and 0099 are reserved by the
independent profile and order-recovery changes. A reversal queues one operation
inside the ledger transaction, with immutable original merchant/version,
provider payment, customer, provider amount/currency, request UUID and reason.
The historical import leaves deposit JSON/entry references unchanged and fences
all create operations. A known historical handle is eligible for retrieval only
when its original payment binding matches; an unbound row remains unknown.

`deposit_refunds.rs` in core owns claims and exact authenticated event matching;
the integration module uses `ProviderHttp` destination policy and ten-second
HTTP limits; the server bridge runs after reversal and from `refund-retries`.
At most five attempts are durably claimed before I/O, with 60/120/300/900-second
retry delays. A callback may win the HTTP race; observing a handle cannot
replace a terminal state. A late success may supersede an earlier failed event,
but success cannot be downgraded. Neither outcome posts another ledger reversal.
Unknown/pending operations stop being due at exhaustion and retain their
identity for a late authenticated outcome. No historical refund is reissued
with current environment credentials.
## Published bundle authority (#774)

`bundles.rs` owns immutable business offer versions and reasoned mutation receipts.
Migration 0102 adds `bundle_offers`, `bundle_offer_mutations` and the immutable
`payment_orders.bundle_offer` snapshot. Publication, retirement and new order
selection serialize on the business row before the order lock. The insert trigger
also refuses old application writers that omit or alter a new bundle snapshot.
No legacy order is assigned invented commercial authority during migration.
Legacy pending bundles remain visible in history/reconciliation, but the automatic
fulfillment queue excludes them so they cannot block unrelated valid payments.

The bundle arm derives purchased/promo amounts and the exact conversion from its
selected offer. Its purchased ledger entry and promotional lot have separate,
deterministic identities; the fulfillment and outbox commit only after both
legs finish. A crash between effects replays existing effects. A delayed promo
is granted and, when already due by the database clock, expired in one transaction
under the append lock so no admission can spend it between those steps. Its expiry
is always the immutable paid instant plus the sold lifetime.

Bundle refund review waits for completed fulfillment, preventing a later grant
from recreating refunded promotion. A trusted refund success cancels the lot
before the refund terminal mark; retrying the cancellation is idempotent. Open
hold draws retain their existing reservation and their unused release burns into
the closed lot. Promotion never contributes to the refundable purchased amount.
The existing refund correlation/recovery fixes have their own PRs and must be
integrated and revalidated together before candidate acceptance.

### Plan payment authority (#776)

`plan_payments.rs` computes a personal customer's sold-period quote under the
Business/assignment locks. Migration 0103 pins its snapshot on `payment_orders`,
adds one live order per assignment/index, and rejects new legacy/forged writes.
The snapshot stores customer plan, sold version, period index and renewal
bounds, exact sold fee, collection revision/currency and fiat ceiling. Initial
bounds are null; the first paid activation starts the service clock. A renewal
can be bought only once its preceding UTC boundary is due.

Activation locks the real paid order, the organization's subscription advisory
lock, subscription row, then assignment row. This matches admission and
rollover order. Historical authorization replay first verifies the same owning
customer/assignment; new effects require complete matching terms. An outstanding
refund reservation prevents a fresh grant. The wallet opens once before ledger
writes; reopening it after a close has appended can wait on the same transaction's
uncommitted ledger locks through a second pooled connection.

Every period fee prepays its own period in full. The removed arrears-first path
could divert a renewal into older debt and leave its new entitlement underfunded.
Explicit debt allocation is a separate #777 workflow. Period close propagates
partial as well as full prepayment to the customer statement, with an order-linked
allocation line. New sold-version renewal updates the quota engine's mirror,
quota and overage policy together. Historical ledger entries and completed
periods are not rewritten; daily versioned recognition remains N11/#737.

### Plan refund cash allocations (#802)

`plan_refunds.rs` owns the refund source and migration 0110's immutable
`plan_refund_effects`. The verified event path in `refunds.rs` holds the refund
lock, then follows activation's subscription advisory/row and plan-row order.
It locks the original journal before ledger/document writes. The ledger entry,
note application, bill/payment adjustments and allocation commit together.
An interrupted callback repeats the same refund identity. No original cash
allocation is selected from a different order or from the tenant's aggregate
unearned balance.

The allocation records full returned cash split between deferred prepayment,
earned-fee contra, refund payable, and explicit unallocated review suspense.
Closing a V1 period reads pre-close deferred allocations as source-linked
credits and applies only its original payment less returned cash. Statements
append a `refundCredit` and an opposing `paymentApplied` reversal after close:
charge total and applied payment fall together, preserving outstanding debt.
Zero-total refunded periods close paid. Voided journals retain their documents;
subsequent refunds draw their original refund payable.

Historical recovery reads the retained note's actual ledger postings, then
appends only the difference from the required allocation. Both old and new
entry identities stay in the effect. A correct historical cash entry requires
only the missing document/effect projection. A succeeded refund with an issued
note is recoverable before close; close refuses unresolved legacy sources.
Multiple ambiguous legacy allocations or combined legacy-refund/void histories
require explicit finance review. No migration rewrites ledger entries or
customer documents. See [the recovery runbook](plan-refund-recovery.md).

Refund and lost-dispute writers share the subscription/plan lock and preserve
both external cash facts in either order. Chargebacks read their original entry
on replay even after the journal becomes posted. Debt restoration is bounded by
the remaining applied payment; voided bills draw their source refund payable.
Any excess has an explicit suspense debit and review amount in the dispute
resolution audit. No cash result is clipped to a journal's remaining payment.

### Historical duplicate usage corrections (#809)

`plan_usage_corrections` inspects one exact old journal under business,
subscription, plan, journal, ledger-append and original-statement locks. It
verifies the original accrual, period's actual `Income:Usage` settlements,
source-specific prepayment and old Cash/Receivables payment entries, and the
matching statement. A typed report preserves source identities, content hashes
and allocation. Missing or combined correction history returns an explicit
refusal; apply audits that refusal without posting money.

Migration 0111 stores one immutable correction per journal. Successful apply
appends Dr PlanFees / Cr original open Receivables and/or RefundPayable, then
negative usage lines and any payment-to-payable reversal on the original
documents. Cash never moves. The effect, entries, counters and audit commit
atomically; all original entries and writer guards remain. Cleared debt may
lift only the already-locked plan's dunning flag. The local command defaults to
dry-run and uses `Wallet::open_existing`; it does not bootstrap a ledger or call
a PSP. See [the runbook](plan-usage-correction.md).

The correction's immutable funding map includes the authorizing order and every
allocated historical cash order. Refund requests and approvals serialize with
correction on the business row and refuse these sources before provider I/O.
Later confirmed cash outcomes use the source map before ordinary period
allocation: the full cash outflow is retained as review suspense, naming the
corrected journals, without consuming another period's deferred balance or
automatically clearing the correction payable. The standing cash entry provides
chargeback replay; refund effects retain their own idempotent allocation.

### Explicit checkout routing (#835)

`merchant_checkout_routes` stores the business/rail selection separately from
merchant identity and legacy callback bootstrap. Owner selection, rotation,
enablement and order pinning serialize on the business lock. New order creation
rechecks the chosen route/version before inserting expected-payment terms.
Existing-key recovery precedes new-route admission, and the winning order's
immutable version provides the SDK/signing context. Immutable route mutation
results preserve original replay receipts. Customer option reads expose no
provider endpoints or credentials.


### Daily recognition sources (#838)

`plan_accounting_periods` freezes each v2 authorization, version, fee and exact service bounds beside its activation invoice. `plan_accounting_effects` records activation, one effect per completed UTC date, refunds, disputes and voids with exact ledger entry IDs. Every effect conserves `billed = earned + deferred` and `receivable = billed - collected`. Inputs/effects are append-only; current net values are sums. The durable `plan-recognition` worker advances through eligible periods, owns the plan row, locks the journal and then ledger append, and commits the daily row beside the official entry. Refund/void use the same catch-up and lock order. Old service dates are metadata; late work posts to today's open ledger date.

V2 invoices issue before earning: prepaid activation creates a paid journal/statement without Receivables/PlanFees accrual. The period close finds the immutable accounting row even if its invoice is void and cannot reissue. A refund first catches up completed days, recomputes net earned under reduced consideration and debits earned contra plus remaining original deferred. A dispute changes collection/receivable (or payable after void), never the service interval or earned amount. The same source-linked effect records feed reports and exported evidence.


Evidence minting freezes exact artifact inputs durably in `evidence_mint_inputs`
before appending its deterministic scope marker. An atomic unique scope insert selects
the winning snapshot; concurrent mints reload it and return the persisted descriptor.
No database connection is retained across nested ledger calls.
If a process fails after marker append but before exported bytes persist, retry
uses those frozen inputs even when later refunds or daily recognition have landed.
An older orphan marker with no matching captured inputs explicitly refuses
publication rather than serving an export bound to a different digest. Existing
stored bundles remain unchanged; independent ledger verification still requires
the retained trust inputs and stays within the documented proof scope.


Independent runtime comparison (#848) lives in `financial_reconciliation`.
One repeatable-read transaction captures bounded business source rows and
canonical ledger bytes through `ledger_source`, derives actual amounts solely
from verified settled USD postings, and persists an immutable attempt plus the
run's latest pointer. Raw idempotency keys, derived entry IDs, official sequence
positions and registered account IDs are checked separately from content hashes.
Hash verification alone does not authenticate path labels or business ownership;
those retained source relationships remain part of the comparison's trust scope.

Source comparison covers v1 net journal cohorts, v2 signed accounting effects,
original authorization/fee/service intervals, independently replayed daily
recognition, cash refunds, disputes, voids, usage corrections and customer
statement lines. Nonzero daily movements follow their individual official log
positions. A zero recognition day is placed before the next sequenced service
day or correction whose completed service boundary includes it; transaction-start
timestamps do not establish commit order. If immutable neighboring entries and
retained service boundaries cannot prove a zero day's order relative to a refund
or void, that period's schedule is explicitly excluded and coverage is incomplete.
Booking midnight and transaction start are only lower bounds: a writer may wait
across midnight or the exact partial-day endpoint before sampling its recognition
clock. Source totals and ledger amounts still remain separately visible.
Statement payment lines also match exact order, refund-note and usage-correction
identities and signed allocations; an unchanged total cannot hide a changed
payment source. Historical usage corrections recheck their retained source
digest against the official correction description and each original usage,
accrual and payment entry against complete verified bytes and an earlier official
sequence position. These source checks do not certify usage measurement or
service delivery. All captured entries are verified so changing a selector field
cannot hide corruption. Unclaimed financial entries and missing/unsupported
source links become explicit exceptions, not invented zero-value matches.
The independent v1 receivable cohort follows original journal posting rather
than the financial-facts screen's statement issue filter. Payable/suspense appear
in source evidence, while unchecked categories are absent from actual totals.

Migration 0117 retains legacy projection snapshots with coverage version 0,
immutable `reconciliation_snapshots` and exact manual request receipts. A
nonblocking transaction advisory lock owns each kind/period/clock; one transaction
captures and publishes all evidence. No nested pool checkout or money repair
occurs. Bounds fail the attempt before publishing: at most 1,000 organizations,
10,000 captured source rows, 20,000 entries and 16 MiB retained evidence. Source
and ledger input byte bounds prevent unbounded row materialization. Capture also
fails for an invalid or oversized account registry (20,000 bindings per
customer, included in the input byte bound). Account handles come from the
captured registered chart, not a newly invented fixed path/index ordering. A failure
leaves the previous snapshot intact; operational failure is reported to the
caller/job. Personal `ReportsRead` guards retained attempts and `FundsWrite`
guards manual runs and existing audited exception actions.

### Stable application-owned accounts (#846)

Migration 0114 adds immutable `integration_applications`, `application_customers`
and `integration_customer_operations`. The application-to-customer mapping owns
no money: it names the existing organization and its ledger, retaining the business
profile's independent immutable external ID. An application selects a lifetime
customer bound, and archival never releases capacity or identity for reuse.

An integration credential optionally points to exactly one application. Every
scope check reloads revocation, expiry, scope and namespace before checking the
customer mapping. Explicit legacy grants remain separate. Business mutations take
the business lock before credential and admission locks; provision, mapping,
receipt and service audit commit together. Original request/result snapshots are
immutable and use an application keyspace across credential rotation. Old
provisioning receipts can be adopted only after checking the original service
actor, exact terms and customer identity; ambiguity refuses for source review.

Application metering retains its existing authorization/hold/settlement machinery.
Its stable operation fingerprint uses application plus customer plus request key;
original credential provenance is pinned in admission metadata. Completion checks
that the current credential belongs to the same application and holds the needed
scope. Legacy credentials keep their previous fingerprints and authority.

### Transaction-bound ledger source reads (#856)

`ledger_source` reads an explicit `EvidenceEvent` on the borrowed connection.
It validates canonical bytes, immutable facts, source identity and every actual
Cala entry against the recorded effect. Shared read views expose these entries
for reports; they store no money and never authorize spending. Spending reads
Cala balances with exact integer conversion and source reservation checks.

Wallet transaction paths read their calendar, sealed-day state, source entries,
receipts and outstanding holds on the same connection as their append. Credit
repayment and credit-limit changes keep the append inside the transaction that
holds their credit lock. A transaction sees its own newly appended entry and
cannot starve the pool by checking out a second slot. The caller chooses the
isolation level: independent reconciliation needs a repeatable-read snapshot;
ordinary mutations retain their existing locking and isolation policy. The
helper neither opens a transaction nor changes the caller's isolation level.
These borrowed reads use the current shared layout and versioned accounting-evidence encoding; they introduce no additional monetary projection.

### Non-plan refund cash and historical recovery (#841)

`nonplan_refunds/{evidence,apply,recovery,types}.rs` owns exact receipt/source
verification, transaction-owned Cash and the explicit local recovery boundary.
Migration 0115 keeps immutable effects separate from the original approval/note
state. Business and organization parent key-share locks precede the shared
non-plan order-source, refund and append locks;
actual Cash, source promotion cancellation, note projection, effect and applicable
human finance audit commit together. External unapproved cash uses null-note
source evidence and review suspense, never a fabricated staff actor.

Original funding and intervening activity use the engine's canonical content-hash
verification on the borrowed transaction connection (#856). The bounded source
inspection verifies at most 20,000 sequenced entries; a larger history retains
fresh Cash in review suspense and refuses historical Wallet restitution.
The conservative bound excludes later credits, subtracts settled debits and
outstanding pending reservations, and counts previous actual returns once. New
atomic refund rows can prove no effect; old rows retain an uncertain-source fence.
Historical restitution uses an exclusive original return `log_index`, not today's
Wallet balance. The source revision includes ledger boundary, Wallet activity
hash and prior return identities/hashes. Existing Cash and note pointers remain;
only a missing Cash leg or a proven Wallet restitution is appended.

`cashEffect` is an additive customer/finance projection. Actual late cash counts
against refundable bounds and excludes payout retries even if terminal state
cannot change. An unfulfilled returned purchase stays in reconciliation and
cannot receive a future grant. The recovery CLI uses explicit database/session
inputs without dotenv, migrations, lazy wallet creation or provider I/O.

### Application-owned customer keys

`integration_applications::keys` authorizes an application-only `customerKeysWrite`
grant, reuses the customer consumption-key insert and retains immutable ownership
in `application_customer_keys`. Composite foreign keys bind business/application/
customer, the actual organization/key and original issuing credential. Creation
and revocation use the stable application operation namespace introduced in 0114;
0118 widens its actions to `key.create`/`key.revoke` and its scope check. Exact
receipt replay uses current management authority and returns original metadata.
No stored receipt or audit contains the one-time plaintext.

Mutations take business then credential/customer parent locks before key rows and
audit foreign keys. Lists use current credential authorization and paginate only
the application's bridge rows. No fabricated `Principal` or human actor reaches
the personal key-management entry points. Existing gateway keys keep the usual
consumption enforcement and explicit independent expiry/revocation lifecycle.
Gateway evidence capacity (#875) is checked before execution using the settlement
encoder across resolved routes. Version-15 full reasons are retained in usage
evidence within the settlement transaction; the immutable ledger carries either
the complete bounded reason or its explicit SHA-256/UTF-8-byte-length commitment.
The effective policy union is bounded separately. See
[the exact evidence contract](gateway-evidence-budget.md).

### Exact historical non-plan chargeback compensation (#842)

`nonplan_chargebacks/{evidence,apply,recovery,types}.rs` separates immutable
source validation from the exact preview/apply command. Canonical borrowed
ledger reads verify the original DrCash/CrCreditLine and appended correction.
The original terminal audit proves the old clamped B and loss L independently;
the pinned merchant event and payment binding prove exact case/customer/amount.
Shared non-plan source inspection verifies original fulfillment/funding and all
intervening Wallet use and returns. Unproved history refuses instead of treating
a conservative allocation as permission to debit a customer.

The correction credits Cash B + L, debits at most retained original Wallet for
L, and debits Adjustments for the remainder. The immutable correction records
both components, both entry hashes, source revision and preserved credit benefit.
Prior-source reads count its actual L and retain both old/correction identities.
Business and organization parent locks precede source, dispute and append locks;
only one transaction writes correction/effect/audit. No old state/audit or debt
document changes. `OrderDispute.cashCorrection` exposes the separate compensation
and review status; a corrected terminal `lost` replay cannot append another loss.

Historical bundle promo is retained and explicitly named in review reasons;
the correction does not invoke the forward loss's promo cancellation writer.


### Guardrail refund and request fees (#899)

A whole-response guardrail refusal, including a cache hit, charges zero customer usage and zero fixed request fee and releases the entire wallet reservation and subscription draw. Streamed content already delivered remains billed; a successful zero-token answer still owes its configured request fee. A customer refund does not imply zero provider cost: retained provider usage remains on the actual attempt and prices operator cost; absent provider counts remain untracked. A refused cache hit makes no new provider attempt. Exact request replay retains the same receipt and does not repeat a charge or refund.
## Scoped first-call receipt projection

`customer_readiness` reads the partial indexed successful accounting projection,
then validates each bounded candidate against the existing scoped receipt path
and pure verifier. It checks canonical actor/request identity, recomputed charge
and settled revenue postings for the wallet share after quota allocation before returning a navigation identity. Ledger
opening uses `open_existing`, so a readiness read never bootstraps a ledger or
runs lazy financial migrations. The public verification page only resolves a
private entry after current personal customer authentication and record-scope
filtering; its ordinary pasted-bundle mode remains public.
### Scoped application entitlement projections (#898)

`integration_applications::{reads,read_types}` authorizes an explicit
`entitlementsRead` application/customer grant under the existing credential lock,
then reads one repeatable-read snapshot. `ServingAccess::public_models_in` applies
customer/key/group and alias-target authority before bounded public-name
pagination. The shared `sale_books::read_effective_in` resolver returns the same
published terms as gateway resolution but omits digest publication. Gateway
resolution retains its existing digest write. `plan_debt` supplies the existing
statement/journal debt projection without refreshing dunning. No domain DML,
provider access or financial admission is performed by either reader.
Migration 0120 extends only explicitly selected scope values; old grants remain
unchanged. Customer key lifecycle from 0118 remains available independently.

### Application consent and immutable resolution (#920)

`integration_applications::{links,link_types}` keeps service creation/revocation
separate from personal preview/acceptance. Migration 0123 stores an immutable
application/customer/creator/email/hashed-secret offer and a separate append-only
terminal resolution. Business then live credential and organization locks
serialize creation, rotation/revocation and first ownership against existing
membership writers. Personal identity and current verified email are resolved
inside the transaction; the original creator must still have `customerLinkWrite`.
Membership, terminal consent, business mutation and audit commit atomically.
The application operation namespace pins create/revoke request terms; replay
returns current metadata without plaintext. One live unresolved offer is allowed
per account. The seven-day deadline is rechecked after waiting for membership.
Previously accepted accounts cannot be newly claimed even after member removal.
No wallet is opened and no financial or key writer participates in consent.

### Application frozen evidence reader (#924)

`integration_applications::{evidence,evidence_json}` authorizes `evidenceRead`
within one repeatable-read transaction, retaining the credential's shared lock
through list/download. Scope is the exact immutable application/customer mapping.
One connection performs authorization and reads; no `Wallet::open` or nested pool
checkout occurs. SQL bounds the selected bytea to 16 MiB before transferring it.
A duplicate-key-rejecting JSON decoder checks exact retained descriptor identities,
customer-safe cost scope and no uncommitted artifact additions. The pure verifier
checks manifest/artifact/entry/inclusion/signature consistency before returning
original bytes. The retained signing key is used only for internal consistency;
consumer trust still requires independently held origin/key/digest. No database
or ledger writes occur. Migration 0124 adds only an explicit scope value.
## Statement debt source mapping

Uncorrected historical `usage_overage` journals explicitly require source review:
balanced AR does not authorize collecting a charge that an old binary may have
duplicated from already-settled usage. The source-linked historical correction
must establish the remaining receivable before a later quote can use it.

`financial_reconciliation::debt_sources` (#917) captures one personal customer's
bounded sources and canonical ledger in a read-only repeatable-read snapshot.
It reuses the financial comparator before deriving exact per-journal debt slices
from the selected statement's original charges and chargeback sources. A
chargeback line follows its dispute → original paid order → authorized period →
original journal, including a chargeback-only or mixed-policy document. Its
amount must equal that exact verified entry's receivable debit. The sum displayed
across all active statements must equal every original journal's unpaid amount.

This is a core source proof prerequisite for #777, not a new payment purpose,
quote, reservation or HTTP endpoint. Missing/mismatched/unsupported source
history retains the displayed outstanding amount and returns review-required
without slices. The existing limits apply: 10,000 source rows, 20,000 canonical
entries and 16 MiB combined captured evidence. Exceeding a limit refuses rather
than truncates. The stable revision includes the ordered original sources,
canonical hashes and resulting slices; it excludes the read clock. Subsequent
payment and reversal work must revalidate under its owner locks and handle new
immutable allocation types before any checkout is enabled. No ledger bootstrap,
financial mutation, independent witness claim or provider request occurs here.

## Statement debt intents and original return ownership (#777)

`statement_payments` separates read-only quotes, reservation fences, canonical
cash evidence, atomic application, returns and financial-void ownership.
Migration 0122 adds immutable order terms, retained reservation transitions,
per-journal cash effects and per-original-effect void payable allocations.
The bounded financial comparison captures those sources beside official ledger
entries and reconstructs their Cash/AR/payable/suspense, document and schedule
relationships; missing fulfilled effects and excess original-source returns
require review. The snapshot's scope remains conservative across the customer.

New intents and returns own subscription, sorted customer plans and the engine
append lock before order/journal/statement mutation. Destructive debt actions
check the same plan ownership and refuse live reservations. Successful payment
commits Cash/Receivables, exact signed document lines, journal/statement counters,
reservation consumption, fulfillment and outbox together. Unknown/released
allocation becomes Cash/RefundPayable. Daily policy records collection-only
effects without calculating earned revenue. Terminal dispute replay validates
retained effects and audit; it never repairs missing cash implicitly.

Refund/chargeback returns consume each original payment effect once. A journal
void pins that effect's remaining receivable-funded portion to the canonical
void entry and hash. Plan-order refunds and disputes exclude those shares.
All confirmed external cash losses remain recorded, with unallocated excess in
Adjustments suspense; neither wallet nor CreditLine is used for these returns.

### Mixed statement source voids (#927)

Migration 0125 adds immutable `statement_source_voids`: original/reversal line,
exact journal, canonical void entry/hash and timestamp. Business-authorized void
locks subscription and every customer plan before journal/append/document work.
Complete captured financial comparisons establish each line's original source;
source-selected reversals and retained repayment-payable shares commit with the
financial void. Any unresolved intent on an affected statement refuses.

The independent document/debt mapper verifies the retained opposite, journal
ownership and canonical void before excluding the pair from current debt. A
remaining mixed document stays issued/past-due/paid; only entirely reversed
documents become void. Subsequent returns use each original payment effect's
receivable or reserved payable. Fresh evidence commits the `sourceVoids` rows
and referenced ledger entries; old frozen bundles remain byte-for-byte unchanged.
Whole-statement release-review refuses mixed sources and directs finance to the
original journal; this is source correction, not automatic replacement invoicing.

### Transaction-owned application checkout (#930)

Migration 0126 adds the explicit application-only scope and immutable
`application_checkout_orders` association (application, customer, credential and
exact request). Existing grants gain no authority. Wallet/bundle checkout uses
the ordinary payment writer with an optional internal application authority
context: business lock, current credential/customer check, existing-order replay
or exact fresh quote, order/binding/association, commit. Permission checked only
before this transaction would race revocation/archive and is not sufficient.

A domain-separated SHA-256 key keeps application operations distinct from portal
keys. The association pins original quote and return destinations. Recovery reads
recheck current authority and reuse the production checkout driver and retained
merchant version. Provider calls occur after the local transaction commits; its
authorization decision is the boundary, and later revocation cannot undo an
already-authorized external operation. Unknown external outcomes retain the order
UUID for provider idempotency. Payment and fulfillment remain authenticated
merchant/outbox operations, not application assertions. Historical reads do not
bootstrap ledgers, resume providers or change account state.

Application plan checkout extends the existing quote and payment writer (#931).
The plan quote takes the business lock before the existing customer-plan row lock;
current application authority remains checked within the order transaction. The
immutable `planPayment` snapshot and its fingerprint feed the existing activation
and refund engine. Absent new optional fields are omitted on serialization so
retained wallet/bundle request equality and recovery survive the extension.
No new migration, entitlement writer or provider path is introduced.

Application evidence publication (#934) stores immutable request/application/
customer/credential/selection identity in migration 0127 while holding current
authority locks. It releases that connection before the existing multi-step
evidence publisher; a one-connection pool therefore remains viable. The scope
input freeze, deterministic marker and frozen descriptor retain crash recovery.
Application capture has at most 1,000 artifacts, 256 referenced entry links,
4 MiB serialized collector and 16 MiB final bundle. Direct scans fetch at most
1,001 rows and reject overflow, while nested statement/journal/effect groups
cap at 256 rows. Variable usage/payment/fulfillment/refund/adjustment data is
measured in PostgreSQL within the same snapshot before transfer. Limits refuse
without truncating the declared evidence scope. The ordinary portal retains its
existing larger export semantics; it does not inherit these application limits.
### Application statement checkout joins existing debt ownership (#935)

Application selectors and exact quote receipts carry optional statement terms;
absent fields remain absent when serializing retained wallet/bundle/plan requests.
The application guard runs inside the ordinary order transaction under business
ownership; named statement creation then uses the established subscription,
ordered plan-owner and ledger append locks and rechecks the exact source
fingerprint. Reservation, payment binding, order and application association
commit atomically. Quote reads use one repeatable-read snapshot and do not reserve.

Fulfillment, release, refund, chargeback and source-void fencing use the existing
statement payment implementation. No parallel application accounting or synthetic
human principal is introduced. The provider driver retains original destinations
and provider identity through unknown outcomes and credential rotation.
## Scoped first-call receipt projection

`customer_readiness` reads the partial indexed successful accounting projection,
then validates each bounded candidate against the existing scoped receipt path
and pure verifier. It checks canonical actor/request identity, recomputed charge
and settled revenue postings for the wallet share after quota allocation before returning a navigation identity. Ledger
opening uses `open_existing`, so a readiness read never bootstraps a ledger or
runs lazy financial migrations. The public verification page only resolves a
private entry after current personal customer authentication and record-scope
filtering; its ordinary pasted-bundle mode remains public.

## Customer serving readiness

`customer_serving_readiness` composes the personal key visibility predicate,
`ServingAccess::public_models_filtered_in`, the shared read-only sale resolver
and `Wallet::preview_gateway_funding_in` in one read-only repeatable-read
transaction. The chat-mode route filter applies before the bounded selection;
application model reads keep their existing all-mode projection. The wallet's
immutable account registry opens before borrowing the snapshot connection;
absence is explicit and never triggers bootstrap or lazy migration.

The dashboard's `useGettingStarted` consumes this scoped response and the
separate canonical receipt projection. It no longer reads the deployment admin
token, aggregate available balance or raw key count. All sample amounts remain
integer credit-minor; the conservative reservation intentionally retains the
gateway's pre-discount behavior. Provider/rate/policy checks remain outside the
funding snapshot.

### Transactional application lifecycle signal queue (#937)

Immutable application endpoints and their separate delivery queue preserve namespace
ownership; customer webhook endpoints are never inherited. Owner mutations reuse
business ownership, current capabilities and immutable mutation/audit receipts.
Runtime metadata uses explicit notificationsRead and current credential checks.
Source-table AFTER triggers enqueue only bounded resource identities, in the
source transaction, for application-owned customers. This covers staff, callback
and background writers without best-effort after-commit gaps. Unchanged updates
do not enqueue; rollback removes both changes and signals. The ledger schema is
untouched. Usage signals are opt-in on usage creation/status changes; they are not
complete ledger change-data capture. Existing endpoint creation is not backfilled.

Each original UTF-8 body is capped at 4 KiB and immutable. At most two active
endpoints bound each source fan-out. The existing webhook job first services its
customer batch, then claims at most 32 application signals with eight concurrent
sends, 120-second lease fencing and the existing ten-attempt backoff. Only enabled
targets are claimable. ProviderHttp resolves and checks every address set, disables
proxies/redirects, and pins approved destinations before signatures are attached.
Fixed error categories exclude destination and receiver data. Retry preserves
original ID/body; owner retry resets only the bounded attempt cycle.

The separate Python/SQLite receiver persists exact signed inbox bytes and performs
serialized current reads. Acknowledgment means durable intake, not successful
state reconciliation. Its snapshots cannot reactivate state from a stale signal
because the signal itself has no state fields. Natural expiration/boundaries
still need on-use reads. Source coverage and proof guarantees remain explicit.

### Separate embedded-application example store (#942)

The example's Python process owns SQLite customer mappings, immutable operation
inputs, durable attempt counts, retained customer key/checkout responses and trust
records. A store is fixed to one deployment/application; process-level POSIX locks
serialize local write/retry attempts. Server credentials and namespace checks
remain authoritative. The example persists before I/O and never infers funding,
entitlement or payment from local state; successful cached responses are historical
receipts. Unknown inference refuses beyond a conservative server-replay window.

The signed receiver writes its exact inbox and current scoped snapshots in the
same separate application database. Receipt/evidence export keeps original bytes,
while a clean installed verifier consumes retained scope/key/hash offline. A
loopback capability URL may expose the one customer's payment SDK handle; it
never exposes the application credential. This example adds no server ledger or
credential model and is not a replacement for a public application's own auth.

### Business monthly credit approvals

`customer_credit.rs` authorizes monthly facility reads/decisions under current personal Business capabilities. Reads check ledger absence and terms in one repeatable-read snapshot; existing wallets use a read-only facade and an authority-checked snapshot. A fresh read-committed authority check runs after releasing the snapshot so a concurrent completed staff revocation cannot be hidden by repeatable-read visibility. The facade opens outside the transaction to avoid a second checkout from a one-connection pool. Writes preflight authority/replay/archive state before wallet initialization, then recheck inside the Business lock, acquire the organization admission lock and reuse the credit lock. `Wallet::set_credit_limit_in` borrows that transaction so its ledger append and threshold reset commit with organization terms, `business_mutations` and `admin_audit`. The receipt stores no-op decisions too, preventing a historical retry from overwriting later terms. Initial empty ledger bootstrap remains outside the financial transaction; no facility or terms commit until final authority succeeds. Existing statement issuance and dunning continue consuming the same term columns.


### Staff monthly statement inspection

`customer_statements.rs` reads monthly `statements`/`statement_lines` under
reports authority in a repeatable-read snapshot, with customer/statement pairing,
page and expanded JSON byte limits. It borrows one connection, never opens a
Wallet, and rechecks current authority after releasing the snapshot so a completed
staff revocation cannot hide behind old visibility. Existing statement row mapping
is shared; elapsed due-date display is a pure projection. No read invokes global
overdue updates, payment reconciliation, ledger bootstrap or proof generation.


## Atomic monthly statement issuance (#1009)

Monthly generation and finalization use borrowed transaction helpers. The lock
order is organization admission, organization share, ledger append, then the
monthly document row. The supplied wallet must belong to that organization.
Existing issued documents return without rebuilding their source, terms, lines
or proof window. Draft generation reads current terms rather than a caller's
possibly stale organization object.

One materialized SQL source query computes usage totals, grouped lines and the
ordered window hashes from one READ COMMITTED statement snapshot. The append
lock stabilizes ledger-only credit draws and repayments through commit. This
also covers the legacy usage writer, which can insert a usage row after the
settlement transaction and does not own the append lock. A later usage row does
not partially enter the commitment. This is snapshot consistency, not a claim
that no more historical usage can arrive or that an independent provider
attested the counts.

The anchor, issued document, replacement lines and `statement.finalized` enqueue
commit or roll back together on one connection. Repeated or concurrent issuance
returns one standing document and produces one anchor/event. Retained anchors
from the old split-transaction path are accepted only if the raw key, descriptor,
document binding and exact metadata-only marker shape agree; otherwise issuance
refuses with an explicit recovery conflict. Existing ledger bytes and canonical
hash formats are unchanged. Staff authority/audit and repayment operations are
separate follow-ups under #1006.


## Reviewed monthly staff mutations (#1011)

`monthly_statement_actions` composes the atomic monthly writer under the existing
personal Business authority lock. It preflights current `fundsWrite`, customer
ownership and exact replay, releases that connection before wallet initialization,
then repeats authority/replay/state checks in the writing transaction. Locks then
follow organization admission/share, ledger append, document. The read's draft
review digest commits identity, figures, lines, terms and UTC day. Finalization
recomputes its document under those locks; a mismatch rolls back the newly appended
anchor and all other effects before any receipt can commit.

Migration 0129 retains immutable `(mutation_id, statement_id)` result coordinates,
with null for an empty generation. The existing immutable business mutation/audit
keeps actor, exact action and reason. Result and financial writes share the commit,
so an old generation replay cannot refresh a newer draft and a finalized replay
cannot append another anchor or event. Current authority still gates historical
recovery. Bounded line decoding is shared with staff inspection; over-limit detail
cannot be silently issued through this reviewed path. These actions do not alter
monthly repayment or plan-statement policy.


## Atomic monthly repayments (#1013)

`monthly_payments.rs` owns deployment recorded payments. A global action-key
advisory lock preserves the historical audit namespace, followed by organization
admission/row-share, credit, ledger append and statement row locks. The selected
period cap is read only under these locks; a borrowed credit-only append, FIFO
standing/events and audit share the same transaction and pool connection. The
ordinary reconciliation path also serializes its ledger snapshot and standing
updates so a delayed reader cannot overwrite a newer paid result.

Existing payment entries retain their original keys and bytes. Replays require
the complete credit-only ledger shape and matching statement/amount/entry audit;
missing or inconsistent source evidence fails closed without a new posting.
The helper returns current standing beside the original receipt.





## Staff payment reference ownership (#1015)

Migration 0130 backfills `payment_receipt_references` from existing immutable
manual receipts and manual orders without rewriting them. Existing duplicate
references retain a historical-conflict reservation without selecting a winner.
Source table write locks span backfill and trigger installation so an older
writer cannot insert an unclaimed reference during upgrade. AFTER INSERT triggers
claim one exact reference for a manual receipt, manual order or monthly repayment;
this protects old manual writers too. Source identity and claims are immutable. The constraint is shared
across customers, keys and actors; manual ON CONFLICT retries still skip insertion
and retain the original source. A duplicate claim aborts the source transaction.

`monthly_repayments` performs current Business funds authority/source preflight,
releases its connection before wallet initialization, then checks again inside
the financial transaction. The existing Business mutation/audit assigns a stable
actor receipt, whose UUID derives the credit-only ledger key. The monthly payment
helper locks organization admission/share, credit, append and document; it checks
period debt and updates FIFO standing/events on the borrowed connection. The
reference/result row commits last, so a claim or event failure rolls back cash,
mutation, audit and standing. Exact retry returns immutable result coordinates
after current authorization; it never repeats a financial write.


### Authenticated plan dispute amount and replay (#1028)

Merchant intake validates every order dispute against its immutable order
conversion. Recording re-reads the accepted retained event, checks its receipt
coordinates, serializes the merchant/case identity, and commits one dispute and
one plan contest increment. Identical later notifications return before tracking;
changed source terms conflict. Non-plan return locking retains its existing order.

Independent reconciliation captures each dispute's authenticated inbox receipt
and compares identity, pinned currency and exact integer fiat-to-credit amount
before comparing official cash entries. Its independent arithmetic does not reuse
the writer's conversion helper. Thus a wrong dispute amount and an equally wrong
ledger posting cannot certify each other. Missing historical source evidence is
reported as incomplete comparison, never guessed from the order's full price.

### Invoice accounting generations (#1027)

Migration 0131 retains immutable correction requests/results, original/new
document IDs, line references, and accounting generations. An original
`plan_accounting_periods` snapshot is never rewritten. A successor references
that source and stores its own net fee and completed recognition boundary;
nullable `plan_accounting_effects.journal_id` leaves original effects unchanged.
The generation view and unique indexes distinguish recognition days per invoice.

`invoice_corrections` owns preview/apply. Apply checks personal FundsWrite, locks
Business and customer ownership, verifies the bounded original sources/entries,
and commits original void, successor accrual/documents, effects, receipt and
audit together. Exact replay precedes reinspection of later financial activity.
Dispute intake takes the same Business fence before order/journal mutation.

The independent comparator traces every generation to sold terms and predecessor
lines, checks the completed UTC boundary and canonical entry/hash, reconstructs
old payable at the recorded append boundary, and excludes later returns from
the immutable receipt. Reports trace copied credits back through original line
links so a cash refund is never relabeled as a noncash discount. Evidence
captures a bounded immediate predecessor and actual void/accrual entries,
including gross legacy void entries whose net amount is zero.

The charge receipt reader resolves exact identifiers through scoped operations
and immutable ledger identities, then reads financial facts from hash-verified
entries. It does not depend on `request_log` or reprice through the current
catalog. Operation/attempt diagnostics are a separate bounded, allowlisted
projection; missing diagnostics do not erase ledger evidence. The reader opens
only an existing ledger and makes no financial/bootstrap writes.

Request corrections use the Business lock for actor-scoped mutation replay and
the tenant append lock for source verification, cumulative bounds and append.
`request_corrections` retains source/credit hashes, actor, reason and the exact
ledger posting day. Revenue debit / purchased Wallet credit is a distinct
adjustment with a document marker, so consumption scopes cannot read it as
unattributed history or accidentally recover spending budgets. Period evidence
collects corrections by posting day and includes their original source as
linked supporting evidence even when that source predates the period.

Policy publication, customer acceptance and admission use separate records.
`billing_policy_versions` hashes an immutable canonical offer including Business
identity; readiness and timestamps are metadata. Acceptance takes the Business,
current session and organization admission locks in existing authority order,
checks live owner/admin membership and advances a per-customer monotonic revision.
An expected customer ID prevents a reviewed intent following a switched session.

`operation_billing_terms` commits with operation, hold, watch and quota. Its own
canonical digest binds Business/customer/operation/key/hold, exact protocol and
stream mode, accepted policy, sale digest, complete sanitized retail route prices,
discount, output bound, ceiling and arithmetic/estimator versions. Array position
identifies each retained route for subsequent attempt correlation. It deliberately
outlives diagnostic-operation retention. It contains no prompts, response bodies,
provider credentials or wholesale rates. Existing sale/settlement encodings are
unchanged. Recovery's exact attempt binding remains the next stage.

### Provider-reported recovery ownership

`usage_recovery` is created with gateway admission, sharing the reservation and
immutable `operation_billing_terms`. `usage_recovery_attempts` retains one
append-only restricted dispatch context before the paid POST, including the
supplier rate snapshot, original configuration/credential generation and lookup
capability. It stores no plaintext secret or prompt/response. Raw response usage
is reduced to allowlisted presence-aware components; cumulative reports merge
without summing and contradictory components stay invalid.

Generic stale-hold and operation sweepers exclude these reservations, including
an under-lock recheck. Terminal handoff fixes the deadline. The regular hold job
processes at most sixteen due recoveries, each lookup bounded to ten seconds and
4 MiB. Fresh 45-second claim generations fence stale workers. Closure locks
key → recovery → subscription → ledger and commits funding, ledger, usage,
operation ownership CAS, attempt evidence and watch removal together. Diagnostic
request-log writes follow commit; receipt discovery uses durable financial data.
Supplier-cost failure cannot prevent customer closure. A failed transaction can
retry; a completed financial outcome cannot accept late extra debit. In-process
gateway settlement counters do not count every deferred recovery; use the durable
recovery queue and usage ledger for completeness. WebSocket snapshots reconcile
live UI from PostgreSQL across worker processes.

### Supplier source and comparison records

Migration0143 adds append-only `supplier_statement_sources` and
`supplier_statement_comparisons`. Raw JSON strings preserve numeric lexemes;
`RawValue` parses exact signed base10 amounts into checked i128 units at10^-18.
Source canonical bytes bind identity/version/actor, request, parsed facts and
channel configuration snapshot. Comparison canonical bytes bind its identity,
source, actor/reason and captured coverage/evidence. These are ordinary financial
application records, not changes to vendored ledger tables or customer money.

Repeatable-read writes take a nonwaiting Business row lock and version that row,
then authenticate the live session and lock staff membership. Stale snapshots or
competing ownership fail retryably. Source, first comparison and existing Business
audit commit together. Comparison history reads are bounded metadata; exact
source reads select one comparison, avoiding unbounded history exports. New-policy
attempts use durable execution context; legacy estimates lack that complete
provenance and remain unknown. Diagnostic missing/cache coverage uses explicit
UTC timestamp bounds, independently from the attempt-start cohort. Never multiply
winning usage by retry count or reconstruct historical costs from current rates.

### Streaming evidence checkpoints

The v2 policy opts SSE chat into `usage_recovery`; v1 canonical policy documents
and nonstream scope remain unchanged. `gateway/reported_stream.rs` is a strict
bounded event decoder, separate from permissive legacy adapters: each event is
at most 64 KiB, at most one million events, with stable safe completion identity
and only the supported text shape. Repeated final reports merge as constraints,
never sums. `checkpoint_recovery_observation` locks recovery, verifies the live
execution owner/lease and saves allowlisted usage and attempt identity before
forwarding that event. It stores neither prompt nor output text. Terminal transfer
or lease loss fences further writes; worker-loss closure reads the last checkpoint.

Normal finish plus DONE, interrupted transport, timeout, cancellation, invalid
structure and worker loss remain distinct observations. The existing finalizer
closes each funding source and usage once; v2 permits known components on an
interrupted stream while retaining a failed operation. Generic compatible-provider
IDs are evidence identifiers, not lookup authorization: only safe `chatcmpl-` IDs
with explicit storage and pinned canonical OpenAI capability can be retrieved.

## Cala integration branch foundation (#1271)

The accepted replacement architecture is documented in
[cala-integration/final-plan.md](cala-integration/final-plan.md). `core::accounting`
coordinates one hook-capable Cala operation and scoped account/effect mappings;
`core::financial_evidence` stores customer-local canonical records and Merkle
nodes in shared tables. `verify::accounting` is pure Rust/WASM and has no Cala or
SQLx dependency. Wallet now uses this adapter for all monetary paths. Pure
doubleentry canonical/Merkle/signature helpers remain; its PostgreSQL engine is
test-only. The integration branch stays nondeployable until the separately
reported correctness, screening and review gates finish.

## Agentgateway and Rig evaluation

The evaluation branch places Agentgateway on customer ingress and on a loopback supplier relay. The external processor uses the authenticated gateway router. Each allowed retry uses the selected channel and a new durable attempt. The task worker keeps its pinned supplier endpoint. Rig can encode synchronous provider requests within the existing checked transport. See [gateway comparison](../examples/agentgateway/COMPARISON.md).

## Optional cross-protocol Chat relay (#1302)

Channel aliases now resolve to a set of `Serving` records with independent pinned upstream models. Credential opening follows customer/key/channel/target filtering; mandates narrow the same candidates. The HTTP gateway owns the bounded Chat-to-Messages mapping in `gateway/chat_bridge.rs`. The selected supplier dialect controls path, authentication, optional Rig encoding and raw usage parsing. The relay feeds original SSE events to the supplier adapter, then translates only client output. Agentgateway remains transport-only. Retail price snapshots, reservation, attempts, settlement and recovery retain their existing owners. Translated responses bypass semantic cache and explicitly accepted provider-reported text terms are rejected before dispatch.

Gateway attempts pin `upstreamModel` and `protocol` before dispatch. The Business-wide charge lookup additionally returns owner-only `supplierAttempts`, separate from the customer-safe financial receipt and its export. Historical attempts may lack these fields. Shared-alias funding previews consider all authorized targets.

## Agentgateway control-plane compiler (Phase 1, #1311)

On the isolated dataplane branch, `core::gateway_config` reads one Business's
channels, available credentials, aliases, weights, fallback lists and protection
policy under repeatable read. `server::gateway_config` compiles pinned v1.8.0
JSON and publishes validated private candidates through `GatewayConfigSync`.
Post-commit PostgreSQL notifications accelerate a two-second reconciliation
worker; same-directory atomic replacement lets existing Agentgateway streams
retain their original route while new calls use the replacement. A lifetime file
lock gives one publisher ownership of the private directory. Shared directory
mounts preserve rename visibility across the Kiri/Compose boundary.

Concrete models are internal, carry the exact supplier model and channel UUID
response attribution, and are addressed by public weighted/failover virtual
models. The compiler preserves each requested model's own fallback list without
expanding other models' lists. ExtProc conditionally requests usage for streamed
Chat only and strips internal attribution. Phase 1 introduced the authenticated
hook address; the direct financial implementation follows below. Automatic
paid POST retries stay disabled because the pinned proxy also retries ambiguous
transport errors. Passive health eviction still changes subsequent route picks.
The historical Phase 1 delivery retained the relay and Rig; Phase 2 removes Rig
and deprecates forwarding. See [Phase 1 operation](roadmap/agentgateway-dataplane/PHASE-1.md).

## Direct Agentgateway data plane (Phase 2)

`processor/` now owns authenticated admission and response accounting directly
against core. `gateway/billing/` holds reusable request classification, bounded
SSE parsing, pinned financial turns and settlement confirmation. It does not
forward HTTP requests. HTTP management and ExtProc share `FinancialRuntime` for
billing events, metrics and customer rate windows. The legacy HTTP transport
is deprecated during this branch transition.

The flow is customer → public Agentgateway HTTP listener → private Agentgateway
LLM listener → supplier. The public listener invokes ExtProc exactly once. The
inner hop ensures locally generated translation/authorization failures are also
observed and cleaned by the financial hook. Header grants bind admitted routes
to current credentials and settings; the response fingerprint identifies the
actual credential, model and channel. Both proxy hops exclude POST retries.
Candidate billing terms are durable before dispatch. For ordinary policy calls,
the concrete attempt is recorded when the attributed response arrives; a lost
response does not establish a guessed winning supplier. Accepted native OpenAI
provider-reported policies retain their pre-dispatch recovery attempt.

Whole responses and success SSE suffixes wait for confirmed settlement. Missing
usage, interrupted streams and dropped clients follow zero-charge closure or
durable pending recovery; no success marker implies an outstanding Hold. Usage
is taken from client-protocol bodies, never only from ExtProc metadata. Published
media terms reserve the full model input context plus bounded output. See the
explicit support matrix and aggregate-pricing limits in `unsupported.md`.

### Gateway operational observations

ExtProc records attributed outcomes against the current credential and endpoint.
Credential quarantine, cooldown and backoff are database state consumed by the
compiler. `gateway_probes` holds catalog observations; `gateway_alerts` holds
bounded bad-key reasons. Neither participates in money or proof construction.
The probe worker uses database leases, bounded concurrency and checked HTTP GET;
manual probes share that path. Admin health aggregates private proxy counters
and stored observations. Adding a pool key does not multiply channel weight.
