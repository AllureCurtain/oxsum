# Unsupported and refused behaviors

The calls this API turns away, and the exact refusal each one gets. Every row is
a behavior a caller can test against — the error code is the contract, not an
implementation detail that might soften over time. The counterpart that says
what *is* wired is [integrations.md](integrations.md); the error envelope
itself (`{"error": {"code", "message"}}`) is `docs/api.md`.

## Schema rejections — 400 `VALIDATION_ERROR`

These fail before any business rule runs: `additionalProperties: false` on the
request schema means an unrecognized field is a rejection, never ignored.

| Refused call | Refusal | Why |
| --- | --- | --- |
| `POST /api/v1/orders` with `amountMinor` or `rate` in the body | `400` — `OrderCreateRequest` carries only `idempotencyKey`, `rail`, `purpose`, `displayAmountMinor`, `displayCurrency`, `purposeRef`, `promoMinor`, `returnUrl`, `cancelUrl` | the ledger amount is the server's conversion of `displayAmountMinor` at the rate it owns; a client-quoted figure could never be a fact (`crates/server/openapi.yaml` `OrderCreateRequest`) |
| `POST /api/v1/business/integration-credentials` with an unknown scope, wildcard customer, nonempty application `customerIds`, or legacy lifecycle scope | `400` — scopes are `customersRead`, `meteringWrite`, `customersProvision`, `billingRead`, application-only `customersLifecycleWrite`; legacy grants need 1–1000 UUIDs except provision-only may start empty | application grants reach only their provisioned accounts; neither grant admits a wildcard (`openapi.yaml` `IntegrationCredentialRequest`) |
| `POST /api/v1/orders` with a `purpose` of `planPeriod`/`invoiceRepayment` and no `purposeRef` | `400` | the arm needs the receivable or plan it settles (`crates/core/src/payment_orders.rs`) |
| `stream: true` on `POST /v1/embeddings` or `/v1/rerank` | `400` — "this surface does not stream" | input-only surfaces price the request, not a stream (`crates/server/src/gateway/billing/request.rs`) |
| Image/audio/document input without explicit published `media` terms, unsupported video or unknown MIME type | `400` before reservation/dispatch | operators must publish aggregate token rates and a hard model input context ceiling; the entire ceiling is reserved for admitted media |
| Streaming/binary image or audio output, image batches (`n != 1`), speech generation, image edits, audio translation | `400` before reservation/dispatch | this rollout admits JSON image generations and multipart audio transcriptions with complete token usage only |
| `POST /api/v1/admin/organizations/{id}/manual-receipts` with `amountMinor` ≤ 0 or a reused `reference` | `400` / `409` | receipt terms are validated; `reference` is deployment-wide unique |

## Authority refusals — 401/403/404 as designed

Crossing an authority boundary is refused the way the boundary is defined —
often *not found* rather than *forbidden*, so a probe learns nothing about
what exists.

| Refused call | Refusal | Why |
| --- | --- | --- |
| `POST /api/v1/topups` (the retired customer manual top-up) | always `403` | customers may initiate a checkout or redeem a code, never assert money arrived; deployment receipts go through `POST /api/v1/admin/organizations/{id}/manual-receipts` (`openapi.yaml:3688`) |
| `POST /api/v1/holds` / `POST /api/v1/settlements` as a customer | `403` | customers freeze through the gateway, never directly; the metering surface is for `meteringWrite` service credentials |
| A metering call with an `oxs-int-` credential lacking `meteringWrite`, or for a customer outside its explicit grant or application | `403` on scope; `404` on a foreign customer | scope and the explicit grant/application mapping are rechecked in the authorization transaction; a foreign customer is *not found* so customer ownership cannot be probed |
| An integration credential on `GET /api/v1/operations`, `/api/v1/bills`, `/api/v1/balance` — the customer's own records | `401`/`403` | `customersRead` grants the *business* customer list/detail only; the customer's consumption records belong to the customer |
| A customer's own `oxs-` key reading rows another credential booked — e.g. the `metering` operation a service's `oxs-int-` wrote | not an error: the rows are simply absent from `GET /api/v1/operations`/`/api/v1/bills` | customer-facing reads are scoped to the key that booked them (`CustomerRecordScope`); a member session or `GET /api/v1/admin/operations?organizationId=…` is the whole-org view |
| `POST /api/v1/business/integration-credentials` as a member key, staff short of `integrationsManage`, or a session without current TOTP | `403` | minting is owner authority + second factor; a consumption key can never mint credentials |
| `POST /api/v1/business/refunds/{id}/resolve` or `/disputes/{id}/resolve` as a customer, or staff lacking `RefundsWrite` | `403` | refund approval and dispute resolution are staff-only; the customer's side is `POST /api/v1/orders/{id}/refund-request` |
| `GET /api/v1/business/orders`, `/refunds`, `/disputes`, `/statements`, `/journals` as a customer | `403` | the business read surfaces need staff `ReportsRead`; customer membership never implies business authority |
| `POST /api/v1/auth/register` when the business policy is invite-only | `403` `FORBIDDEN` | self-registration is an explicit owner choice, not a default; `OXSUM_SIGNUP` cannot override it |
| An expired, revoked, exhausted or unknown evidence-share token on `GET /api/v1/evidence/{token}` | `410` — indistinguishable | a guessed token learns nothing about which shares exist |
| A signed merchant webhook on an unknown merchant/version coordinate | `404` | the path selects the signing secret; a guessed coordinate names nothing |
| A mis-signed merchant webhook | `401` | signature verification runs before any parsing |

