# Phase 1 architect review

> Historical handoff: implementation through Phase 4, multi-cloud channels and
> the Solana Kit migration merged in PR #1312 on 2026-12-05. The original
> branch restrictions, pending checks and phase-specific limitations below
> describe that handoff, not the current main branch. Current acceptance and
> remaining external gates are recorded in the
> [operator execution checkpoint](../operator-launch/EXECUTION.md).

Status: Phase 1 implementation complete and stopped for architect review. Three
unchanged clock-sensitive regression tests remain red; this is not a green full
workspace or release certification. Phase 2 has not started.

All work is confined to `refactor/agentgateway-dataplane`. No merge to `main` has occurred.

## Commits and complete file inventory

### `feae5abc8ded610175dec27ef7a7aed0f576c961` — docs: define the Phase 1 Agentgateway control-plane contract

- `M` `TODO.md`
- `M` `crates/server/openapi.yaml`

### `de1fee7c9325e8a459c171ad8b680395df4adc10` — feat: snapshot and notify Agentgateway configuration changes

- `A` `crates/core/migrations/0152_gateway_config_sync.sql`
- `A` `crates/core/src/gateway_config/mod.rs`
- `A` `crates/core/src/gateway_config/snapshot.rs`
- `A` `crates/core/src/gateway_config/types.rs`
- `M` `crates/core/src/lib.rs`

### `d776ffa8510a9799092ca06d19f43b6e02ecd39b` — feat: compile and atomically sync Agentgateway configuration

- `M` `crates/server/Cargo.toml`
- `M` `crates/server/openapi.yaml`
- `A` `crates/server/src/gateway_config/compiler.rs`
- `A` `crates/server/src/gateway_config/mod.rs`
- `A` `crates/server/src/gateway_config/settings.rs`
- `A` `crates/server/src/gateway_config/sync.rs`
- `A` `crates/server/src/gateway_config/tests.rs`
- `A` `crates/server/src/gateway_config/worker.rs`
- `M` `crates/server/src/lib.rs`
- `M` `crates/server/src/main.rs`

### `c2e4b7e9de8b0b0c5972d92dfeeb231852498b65` — test: verify gateway reload and paid request replay safety

- `M` `crates/server/tests/server.rs`
- `A` `crates/server/tests/server/gateway_config.rs`
- `A` `crates/server/tests/server/gateway_config/process.rs`
- `A` `examples/agentgateway/dataplane.json`
- `M` `scripts/agentgateway.py`

### `8c08bb65122a7dddefdc67e1bfc7805272da62c5` — test: register the gateway policy in the schema inventory

- `M` `crates/core/schema-inventory.txt`

### `21a3cd8da2eafa1e41ff3530c46fcca4177f4834` — build: add Kiri-compatible Agentgateway control-plane orchestration

- `M` `.env.example`
- `A` `deploy/Dockerfile.agentgateway`
- `A` `deploy/docker-compose.agentgateway.yml`
- `M` `deploy/operator.env.example`
- `M` `docs/README.md`
- `M` `docs/api.md`
- `M` `docs/architecture.md`
- `M` `docs/decisions.md`
- `M` `docs/development.md`
- `A` `docs/roadmap/agentgateway-dataplane/PHASE-1.md`

### `0dae89749b791182b483abfc32a9d97516c76912` — fix: isolate migrations from gateway publisher settings

- `M` `crates/server/src/main.rs`
- `M` `crates/server/tests/server/install_ops.rs`
- `M` `docs/roadmap/agentgateway-dataplane/PHASE-1.md`

The final review-only commit adds this file and records the explicit Kiri Docker
socket in the Phase 1 runbook. Its hash is reported in the handoff; it can also be
resolved with `git log -1 --format=%H -- docs/roadmap/agentgateway-dataplane/PHASE-1-REVIEW.md`.

## Configuration sample

The compiler-generated sample is `examples/agentgateway/dataplane.json`. Its credentials and UUIDs are fixed synthetic fixtures. Both the macOS arm64 executable and Linux arm64 container validate it successfully.

- Every concrete model sets `responseHeaders.set.x-oxsum-backend` and `visibility: internal`.
- `llm.virtualModels` contains weighted and ordered failover examples.
- Every model includes passive eviction and streaming `include_usage` defaults/overrides.
- `llm.policies.extProc` authenticates with dedicated metadata and fails closed.
- Request/token protection buckets are included. Retry is explicitly GET/HEAD-only.

## Review conditions and limits

