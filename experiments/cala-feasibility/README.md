# Cala feasibility experiment

Issue #1269. The production server is not switched. Read
`docs/benchmarks/cala-feasibility/design.md` and `comparison-scope.md` for the
implemented claims, intentionally missing capabilities and frozen gates.
Cala 0.37.0 is the only accounting engine in this executable. All candidate SQL
uses SQLx 0.9.1 and a hook-capable DbOp; production oxsum uses SQLx 0.8.6.
The vendored obix 0.21.1 dependency has one recursion-limit build patch;
see `vendor/README.md`. Cala accounting source is unchanged. `Cargo.lock` pins every transitive version.
The known signing seed, API keys and XTS unit are local fixtures, not deployment
credentials. XTS represents one integer credit minor in this isolated journal;
it is not a fiat conversion or a production currency decision.

Run from the task worktree to inherit `.worktrees/.cargo/config.toml`.
Database names must start with `oxsum_cala_`; every run requires a new name
and retains it. Never use existing production or baseline databases.

```sh
scripts/fmt-check.sh
SQLX_OFFLINE=true cargo clippy --manifest-path experiments/cala-feasibility/Cargo.toml --locked --all-targets -- -D warnings
docker exec oxsum-postgres-1 createdb -U postgres oxsum_cala_example_unique
CALA_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/oxsum_cala_example_unique \
  SQLX_OFFLINE=true cargo nextest run --manifest-path experiments/cala-feasibility/Cargo.toml --locked --run-ignored all
SQLX_OFFLINE=true cargo build --release --locked --manifest-path experiments/cala-feasibility/Cargo.toml
```

Binary: `<repo>/.worktrees/target/release/oxsum-cala-feasibility`.
Commands: `suite`, `catalog`, `contention`, `provision COUNT`, `execute JSON`,
`recover`, `audit`, `export NEW_DIRECTORY`, `serve PORT`,
`verify RECEIPTS_JSON RETAINED_CUSTOMER RETAINED_PUBLIC_KEY RETAINED_HEAD`.
`verify` runs without database configuration or access. Export manifests are
convenience transport, not independently trusted pins. Retain their key, customer
and head through an independent channel before subsequent verification.

`CALA_DATABASE_URL` is required for database commands; `CALA_POOL` defaults to
30. `CALA_FAULT=reserve_rollback|close_rollback`, `CALA_STOP_AT` and `CALA_MARKER`
are explicit test injection inputs. SIGKILL fixtures retain aborted databases.
Standalone operation lease: 10 seconds; HTTP fixture lease: 30 seconds. These are
declared test policies, not production recovery windows. `recover` never invokes
a supplier. HTTP serving polls recovery/outbox at 250 ms and starts Cala's normal
Jobs service. Delivery is a local sink, not signed production webhooks.

```sh
python3 experiments/cala-feasibility/faults.py --binary /ABS/FROZEN_BINARY --output /ABS/NEW_OUTPUT
python3 -m venv /ABS/VENV
/ABS/VENV/bin/pip install -r experiments/cala-feasibility/requirements.txt
/ABS/VENV/bin/python experiments/cala-feasibility/protocol_test.py --binary /ABS/FROZEN_BINARY --output /ABS/NEW_OUTPUT
```

`guard.py` imports the retained baseline's `gateway-diagnostic.py` read-only
and records its digest. `run_matrix.py` verifies candidate/control hashes,
requires clean frozen candidate source, creates a funded isolated seed and runs
fresh control/candidate databases in alternating order. No database is dropped.
The exact matrix command is recorded alongside artifact identity. Baseline
credentials/closed seed are read only. Synthetic credential files and unrelated
host process lists are excluded from the published evidence package.

The minimal HTTP contract is `openapi.yaml`, separate from production
`crates/server/openapi.yaml`, whose routes and fields do not change.

Completed measurements, acceptance boundaries and module replacement work are
recorded in `docs/benchmarks/cala-feasibility/report.md`. The later reporting
helpers do not alter the frozen candidate binary:

```sh
python3 experiments/cala-feasibility/observer.py --matrix /ABS/MATRIX
# Run these after the matrix has finished; output paths must be new.
python3 experiments/cala-feasibility/snapshot.py /ABS/MATRIX /ABS/NEW_SNAPSHOT.json
python3 experiments/cala-feasibility/summarize.py /ABS/MATRIX /ABS/NEW_SUMMARY.json
```

The observer must run alongside the matrix and can stop after its ten configured
runs; it has a 6,000-second upper bound. Its as-run source is preserved with the
report. A three-second sampler cannot establish absence of short lock waits.
The candidate's pool-acquisition latency distribution is not instrumented.
