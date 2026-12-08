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

Reproduction (with the local test database and pinned Agentgateway available):

```sh
scripts/fmt-check.sh
cargo tree -i metrics
cargo clippy -p oxsum-server -p oxsum-integrations --all-targets -- -D warnings
cargo nextest run -p oxsum-server --test server \
  -E 'test(/^(metrics|telemetry)::/)'
cargo nextest run --workspace --no-fail-fast --test-threads 4
cargo nextest run --workspace --test-threads 1 \
  -E 'test(the_deferred_backend_conforms) | test(retained_sold_quota_preserves_debt_restrictions_without_closing_or_renewing)'
```

The coordinated PR replaces the incompatible split-upgrade approach in
#1327/#1328 for review. Those PRs remain open under the merge hold. No running
deployment was upgraded.