1. **Paid same-request failover is disabled.** The pinned proxy retries ambiguous transport errors independently of status codes. The compiler therefore forbids POST replay; passive eviction affects subsequent requests. Phase 2 needs an explicit solution before paid failover can be enabled.
2. **No financial processor is delivered in Phase 1.** The separate v2 endpoint is absent and fails closed. Synthetic test processors only exercise transport and header stripping. Cala, proofs, Rig and the legacy processor are unchanged.
3. **File publication is eventually consistent.** PostgreSQL NOTIFY plus a two-second repair timer converges to committed snapshots. Validation and rename are verified; there is no running-gateway acknowledgement protocol. Invalid input preserves the last valid file, so Phase 2 must enforce current revocation/admission authority independently.
4. **Governance is intentionally limited.** The first active non-cooled credential is selected. Instance-wide protection settings have an internal deployment API/SQL contract. Credential rotation, active health, operator UI and per-customer financial enforcement remain their assigned phases.
   The pinned failover schema uses concrete models and priority groups, with health/latency selection inside each group. Stored weights apply to the weighted strategy; they are not combined with failover priorities.
5. **Destination validation covers syntax and literal IP policy.** This Phase 1 compiler does not reproduce the legacy per-attempt DNS resolution/pinning transport. Network egress enforcement must be reviewed before enabling paid data-plane traffic.
6. **Container evidence scope is explicit.** Kiri PostgreSQL and the pinned Linux Agentgateway were run; the native production sync CLI was exercised with a SELECT-only role and a read-only directory mount. The complete Compose graph validated and its Agentgateway image built. A new full oxsum Linux image and the complete three-container profile were not built/booted in this run.

## Validation results

All commands ran from this worktree. Raw transcripts are retained under
`local-notes/agentgateway-phase1/` (gitignored, local review evidence). Database
credentials below are the disposable local PostgreSQL defaults; configuration
fixtures contain synthetic upstream and processor secrets only.

### Formatting, lint and contract

```sh
scripts/fmt.sh
scripts/fmt-check.sh
cargo clippy -p oxsum-core -p oxsum-server --all-targets -- -D warnings
cargo test -p oxsum-core -p oxsum-server --doc
npm --prefix web ci
npm --prefix web run codegen
git diff --exit-code web/src/api/schema.d.ts
npm --prefix web run test:contract
python3 -m py_compile scripts/agentgateway.py
git diff --check
```

The formatter, strict Clippy and contract checks passed. Codegen produced no
client schema changes; the contract suite passed all 16 tests. After the final
migration-environment correction, `scripts/fmt.sh` and `scripts/fmt-check.sh`
again exited 0, and strict Clippy for both changed crates exited 0 in 8.60 seconds.
Logs: `fmt-final.log`, `fmt-check-final.log`, `clippy-final.log`, `npm-ci.log`,
`codegen.log`, `contract.log`. Earlier successful checks remain in `fmt-check.log`
and `clippy.log`.
Doctest compilation also exited 0; both crates contain zero runnable doctest
examples. Its full output is in `doctests.log`.

### Pinned executable conformance and live SSE reload

```sh
DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/oxsum \
  OXSUM_GATEWAY_CONFIG_SAMPLE="$PWD/examples/agentgateway/dataplane.json" \
  python3 scripts/agentgateway.py test-config
../agentgateway-tools/agentgateway --validate-only \
  -f examples/agentgateway/dataplane.json
```

Result: **10 passed, 944 filtered/ignored tests skipped, 16.192 seconds**, exit 0.
The command explicitly includes the otherwise ignored real-process tests and
verifies the pinned executable checksum. The standalone sample validator also
exited 0 with `Configuration is valid!`. Logs: `config-conformance.log` and
`sample-validation.log`.
The earlier exploratory `config-conformance-final.log` predates this successful
10-test run: it recorded 6 passing and 1 failing out of the previous 9-test
selection while the retry test was being corrected. Its name does not designate
the final result; `config-conformance.log` is the later, final conformance run.

The SSE test pauses a live supplier stream, commits a database model mutation,
waits for atomic publication and confirms a new request reaches `supplier-next`.
The original `supplier-model` stream then completes both content chunks,
terminal usage **7 input / 3 output**, and `[DONE]`, with one supplier attempt.
The synthetic processor receives the winning channel header and strips it from
the client response. A separate mid-stream failure path is not retried.

The same suite verifies commit-only NOTIFY/rollback; channel, credential, alias,
weight, fallback and protection-policy changes; cooldown repair; invalid snapshot
retention; mode 0700/0600, exclusive publication, idempotency and validator
rejection cleanup; missing ExtProc with zero supplier dispatch; 503 eviction
without paid POST replay; and a supplier consuming a POST then disconnecting
before headers without a duplicate execution.

### Kiri and deployment

