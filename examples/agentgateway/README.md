# Agentgateway data plane

Agentgateway v1.8.0 is the synchronous inference ingress. Its public HTTP listener
calls the private oxsum ExtProc service before forwarding to a private native LLM
listener in the same process. The processor authenticates the customer, pins sale
terms, reserves Cala funds, and parses client-protocol response usage to settle
and write evidence. The management listener serves the portal, administration and
asynchronous tasks. No legacy paid Axum forwarding handler is mounted.

Use [the development runbook](../../docs/development.md#agentgateway-data-plane-conformance)
and the [Compose profile](../../deploy/docker-compose.agentgateway.yml). The
synthetic compiler output is `dataplane.json`; do not deploy its fixture secrets.
The pinned commit and platform checksums are in `version.json`.

```sh
python3 scripts/agentgateway.py install
DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/oxsum \
  python3 scripts/agentgateway.py test-config
```

The dedicated runner verifies the binary checksum and includes ignored process
tests. Ordinary gateway financial integration tests also require this executable,
selected through `OXSUM_AGENTGATEWAY_BIN` or the worktree-family default path.

Paid POSTs are never replayed automatically, even before response headers.
Passive eviction and persisted credential governance affect later independent
requests. Client usage, never metadata alone, drives SSE charges; terminal success
waits for confirmed closure. Missing counts never become local-estimate charges.
Read [support boundaries](../../docs/unsupported.md) and the
[review evidence](../../docs/roadmap/agentgateway-dataplane/PHASE-2-TO-4-REVIEW.md).

`COMPARISON.md`, `PROCESSOR.md`, `CHAT-RELAY.md`, `VALIDATION.md`, `config.json` and
`mock-provider.py` retain historical evaluation evidence. Their old relay/profile
instructions are not current deployment guidance.
