# Phase 1 control-plane operation

> Historical handoff: implementation through Phase 4, multi-cloud channels and
> the Solana Kit migration merged in PR #1312 on 2026-12-05. The original
> branch restrictions, pending checks and phase-specific limitations below
> describe that handoff, not the current main branch. Current acceptance and
> remaining external gates are recorded in the
> [operator execution checkpoint](../operator-launch/EXECUTION.md).

Issue #1311 implements configuration compilation and hot synchronization on
`refactor/agentgateway-dataplane`. It does not implement ExtProc v2, change the
financial engine, remove Rig, or replace the production ingress. Stop at this
phase for architect review. The generated listener refuses requests while its
separate financial hook is unavailable.

## Sources and publication

`Db::gateway_config_snapshot` reads the singleton Business in one read-only,
repeatable-read transaction. Inputs are channels, current price-version weights,
channel-specific aliases, the first active credential outside cooldown, ordered
model fallback lists, and `oxsum.gateway_config_policy`. This includes direct
priced model names as well as aliases, following the existing catalog rules.
Task-provider channels remain outside this LLM compiler. Multiple credential
rotation and operator governance are Phase 3 work.

`GatewayConfigCompiler` decrypts credentials only for the private output. Concrete
models have stable opaque names, `visibility: internal`, protocol-specific
providers, `params.baseUrl`, and the exact supplier model. No generic OpenAI
`pathOverride` forces Chat Completions on translated Messages calls. Each model
sets `x-oxsum-backend` to its channel UUID, replacing any supplier value; ExtProc
must consume and strip it. Public names become weighted virtual models, or
ordered failover priority groups when a fallback list exists. A fallback model's
own fallback list does not expand the requested model's configured list.
Temporarily unavailable credentials remove their routes; expiry restores them.
The pinned failover schema accepts concrete models and priorities only. Within
one priority it uses Agentgateway's health/latency selection; stored routing
weights apply to weighted virtual models, not to that failover group. The two
strategies are explicit alternatives, not an inferred weight-plus-priority mode.

Each concrete model carries passive eviction, streaming usage defaults and an
`include_usage: true` override. These per-model fields normalize into the
Agentgateway AI policy. Streaming billing still requires terminal client-protocol
usage parsing in Phase 2. Deployment-wide request/token limits are per proxy
instance; they do not replace customer grants, key limits, prices or Cala holds.

Mutation triggers notify `oxsum_gateway_config` only after commit. The worker
subscribes before its initial snapshot and also reconciles every two seconds to
repair missed notifications, reconnects and cooldown expiry. One dedicated pool
connection is held for LISTEN. On failure it logs a secret-free error, preserves
the last valid file, and retries. A successful configuration mutation does not
promise that a running gateway has acknowledged the reload; this file transport
has eventual convergence, not an xDS acknowledgement contract.

`GatewayConfigSync` is the future transport seam. `FileGatewayConfigSync` checks
the pinned executable version/commit, locks the private directory across
processes, and serializes publications. It writes a unique 0600 candidate,
fsyncs it, runs `--validate-only` with a 15-second deadline and suppressed parser
diagnostics, then renames it over the live file and fsyncs the directory. Failed
or cancelled validation removes the candidate. Identical bytes do not rewrite
the file. The parent must already exist with mode 0700; symlink destinations and
public file modes are rejected. Install the executable with the checksum verifier
before startup. Generated configurations contain supplier and processor secrets;
never publish them or commit a deployed file.

## Additional pinned-binary findings

Two findings from Phase 1 affect the deployment boundary:

- Without `config.session.key`, v1.8.0 generates a session key and rewrites the
  source JSON as YAML. The compiler supplies a stable, domain-separated SHA-256
  session key derived from the dedicated processor token and disables the admin
  interface. The gateway mounts the directory read-only. This leaves the
  compiler as the only configuration writer.
- A configured retry policy retries `UpstreamCallFailed`, `UpstreamCallTimeout`
  and DNS failures independently of its HTTP status-code list. A supplier can
  consume a POST and disconnect before returning headers; replay would have an
  unknown execution outcome. Phase 1 therefore sets the retry precondition to
  GET/HEAD only. A failed POST is returned once; passive eviction can select a
  healthy priority on the next independent client request. Safe same-request
  paid failover requires Phase 2 review of this upstream limitation. Do not
  remove the precondition merely to make a 503 retry demonstration pass.

The tests exercise a real consumed-POST connection loss, a mid-stream failure,
passive eviction, one ExtProc exchange per request, response-header attribution,
and atomic reload while an old SSE stream is paused. Synthetic test processors
strip attribution and forward fixture bytes; they contain no financial engine
and must never be deployed for customer traffic.

## Native development with Kiri

Start PostgreSQL through the installed runtime:

```sh
kiri engine status
# Only if stopped:
kiri engine start
/Users/yao/.kiri/bin/docker compose up -d
python3 scripts/agentgateway.py install
```

Use a separate evaluation database. Apply migration 0152 with `oxsum
--migrate-only` under its owner role; serving and synchronization never run DDL.
Reapply runtime grants after migration as described in the Cala runbook.