```sh
kiri engine status
kiri engine start
/Users/yao/.kiri/bin/docker compose up -d
python3 scripts/agentgateway.py install --platform linux-arm64
/Users/yao/.kiri/bin/docker build \
  --build-context agentgateway-binaries=/Users/yao/dev/projects/oxsum/.worktrees/agentgateway-tools \
  -f deploy/Dockerfile.agentgateway -t oxsum-agentgateway:v1.8.0 .
POSTGRES_PASSWORD=compose-validation-only \
  OXSUM_IMAGE_REF=oxsum-phase1:review \
  OXSUM_RUNTIME_DATABASE_URL=postgres://runtime:validation@postgres:5432/oxsum \
  OXSUM_GATEWAY_CONFIG_PROCESSOR_TOKEN=PhaseOneSyntheticProcessorToken1234567890 \
  OXSUM_AGENTGATEWAY_TOOLS_DIR=/Users/yao/dev/projects/oxsum/.worktrees/agentgateway-tools \
  /Users/yao/.kiri/bin/docker compose \
    -f deploy/docker-compose.core.yml -f deploy/docker-compose.agentgateway.yml \
    config --no-env-resolution --quiet
/Users/yao/.kiri/bin/docker run --rm \
  -v "$PWD/examples/agentgateway:/config:ro" oxsum-agentgateway:v1.8.0 \
  --validate-only -f /config/dataplane.json
python3 local-notes/agentgateway-phase1/cli-smoke.py
```

The Linux image built successfully; its ID is
`sha256:ef3809064d6864b1eb9a3d19720030aa1e6dfa526859d1605c566d206a2344bd`.
The Compose graph and Linux sample validation exited 0. The smoke migrated its
own scratch database, started the production native sync CLI under a SELECT-only
role, and started Linux Agentgateway with the configuration directory mounted
read-only. Missing ExtProc returned HTTP 500. A committed policy change to 37 RPM
was published and observed through the Linux mount. SIGTERM exited 0, and the
smoke removed its own database, role and container.

Logs: `linux-install.log`, `container-build-final.log`, `compose-validation.log`,
`linux-validation.log`, `cli-smoke.log`. The first image build's GitHub TLS
download failure is retained in `container-build.log`; the final image consumes
the host installer's verified binary instead. An initial CLI smoke loaded an
unrelated parent `.env`; the isolated fixture now creates its own empty `.env`.

A final review also reproduced `--migrate-only` refusing the token-only publisher
environment inherited from Compose's deployment file. The fix skips publisher
settings for migration and extends the existing fresh/idempotent migration test.
The pre-fix failure is retained in `migration-env-before.log`.

### Workspace run and focused reconciliation

```sh
DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/oxsum \
  cargo nextest run --workspace --test-threads 4
DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/oxsum \
  OXSUM_CALA_TEST_CONTAINER=agentgateway-dataplane-postgres-1 \
  cargo nextest run --workspace --test-threads 4 --no-fail-fast
```

The first run stopped after **543/2740 executed: 541 passed, 2 failed, 40 skipped**.
The runtime-role and restore tests addressed the stopped old `oxsum-postgres-1`
container. Setting `OXSUM_CALA_TEST_CONTAINER` to the active Kiri container fixed
that environment mismatch; both tests passed in the subsequent complete run.
Log: `nextest-workspace.log`.

The complete run executed **2740 tests: 2734 passed (2 slow), 6 failed, 40 skipped**
in **1255.334 seconds**, exit 100. Log: `nextest-workspace-kiri.log`. The six failures:

| Test | Observed failure / action |
| --- | --- |
| `doubleentry::postgres the_deferred_backend_conforms` | Retail dimension slice returned 0 instead of 100. The harness attempts a dedicated container, then falls back to the shared cluster where unrelated transactions can hold back its watermark. The earlier run passed this test. Retry uses Kiri's explicit Docker API socket and serial execution; vendor code is unchanged. |
| `oxsum-core db::tests::schema_inventory_matches_the_migrations` | The new policy table was absent from the committed inventory. Fixed in `8c08bb65`; the complete run had already compiled the previous inventory. |
| `identity::migrating_twice_and_concurrently_is_safe` | Same inventory omission and fix. |
| `application_serving_reads::quota_pending_draw_ended_cancel_and_archive_are_read_without_transition` | Quota window was `notStarted` instead of `current`. |
| `funding_preview::retained_sold_quota_preserves_debt_restrictions_without_closing_or_renewing` | The immediately bound legacy quota was refused. |
| `admin::closing_a_month_seals_it_everywhere` | The queued job remained `pending` instead of `done`. |

The last three paths were not changed by Phase 1. A persistent psql-channel
measurement found the Kiri PostgreSQL clock about **84.77 ms behind the host**
with 0.08–0.25 ms query roundtrips. This is consistent with host-stamped period/job
timestamps being compared immediately with database time; it is diagnostic
evidence, not a completed root-cause proof. See `clock-diagnostic.log`.

