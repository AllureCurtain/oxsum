# Coordinated metrics dependency validation

Issue #1334; development validation on December 8, 2026, from main
`0bbf2f056eca67256e9553b0bc6fff1884ebcd77`. This is not release-candidate
certification and does not authorize merging or promotion.

The workspace upgrades `metrics` from 0.24.6 to 0.25.1 and
`metrics-exporter-prometheus` from 0.18.3 to 0.19.0 together. The exporter
retains `default-features = false`: oxsum owns its existing HTTP scrape route.
The resolved graph has one metrics facade shared by oxsum-server,
oxsum-integrations and the exporter. The compatible transitive lock updates
include metrics-util 0.21.0, sketches-ddsketch 0.4.2 and rand_xoshiro 0.8.2.
No registry, instrumentation, endpoint or authentication code changes.

## Validation

- Pinned `scripts/fmt-check.sh` passed.
- Strict Clippy for oxsum-server and oxsum-integrations, all targets, passed.
- Five focused server metrics/telemetry tests passed: operator-token scrape
  protection, request/pool metrics, surface-specific rate-limit counters,
  Solana operator gauges and collector span delivery.
- A full workspace nextest run with `--no-fail-fast --test-threads 4`
  completed in 1068.410 seconds: **2765 passed, 2 failed, 33 skipped**.
  The failures were `doubleentry::postgres::the_deferred_backend_conforms`
  (open-item residual assertion) and
  `funding_preview::retained_sold_quota_preserves_debt_restrictions_without_closing_or_renewing`
  (funding preview allowance assertion).
- Both failing cases subsequently passed together in the same workspace
  feature union with `--test-threads 1` (2 passed in 2.592 seconds). An earlier
  fail-fast full run also failed the deferred conformance case, which passed
  its first isolated rerun. The full suite was not repeated solely to obtain
  a green run. These results do not establish a root cause or a clean full
  workspace run; candidate acceptance must still meet its own gates.

## Dependency audit follow-up

On December 14, 2026, the branch was rebased onto
`d2d470f75aa0d486bc535a747f0c923880f17fd4`. The lockfile updates
`serde_json` to 1.0.157, `lettre` to 0.11.26, `email-encoding` to 0.4.4,
`serde` and its derive/core crates to 1.0.230, and `pin-project-lite` to
0.2.19. `cargo audit` passes with three warnings for `astral-tokio-tar`
0.6.4, `chrono` 0.4.45 and `parquet` 58.4.1.

Strict Clippy for oxsum-server and oxsum-integrations, all targets, passed.
All four release dependency guard tests and the active dependency graph check
passed. `cargo tree --locked -i metrics` resolved one facade at 0.25.1.
The five focused metrics/telemetry tests passed against the rebased tree.
The workspace run also verified the upstream latency histogram in
`gateway::a_scrape_counts_the_settled_turn` and passed the earlier funding
preview regression.

The four-thread workspace run finished in 1133.600 seconds with **2766 passed,
1 failed, 33 skipped**. `the_deferred_backend_conforms` failed its residual and
dimension checks. The test harness prefers a dedicated PostgreSQL instance
because concurrent transactions in other databases can hold back the cluster's
sequencing watermark. The Docker CLI used a custom socket outside the default
testcontainers search paths and `DOCKER_HOST` was unset.

With `DOCKER_HOST` set to the active local Docker context's Unix socket, all
four deferred-sequencing tests passed in parallel in 1.590 seconds under the
same workspace features. Docker events confirmed four separate `postgres:17-alpine`
containers started and were removed. These focused results cover the one
failure from the full run. The same test also failed on the base commit in
[nightly shard 3](https://github.com/AllureCurtain/oxsum/actions/runs/49143450191/job/151176017539)
and passed in that run's [37-test engine job](https://github.com/AllureCurtain/oxsum/actions/runs/49143450191/job/151176017277).

Reproduction (with the local test database and pinned Agentgateway available):

```sh
scripts/fmt-check.sh
cargo tree --locked -i metrics
python3 scripts/test_release_dependencies.py
python3 scripts/check-release-dependencies.py
cargo audit
cargo clippy -p oxsum-server -p oxsum-integrations --all-targets -- -D warnings
cargo nextest run -p oxsum-server --test server \
  -E 'test(/^(metrics|telemetry)::/)'
cargo nextest run --locked --workspace --no-fail-fast --test-threads 4
# For a local Docker context with a nonstandard Unix socket
DOCKER_HOST="$(docker context inspect --format '{{.Endpoints.docker.Host}}')" \
  cargo nextest run --locked --workspace --no-fail-fast --test-threads 4 \
  -E 'package(=doubleentry) and binary(=postgres) and (test(deferred) or test(=concurrent_sequencing_passes_do_not_duplicate_positions))'
```

The coordinated dependency update supersedes the separate upgrades proposed in
#1327 and #1328.