## Replay and dedup refusals — 409 `CONFLICT`

The idempotency contract: same key with same terms replays; same key with
changed terms conflicts.

| Refused call | Refusal | Why |
| --- | --- | --- |
| `POST /api/v1/webhooks/merchants/{id}/versions/{vid}` with a provider `event_id` already received under different bytes | `409` — "merchant event ID was reused with different content" | the payload digest pins what the id first claimed; a mutation cannot rewrite the intake record (`crates/core/src/merchant_events.rs`) |
| Any write endpoint's `idempotencyKey` replayed with changed terms (order create, metering settle, integration-credential mint, manual receipt) | `409` | a key names one operation; identical terms return the original result, changed ones conflict — the original bytes win |
| A settled metering hold settled again, or a hold that is not outstanding | `409` / `404` | the settlement is derived from the hold's key and lands at most once |
| `POST /api/v1/admin/closings` for one month while a close of a different month is pending or running | `409` | the `close-month` kind holds one live run at a time — the kind's partial unique index makes the concurrency real, and a same-month retry instead answers `already-queued` naming that run (issue #1090) |

## Manual receipt provider refunds — 409 `CONFLICT`

An automated refund request or approval for a manual receipt, or an order
without its pinned merchant/version/payment coordinates, returns `409` before
new financial effects. Contact the business for out-of-band reconciliation.
Old manual pending records are retained for review and never sent to a provider.
This boundary does not imply a bank refund occurred or release historical money.

## Not routed — 404

These paths do not exist in the router at all; a call falls through to the
page fallback and answers 404.

| Not served | Where it stands |
| --- | --- |
| `/v1/fine_tuning`, `/v1/batches`, `/v1/moderations`, `/v1/assistants`, threads, `/v1/vector_stores` | no surface, no adapter — the `event` price mode can *meter* tool/image/audio/video token dimensions a service reports through `/api/v1/metering`, but these management/job endpoints are not inference surfaces |
| A batch embeddings API | `/v1/embeddings` is the synchronous single call; a token-array `input` is its batch spelling, not a job endpoint |
| `/v1/files`, `/v1/uploads`, fine-tuning job management | not wired |
| Long-running media generation as a wire-shaped endpoint | reachable only as the generic task relay `POST /v1/tasks` on a `protocol: tasks` channel — submit then poll, no provider-specific shape |
| Provider-account import OAuth | deferred — issue #506 is the named gap, documented so no reader assumes coverage |

## Behavior boundaries — refusals inside a supported surface

| Refused condition | Refusal | Why |
| --- | --- | --- |
| Event usage naming a dimension the resolved `event` price cannot bill | `400`, never partial-billed | the service declares the usage; an unpriceable dimension is fixed by the caller, not silently zeroed |
| A metering call for an insolvent customer | `402` `INSUFFICIENT_FUNDS` | a one-shot settlement cannot spend what was never there |
| A metering call for a suspended customer | `403` | suspension halts billing authority the same as consumption |
| A member key over its `spendLimitMinor` | `429` `KEY_LIMIT_EXCEEDED` on `/api/v1`, `insufficient_quota` on the gateway | the cap is enforced at admission — before upstream spend, not after |
| Semantic-response cache forwarding | retired on the Agentgateway data plane; every independent admitted request executes once | historical cache settings/receipts remain readable, but only explicit Idempotency-Key replay avoids a new supplier call |
| A payment rail's intent POST with the rail unconfigured | `503`; its inbound webhook `404` | a half-configured rail refuses to boot; an absent one names no handler |
| A signed price/mandate/expired credential replayed where not valid | 401/403 per surface | capabilities are verified per call, not cached beyond their terms |