Focused reconciliation rebuilt only the affected binaries and selected these six
tests plus the changed migration startup test:

```sh
DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/oxsum \
  OXSUM_CALA_TEST_CONTAINER=agentgateway-dataplane-postgres-1 \
  DOCKER_HOST=unix:///Users/yao/.kiri/run/docker.sock \
  cargo nextest run -p doubleentry -p oxsum-core -p oxsum-server \
    --test-threads 1 --no-fail-fast \
    -E 'test(=the_deferred_backend_conforms) or test(=db::tests::schema_inventory_matches_the_migrations) or test(=identity::migrating_twice_and_concurrently_is_safe) or test(=application_serving_reads::quota_pending_draw_ended_cancel_and_archive_are_read_without_transition) or test(=funding_preview::retained_sold_quota_preserves_debt_restrictions_without_closing_or_renewing) or test(=admin::closing_a_month_seals_it_everywhere) or test(=install_ops::migrate_only_brings_a_fresh_database_current)'
```

Result: **7 run, 4 passed, 3 failed, 2556 skipped**, 9.846 seconds, exit 100.
The deferred engine, both corrected schema inventory checks, and the revised
migration startup test passed. The two legacy quota tests and the month-closing
job test still failed with the same assertions. They are unresolved; no financial
implementation or vendor test was changed to mask them. Log:
`nextest-reconcile.log`. The full suite was not repeated after these focused
corrections, following the repository's evidence-reuse rule.

## Pinned upstream evidence

Agentgateway v1.8.0 reports commit
`131238ca603537775c76456586825f280f00a32f`. The matching primary-source copies used
to check schema, model selection, retry handling and session/config behavior are
retained in `local-notes/agentgateway-phase1/upstream/`: `schema.json`, `local.rs`,
`model_router.rs`, `retry.rs`, `httpproxy.rs`, `proxy.rs`, `health.rs` and
`config_store.rs`. The synthetic example and real-process tests provide runtime
evidence in addition to that source inspection.

## Six red-line review

| Red line | Phase 1 evidence and boundary |
| --- | --- |
| Zero financial drift | Compiler/worker only read snapshots and publish files. No Cala, settlement, evidence or proof implementation was changed. Full financial certification belongs to Phase 2; the new ingress fails closed without it. |
| SSE usage source | Every concrete model forces streaming usage. The live reload test retains terminal usage 7/3. No production usage parser is delivered; all client dialects still need Phase 2 coverage. |
| No mid-stream failover | GET/HEAD retry precondition excludes every paid POST; actual mid-stream and consumed-POST connection-loss cases do not replay. |
| No internal header/secret leakage | Private files and suppressed validator diagnostics protect credentials. Every model sets attribution; the synthetic hook strips it in live tests. Production header stripping is a required Phase 2 hook responsibility. |
| Contract/style | Internal OpenAPI contract preceded implementation; environment docs and English-only changes accompany it. See the formatter/Clippy/contract results above. |
| Branch discipline | All commits stay on `refactor/agentgateway-dataplane`. Local `main` remains `1f0185ce5933db6b3089e45ce68c24f4b05d0cd2`. No Phase 2 work or merge is included. |

## Follow-up architecture corrections (2026-12-04)

The continuation task repairs the two reviewed defects before Phase 2:

- HTTP, the processor and the config worker now share one shutdown signal and
  join their drains. A completed or disabled config worker cannot cancel either
  serving future; the nine-second deadline still bounds an incomplete drain.
- Removed model-wide `stream_options` defaults and overrides. A pinned-binary
  regression first failed because a `stream: false` request reached the supplier
  with `stream_options.include_usage=true`; the same fixture passes after removal.
  Non-streaming fixtures omit this field and assert its absence upstream.
  Phase 1 synthetic streaming fixtures now request usage explicitly; enforcing
  this only on streaming requests remains the Phase 2 financial hook's job.

Validation: `scripts/fmt.sh`, `scripts/fmt-check.sh` and
`cargo clippy -p oxsum-server --all-targets -- -D warnings` exited 0.
`cargo nextest run -p oxsum-server --bin oxsum`: 2 passed, 0 failed, 0 skipped.
`python3 scripts/agentgateway.py test-config` with the explicit local database
and sample output path: 10 passed, 0 failed, 946 skipped, 16.151 seconds.
The intentional before-fix reproduction was 0 passed, 1 failed, 871 skipped.
Logs are in `local-notes/agentgateway-phase2-to4/step0-*.log` and
`stream-options-before.log`. No unrelated financial or clock logic changed.
