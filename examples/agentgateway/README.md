# Agentgateway billing relay

This development integration runs `client -> oxsum -> Agentgateway -> supplier`.
Use Agentgateway **v1.8.0**, pinned by commit and platform SHA256 in `version.json`.
`config.json` is the exact configuration template used by the conformance tests.

oxsum authenticates the customer, pins the model and price, reserves funds,
records the paid attempt, reads provider usage, settles and confirms the result
before whole-response or SSE terminal success. Agentgateway forwards HTTP bytes
to one fixed supplier. It does not select models, normalize usage, cache results,
retry paid requests or decide charges. The supplier credential comes from the
existing encrypted oxsum channel credential pool.

## Run the development checks

From the repository root, with Python 3.11+ and cargo-nextest installed:

```sh
python3 scripts/agentgateway.py install
DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres \
  python3 scripts/agentgateway.py test
```

The installer downloads the official release for macOS arm64 or Linux
amd64/arm64, verifies its committed SHA256 before execution and keeps it in the
main repository's ignored `.worktrees/agentgateway-tools/` directory. An existing
binary can be selected with `--binary /absolute/path/to/agentgateway`; it must
match the same pinned checksum. The tests are explicitly ignored in ordinary
nextest runs; the dedicated runner refuses a missing database or invalid binary.
CI executes them from its existing nextest archive in `test-extras`.
Recorded local results are in [VALIDATION.md](VALIDATION.md).

The tests start a real Agentgateway process and deterministic local provider for
each case. They exercise the production oxsum router and real PostgreSQL/Cala,
using synthetic funded customers and the explicitly accepted
`provider-reported-text-v2` policy. They cover whole and fragmented SSE responses,
replay/conflict, denied admission, unknown usage, 429/503, upstream disconnect,
client cancellation, proxy process death and failed settlement followed by
recovery. The provider checks that a reservation exists before it executes;
receipts check exact charge, one usage row and no surviving hold. No paid model
or performance certification is involved.

## Manual local configuration

The checked-in example listens on `127.0.0.1:18080`, forwarding only
`POST /chat/completions` to a local supplier at `127.0.0.1:18081` with the same
path. Admin, metrics and readiness listeners are also loopback-only on ports
18082, 18083 and 18084. Start the synthetic supplier in one terminal:

```sh
python3 examples/agentgateway/mock-provider.py
```

It reports fixed fixture usage (11 input / 7 output tokens), supports whole and SSE
chat and makes no external calls. Use `max_tokens` of at least 7. Start the verified
relay in another terminal:

```sh
.worktrees/agentgateway-tools/agentgateway -f examples/agentgateway/config.json
```

That binary path is relative to the main checkout. From a worktree, use the
absolute path printed by `install`. Configure an existing oxsum `openai` channel
with base URL `http://127.0.0.1:18080` (no `/v1`, since this template matches
`/chat/completions`) and its supplier credential. Explicitly approve an `internal`
destination policy allowing only `127.0.0.1`; retain normal model prices and
customer policy acceptance. Call oxsum's `/v1/chat/completions` with the customer
key. Use [model onboarding](../../docs/gateway-model-onboarding.md) for channel,
price and customer setup.

The relay listener is trusted infrastructure, not an authenticated public billing
entry point: any trusted local process can reach it directly. Keep it inaccessible
to customers. oxsum's destination policy validates the relay address; it cannot
validate the relay's second hop. That hop is fixed in the reviewed configuration.
This template intentionally targets a local development provider. A real upstream
requires explicit TLS/host/egress configuration and its own checks; do not turn
this template into a dynamic forward proxy or expose it on all interfaces.

Keep one fixed supplier and one conversion/retry owner per route. Do not add proxy
retries, fallback, mirrors, caching or response transforms: those require new
billing and recovery validation. Stop new admissions and drain existing calls
before changing the mapping. Do not switch an uncertain in-flight call to another
route and repeat its paid POST.

## What this establishes

This is a tested intermediate relay connection. oxsum still owns the client stream;
it is not a replacement of the public gateway data plane, a speedup claim, or a
new financial API. Public request/response fields and customer billing rules remain
unchanged. Other protocols are outside this bounded configuration.

The later topology `client -> Agentgateway <-> oxsum billing` still needs an
authenticated, durable admission/attempt/observation/finalization contract,
including SSE terminal acknowledgement and process-loss recovery. Standard
ExtAuthz/ExtProc availability does not by itself prove those guarantees. Rig is
separate and conditional on a concrete provider capability or maintenance benefit.