`customerKeysWrite` is application-only. Legacy grants, human sessions and customer
consumption keys cannot invoke application key management. Foreign application/
customer/key identities return the same unavailable result; portal-issued keys
cannot be adopted. New keys require explicit finite limits and expiry within the
issuing credential. Archive/suspension refuses new issuance while allowing exact
historical receipt retrieval and explicit revocation under current authority.
Management-key rotation cannot recover an issued key's plaintext secret or replace
its original provenance. No funds, provider secrets or staff authority accompany
this scope.

Under provider-reported text terms, `thinking` is optional but, if present, must
be exactly `{"type":"disabled"}`. Enabled or extended objects, null and other
shapes return 400 before a hold or provider call. All paid ingress uses Agentgateway and the direct financial processor.

Under explicitly accepted `provider-reported-text-v2`, SSE chat is limited to
single-choice plain text. Nonempty reasoning, tools/media, invalid or changing
completion IDs, oversized events and unsupported frame structure terminate without a synthetic DONE. EOF/transport loss and timeout also abort
completion; error-frame delivery is not guaranteed after transport failure. Failed durable evidence writes abort the stream before terminal success. HTTP status remains 200 after streaming has begun;
read the SSE body and the durable charge receipt. Optional `stream_options` other
than exact `{"include_usage":true}` refuse with 400 before admission. All other admitted streams also use client-protocol usage; missing counts never
become local-estimate charges.

## Agentgateway v1.8.0 data-plane boundary

The direct ExtProc service supports the following tested client/provider pairs
for whole and SSE responses. Unsupported pairs return 400 before a Hold or
supplier call. Native provider behavior remains subject to the published model.

| Client | OpenAI provider | Anthropic provider | Gemini provider |
| --- | --- | --- | --- |
| Chat Completions | Yes | Yes | Yes |
| Anthropic Messages | Yes (Responses upstream) | Yes | Yes |
| Responses | Yes | No | Yes |
| Gemini GenerateContent | No | No | Yes |

No paid POST is retried inside the same request, including a connection loss
before headers. Agentgateway v1.8.0 cannot distinguish a consumed POST from a
safe retry in that case. Passive eviction can choose another supplier on the
next independent request. An idempotency key never authorizes a second dispatch.
Unknown/missing usage cannot finish a successful response: confirmed zero-charge
closure or the durable recovery state remains observable in the receipt. Partial
content is never used to invent a token charge on the new data plane.

`/v1/images/generations` accepts one non-streamed image result; multipart
`/v1/audio/transcriptions` accepts JSON/verbose JSON; `/v1/audio/speech`
synthesizes non-streaming binary audio billed deterministically from input text
bounds plus any flat request fee under explicit `media.audioOutput` pricing.
All three require native OpenAI/Azure routes; SSE audio streaming (`stream: true`
or `stream_format: sse`) is rejected with 400, and duration-only or empty
upstream media outputs cannot settle as successful billed usage. Aggregate media
prices explicitly include modality tokens within the ordinary input/output totals.
Counts outside those totals stay unpriced. No image/audio/document URL is fetched
by oxsum.
Cross-provider cache-write TTL details can be aggregated by Agentgateway; a
customer must not interpret aggregate cache-write tokens as a preserved 1-hour
TTL breakdown. Separate provider-reported recovery policies retain their narrow
native OpenAI text scope and explicit customer acceptance.

Only Agentgateway serves synchronous paid AI POSTs. The management listener
returns 404 for them; `/v1/tasks` remains the separate asynchronous task API.
Charge trailers and semantic-response cache serving are unsupported in v2.
Whole responses and confirmed post-Hold refusals expose their charged amount;
streams expose request identity and reservation, with the final charge in the
receipt. Supplier diagnostics are sanitized while the proxy's refusal status is
preserved. A missing-usage whole response returns 502 after a confirmed refund.
Gemini streaming requires `?alt=sse`; omitted or conflicting modes refuse 400.
Gemini channel `baseUrl` is an origin or deployment prefix: the native provider
appends `/v1beta/models/...`; do not append another `/v1beta` to the base.

An ExtProc transport interruption cannot reliably identify which remote peer
closed first. Both client drops and supplier disconnects may be recorded as
`stream_incomplete` / `upstream_error`; no receipt claims successful delivery.
The reservation closes against durable reported usage (zero when absent). A
pending idempotent request returns 409 until the durable response/receipt exists.