Set all five `OXSUM_GATEWAY_CONFIG_*` variables documented in `.env.example`,
plus `DATABASE_URL` and `OXSUM_SECRET_KEY`. Use the installed absolute binary
path and a dedicated random alphanumeric processor token of at least 32
characters. Both sockets are loopback and must be distinct. The new hook address
must not point at the legacy processor; setting `OXSUM_PROCESSOR_ADDR` alongside
these settings is rejected. Create the private configuration parent first:

```sh
install -d -m 0700 local-notes/gateway-runtime
# Set OXSUM_GATEWAY_CONFIG_FILE to this directory's absolute config.json path.
cargo run -p oxsum-server --bin oxsum -- --gateway-config-sync
```

The standalone command runs only the snapshot listener and publisher. Normal
server startup can host the same worker when the variables are present. Start
the verified Agentgateway with `-f` pointing to the generated file. Phase 1 leaves
the v2 financial hook absent; ingress is deliberately fail-closed.

Protection policy is an internal deployment interface, documented before
implementation in `openapi.yaml`'s `x-oxsum-agentgateway-control-plane`. There is
no new public HTTP endpoint. Reviewed deployment SQL may update the singleton
policy, for example:

```sql
INSERT INTO oxsum.gateway_config_policy
    (consecutive_failures, eviction_seconds, requests_per_minute, tokens_per_minute)
VALUES (3, 30, 60, 12000)
ON CONFLICT (business_id) DO UPDATE SET
    consecutive_failures = EXCLUDED.consecutive_failures,
    eviction_seconds = EXCLUDED.eviction_seconds,
    requests_per_minute = EXCLUDED.requests_per_minute,
    tokens_per_minute = EXCLUDED.tokens_per_minute;
```

## Compose topology

Layer `deploy/docker-compose.agentgateway.yml` over the existing core profile.
PostgreSQL and the migration-only service keep their established roles. The
`oxsum` service publishes configuration and serves the existing portal;
Agentgateway shares its network namespace to reach the future private v2 hook.
The AI listener has no host-published port in Phase 1. The initializer installs a
verified Linux binary for both validation and execution, and creates the private
configuration directory. The directory is shared read-only with Agentgateway;
binding only `config.json` would retain the old inode after a rename.
The migration-only command ignores publisher settings: its shared deployment
environment contains the processor token, while only the serving service receives
the complete compiler settings and mounted validator.

```sh
# Select the Linux architecture of the Kiri engine, not the macOS executable.
python3 scripts/agentgateway.py install --platform linux-arm64
# For an amd64 engine use --platform linux-amd64.
# Set OXSUM_AGENTGATEWAY_TOOLS_DIR to the installer's absolute parent directory.
# Set OXSUM_IMAGE_REF to an image built from this Phase 1 branch.
# Copy/fill deploy/operator.env.example as deploy/.env; use a runtime DB login.
docker compose --env-file deploy/.env \
  -f deploy/docker-compose.core.yml -f deploy/docker-compose.agentgateway.yml \
  build agentgateway-init
docker compose --env-file deploy/.env \
  -f deploy/docker-compose.core.yml -f deploy/docker-compose.agentgateway.yml \
  up -d postgres
docker compose --env-file deploy/.env \
  -f deploy/docker-compose.core.yml -f deploy/docker-compose.agentgateway.yml \
  run --rm oxsum-migrate
# Provision/reapply the runtime database grants before serving.
docker compose --env-file deploy/.env \
  -f deploy/docker-compose.core.yml -f deploy/docker-compose.agentgateway.yml \
  up -d oxsum agentgateway
```

The image build uses a named local build context containing the installer-verified
Linux binary and checks its platform SHA-256 again. It does not depend on GitHub
TLS access from inside the Kiri VM. This profile is a branch development topology,
not a promoted release or a Phase 2 financial deployment.

## Reproduction and evidence

```sh
scripts/fmt-check.sh
cargo clippy -p oxsum-core -p oxsum-server --all-targets -- -D warnings
DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/oxsum \
  python3 scripts/agentgateway.py test-config
DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/oxsum \
  OXSUM_CALA_TEST_CONTAINER=agentgateway-dataplane-postgres-1 \
  DOCKER_HOST=unix:///Users/yao/.kiri/run/docker.sock \
  cargo nextest run --workspace --test-threads 4
npm --prefix web run codegen
git diff --exit-code web/src/api/schema.d.ts
```

`test-config` verifies the binary checksum, runs both library and aggregate
integration tests, includes the otherwise ignored real-process cases, and prints
successful test output. It requires an explicit database URL. To regenerate the
synthetic example, set `OXSUM_GATEWAY_CONFIG_SAMPLE` to the absolute path of
`examples/agentgateway/dataplane.json` when running it. That optional test output
contains only fixed fixture credentials. The final review report records actual
commands, results and remaining scope separately from this runbook.
The explicit Docker API socket lets testcontainers discover Kiri for suites that
require an isolated PostgreSQL instance; the container name selects the existing
development cluster for the Cala runtime-role and restore checks.
