# Gateway integration comparison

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
