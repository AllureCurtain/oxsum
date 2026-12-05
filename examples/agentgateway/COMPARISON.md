# Gateway integration comparison

> Historical evaluation evidence. The relay, Rig encoder and processor profiles
> described here are retired. See [current data-plane setup](../../docs/development.md#agentgateway-data-plane-conformance).

Issue #1300 keeps four configurations on one branch for the adoption decision. The synthetic supplier implements the actual HTTP protocols. The database, admission, credentials, prices, attempts, refunds, receipts and recovery come from oxsum. Each configuration executes a fresh copy of the workload with isolated customer funds.

| Configuration | Customer endpoint | Supplier request encoding | Transport |
| --- | --- | --- | --- |
| Native | oxsum HTTP | oxsum | Checked supplier client |
| Rig | oxsum HTTP | Rig 0.47.1 with native extensions | Same checked client |
| Agentgateway | Agentgateway 1.8.0 | oxsum | Authenticated ExtProc and a static supplier relay |
| Combined | Agentgateway 1.8.0 | Rig with native extensions | Same processor and relay |

## Route ownership

| Public surface | Handling in the combined profile |
| --- | --- |
| Chat Completions, Responses, Messages and both Gemini actions | Agentgateway calls the in-process financial router over authenticated ExtProc. After reservation, the selected protocol wire prepares the supplier request. Raw whole or streamed replies feed the existing protocol decoder, accounting and terminal output. Gemini preserves the encoded model path and streaming query. |
| Embeddings and rerank | The same path uses input-only accounting. Rig handles text input and document lists. oxsum retains native support for token arrays and provider-specific shapes. |
| Requests negotiating HTTP charge trailers | The public listener selects a transparent HTTP route to the same authenticated oxsum handler when the client sends `TE: trailers`. The selected supplier relay still carries the call. The handler emits the trailer after settlement. A client may also retrieve `GET /api/v1/charge-receipt?identifier=<request-id>`. |
| Models and scoped charge receipts | Agentgateway forwards the exact reads to oxsum. oxsum applies customer authentication, permissions and scoping before reading local data. |
| Task submit, read and cancel | Agentgateway forwards the customer request to the task handler. oxsum pins the chosen relay endpoint at submission. The background worker polls that endpoint. Cancellation and settlement keep their existing durable identities. |

The first synchronous supplier POST rides the client's ExtProc exchange. Additional policy-permitted attempts use the prepared checked HTTP client to the same private Agentgateway relay. The route prefix selects the pinned supplier. A credential change, route change or fallback model still uses oxsum's own attempt record. The provider-reported policy keeps its single-attempt rule. The proxy has zero configured retries or mirrors. An unrecognized relay origin is refused by the ExtProc profile.

Rig runs its provider-specific `Wire::encode` without an SDK network client. Its generated fields and authentication feed the admitted request. The adapter preserves the customer's native JSON spellings, extensions, version headers and the financial output ceiling. Inputs outside Rig's typed vocabulary use the native request encoder. Raw replies and SSE bytes remain the input to oxsum's usage decoder, including absent counters, reported zeroes and the separate Anthropic cache lifetimes. Task polling, catalog access and accounting are owned by oxsum in all profiles.

## Stream lifetime

The combined profile defaults to 120 seconds idle and 1,800 seconds total. The absolute timer starts when oxsum accepts the authenticated ExtProc stream. Each request shares it across admission, supplier attempts, forwarding and settlement. Successful reads of headers or nonempty supplier body frames, nonempty request chunks, and completed sends to the bounded proxy channel refresh inactivity. A checked HTTP retry reports its headers and nonempty frames too, including a whole JSON answer that oxsum must read before it can send anything to the client. Lease heartbeats and empty upstream data frames do not count as progress. A slow downstream can exhaust the idle budget under sustained backpressure. At either deadline oxsum cancels the exchange. Existing durable settlement or recovery determines the receipt. An operation heartbeat runs every 15 seconds against a 60-second lease from before dispatch, including legacy ExtProc attempts waiting for headers. For legacy billing set the separate hold-age backstop (OXSUM_HOLD_TIMEOUT, default 30 minutes) to cover the configured execution budget. The separate recovery evidence window starts at a terminal observation or lease loss.

For direct provider-reported calls, including the HTTP charge-trailer route, the checked supplier client uses the same idle value per read and total value from supplier dispatch through body consumption. Direct legacy calls and asynchronous task polling retain their existing limits. If the first supplier response ends with its headers and a legacy policy permits retry, Agentgateway 1.8 has already closed the original response body. In that case the processor buffers the replacement response for an ExtProc immediate reply, up to 2 MiB. This limits incremental delivery on that particular fallback. The supplied proxy routes configure no shorter HTTP deadline. Set `OXSUM_GATEWAY_IDLE_SECS` and `OXSUM_GATEWAY_TOTAL_SECS` in seconds, and budget for delays from any separate client or ingress proxy.

## Measured results on December 2, 2026

Each configuration passed the same 47 protocol and financial scenarios. On the same implementation, the workspace suite passed 2,722 tests with 25 skipped. A separate suite passed all 17 real-proxy tests, including the Rig customer client, loss of the proxy and recovery after failed settlement. The [machine-readable results](comparison-results.json) include the scenario names, source revisions, individual Chat timings and full capacity reports.

| Configuration | Whole Chat p95 to end of body | SSE Chat p95 to end of body | Short load p95 to first chunk | Short load p95 to end of body |
| --- | ---: | ---: | ---: | ---: |
| Native | 60.818 ms | 57.051 ms | 45.807 ms | 179.691 ms |
| Rig | 62.091 ms | 63.760 ms | 45.629 ms | 177.025 ms |
| Agentgateway | 59.227 ms | 55.723 ms | 49.796 ms | 176.936 ms |
| Combined | 82.584 ms | 53.272 ms | 58.632 ms | 197.606 ms |

The first two columns use five rotating rounds and 50 measured requests per shape and configuration. The short load used 10 customers, 20 keys, five slots and a 100 ms supplier delay. Each configuration completed 100 of 100 requests, charged the expected 700 minor units and finished with zero per-customer balance drift, reserved funds and open holds.

### Five-minute streaming load (D09)

Both runs provisioned 1,000 wallets and 10,000 keys, targeted 20 submissions/s for 300 seconds and reached 100 simultaneous supplier streams with a five-second delay. The generator skips missed ticks at the concurrency limit. The submission rate counts requests sent during scheduling. The completion rate includes the time to drain outstanding streams. The p95 overhead upper bound subtracts the configured supplier delay from client-observed end-of-body time.

| Configuration | Successful / submitted | Submitted/s | Completed/s | First chunk p95 | Overhead upper bound p95 | Expected / charged (minor units) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Native | 5,912 / 5,912 | 19.707 | 19.384 | 42.958 ms | 77.582 ms | 41,384 / 41,384 |
| Combined | 5,909 / 5,909 | 19.697 | 19.374 | 45.280 ms | 82.353 ms | 41,363 / 41,363 |

Every successful request produced one settled operation and one usage record. Both runs ended with zero failures, zero open holds, zero reserved balance and zero summed absolute per-customer balance drift. Both fell short of the 20/s throughput target and recorded a p95 overhead upper bound below 100 ms.

These measurements used debug test binaries, PostgreSQL 17.12 and deterministic loopback suppliers on one 12-core, 24 GiB Apple M6. Conformance and capacity ran at `45c72e58`. The rotating latency rounds ran at `df8beb43`. The only intervening change corrected the capacity fixture's shared-wallet assertion. Reference-host capacity (4 vCPU, 8 GiB Linux), eight-hour endurance and real-provider interoperability remain open.

### Admission and operational log timings

Three pairs of 15-second local runs used the combined profile at 20 requests/s with 10 customers, 20 keys, a 12-request concurrency limit and a 200 ms streaming supplier. The run order was before/after, after/before, before/after. Each side completed 900/900 requests and charged exactly 6,300 minor units with zero open holds, reserved balance and absolute per-customer drift. The table uses nearest-rank percentiles over individual observations. The [per-run accounting and timing results](admission-timings.json) include all six run summaries.

| Interval (ms) | Before p50 / p95 | After p50 / p95 |
| --- | ---: | ---: |
| Local key queue | 0.006 / 0.010 | 0.007 / 0.010 |
| Local customer queue | 0.005 / 0.007 | 0.006 / 0.007 |
| Pool checkout, begin and transaction setup | 0.604 / 0.807 | 0.605 / 0.820 |
| Initial guard SQL and key ownership lookup | 0.801 / 1.321 | 0.802 / 1.217 |
| Subscription, authority rechecks, terms and financial posting | 10.400 / 14.508 | 10.413 / 13.667 |
| Write the hold watch and wallet share | 0.345 / 0.621 | 0.179 / 0.308 |
| Bind hold and reload parent | 0.375 / 0.644 | 0.386 / 0.666 |
| Commit and hooks | 0.618 / 0.932 | 0.621 / 0.991 |
| Admission through commit | 13.160 / 18.467 | 13.067 / 17.674 |
| Post-settlement operational log write | 0.663 / 1.009 | 0.664 / 1.043 |

Each interval includes the elapsed time of its SQL calls and any waiting within them. Subsequent authority rechecks take additional row locks in the reservation interval. Re-entering the same customer append lock uses the scope cached on the transaction. Writing the known wallet amount during the hold insert removes one SQL round trip and one row update. The operational log measurement times the awaited database write after legacy settlement and excludes row construction and financial commit. At this cost the branch keeps its immediate availability for request lookup. Whole-request p95 varied from 256.106 to 261.016 ms before and 257.649 to 259.030 ms after. The ranges overlap.

To reproduce, use `6dd65c4b` for the two-write version and `88c144bc` for the single insert. The measured binaries share the production changes at those revisions. Some regression-test additions were still being finalized when the first binary was built. The command below produces a request-matched summary at either revision using the summary script from the current evaluation branch. A new output directory keeps prior measurements intact.

```sh
export DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres
export OXSUM_AGENTGATEWAY_BIN=/absolute/path/to/verified/agentgateway
export OXSUM_COMPARISON_CASE=combined RUST_LOG=oxsum_gateway_timing=debug
export SOAK_RATE=20 SOAK_SECONDS=15 SOAK_CONCURRENCY=12 SOAK_STREAM_MS=200
out=$(mktemp -d)
SOAK_REPORT="$out/run.json" bash scripts/soak.sh >"$out/run.log" 2>&1
python3 scripts/gateway-phase-summary.py "$out/run.log"
```

The real-proxy suite also runs one individual Chat stream for over 310 seconds using the combined profile. It checks all 60 content frames, one success terminator, one supplier call, an 18-minor-unit receipt and release of the hold. Shorter tests verify stalls, an absolute deadline under continuous progress, cancellation after usage has been saved, and a paced whole-response retry that outlives the idle budget under a single reservation. A separate retry takes longer than its initial 60-second lease and runs a real stale-hold recovery pass before the final supplier headers.

## Run the comparison

With PostgreSQL running, build and execute the profiles from this branch. The harness creates its own scratch databases, supplies test-only credentials and starts the verified proxy on ephemeral loopback ports.

```sh
export DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres
python3 scripts/gateway-comparison.py all --output /tmp/oxsum-gateway-comparison
```

The output directory must be new so a failed run retains its evidence. `--binary /path/to/agentgateway` selects an installed binary and verifies it against the platform digest. Individual phases are `conformance`, `latency` and `capacity`. Each latency round warms both whole Chat and SSE with five requests and times ten more per shape through end-of-body. Every call has an independent 12-minor-unit charge oracle. Five rotating rounds yield 50 measured calls per shape and configuration. The capacity phase uses the existing streaming soak, including its account-by-account conservation checks. The longer historical workload remains available through `OXSUM_COMPARISON_CASE=combined scripts/soak.sh --d09` with `OXSUM_AGENTGATEWAY_BIN` set to the verified executable.

## Run a persistent evaluation deployment

1. Use a separate evaluation database, deploy the branch binary and configure test channels, prices, funded customers and accepted sale terms as usual. The native control uses direct supplier base URLs and the normal HTTP listener. To select Rig on that listener set `OXSUM_PROVIDER_ADAPTER=rig` before starting the process.
2. For the external profiles, use the [comparison configuration](comparison.json). Its public ingress listens on loopback port 18080. The oxsum HTTP listener in the template is `127.0.0.1:8080`, the gRPC processor is on 18085 and the egress listener is on 18086. The private port 18081 serves the primary local fixture, and 18087 the secondary. Place the template in a private runtime file and substitute a dedicated random alphanumeric secret of at least 32 characters for the token placeholder. Retain the surrounding CEL quotes.
3. Set `OXSUM_ADDR=127.0.0.1:8080`, `OXSUM_PROCESSOR_PROFILE=relay-routes`, `OXSUM_PROCESSOR_ADDR=127.0.0.1:18085`, `OXSUM_PROCESSOR_SUPPLIER=127.0.0.1:18086` and the matching `OXSUM_PROCESSOR_TOKEN`. Choose `OXSUM_PROVIDER_ADAPTER=native` or `rig`. Start oxsum, then run the verified Agentgateway binary with `-f /path/to/private-config.json`.
4. Set each channel base to the egress URL with its supplier prefix and actual provider base path, for example `http://127.0.0.1:18086/primary/v1` or `http://127.0.0.1:18086/secondary`. Permit the exact loopback IP in the internal destination policy. Configure async channels the same way. Only the static, operator-reviewed egress configuration selects the next network hop. The example uses loopback HTTP on the reviewed host. Restrict both private listeners and protect the runtime file as operator assets.
5. Point customer SDKs at port 18080 and keep ordinary oxsum customer credentials. OpenAI-style clients expect a base ending in `/v1`. Gemini clients use the `/v1beta` routes. The existing [Rig customer example](../rig-chat/README.md) also exercises this endpoint.

## Rollback

Stop new admissions through the experimental deployment. Direct new calls to the control deployment with its direct supplier channels. Keep the old relay mapping, processor, workers and pinned credential material available until outstanding streams, queued tasks and usage-recovery rows close. Repointing an in-use static relay prefix can redirect an already admitted task. Add a new prefix when changing its destination. Reconcile by request ID and leave uncertain attempts to their existing recovery owner.
