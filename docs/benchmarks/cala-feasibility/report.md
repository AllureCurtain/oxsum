# Cala feasibility experiment — 2026-11-29

Issue #1269; branch `feat/cala-feasibility`. No main merge and no production
engine switch. Core feasibility and full replacement readiness are different
judgments. This report records the bounded implemented slice; missing capability
and measurement gates remain unverified.

**Recommendation: conditional continuation of Cala integration evaluation.** The
implemented core satisfies shared physical storage, native integer reserve
limits, atomic accounting/business/evidence closure and tested recovery. This
justifies further integration work; it does not authorize replacing the engine
now. **Full replacement readiness: not ready. Full-product performance: insufficient
evidence.** The frozen matrix completed seven runs, stopped one at the original
resource ceiling, and left both hot-customer runs unexecuted. Nothing was merged
into main, and the production server still uses doubleentry.

Continuation should first unify the production SQLx transaction boundary and
choose the explicit credits unit, then implement the required commercial and
proof surfaces from `design.md` with every writer/reader converted. Keep customer
balances synchronous and avoid an unmeasured shared synchronous counterparty or
aggregate. Close the MSRV/build-patch and deployed-role/backup lifecycle gates.
Only then run equivalent full operations with equal supplier transport and
instrumentation, on an isolated host, including the missing hot pair, repeated
windows and endurance. A later correctness failure or unacceptable ownership
of the proof/upgrade burden can still reject Cala; historical test-data or old
proof-byte migration is not a selection gate.

## Reproducible identity

Frozen source `5308b9b978944e00704db47bf54abd879477fec9`, main base
`59a878ed00555e78f76fa9a4061e4b1348971f28`. Candidate executable SHA-256
`5f8257b9a9d8de4cd9852d05b9b14c21ccc868106ca455c4f7f63b40c09cafa0`.
Lockfile SHA-256 `2befcfff447e8e62db14845ddca9efc31a63e8e60615bee5eaae5eb6007c0a9d`.
Cala 0.37.0; SQLx 0.9.1; es-entity 0.24.0; job 0.21.0; obix 0.21.1 with the
recorded build-only patch. Rust 1.99.1, macOS aarch64, PostgreSQL 17.12.
The experiment is a separate dependency workspace; production still uses SQLx
0.8.6. No transaction spans those incompatible Rust types.

Raw artifacts live at `<repo>/.worktrees/cala-evidence/`. Every fault/measurement
uses a new `oxsum_cala_*` or `oxsum_baseline_cala_*` database. All are retained,
including failed development attempts. Original baseline databases/artifacts
were not modified. The only baseline DB used as a clone source is its closed
reported-profile seed. The historical baseline remains **26/38 completed,
one resource stop, eleven unexecuted**, not a complete capacity certificate.

## What actually executes

`engine.rs` creates one Business journal and three accounts per customer in
Cala shared tables: a credit-normal customer wallet and customer-attributed
Business funding/revenue accounts. Fixed versioned templates post funding,
pending reservation, reverse-pending plus actual settled consumption, and
source-bounded refunds. Every amount crosses as exact scale-zero Decimal from
an integer minor amount; no floating-point money. Cala's native velocity control
(DEBIT available at PENDING <= 0) is installed before funding and independently
rejects overspend even without the experiment's customer-row lock.

`flow.rs` owns exact-content idempotency, durable dispatch ownership, a supplier
checkpoint, once-only closure/refund and recovery. Cala posts and actual-entry
reads share one DbOp connection with operation, usage, receipt chain and local
outbox writes. The outbox pre-commit hook is a transaction participant; post-
commit notifications never decide whether money committed. Savepoint hooks are
rolled back/released through es-entity's supported API. Confirmation reads the
durable original operation and never calls the supplier again.

`protocol.rs` exposes the narrow synthetic-key whole/SSE fixture. It emits
content before closure but withholds final success until confirmation. The
scripted supplier records its acceptance independently, so loss after supplier
execution but before checkpoint can honestly recover at zero without claiming
that no external work happened. Test leases are 10 seconds (CLI) and 30 seconds
(HTTP), not production's longer evidence windows. Normal Cala jobs run; the
experiment recovery/local-outbox worker polls at 250 ms. Production webhook
signatures and external delivery are outside this fixture.

`proof.rs` is database-independent. It verifies retained-key Ed25519 signatures,
canonical receipt hash, Business/customer/journal/account/transaction binding,
per-layer conservation, integer charge arithmetic and complete supplied chain
extension. Exported streams were verified in separate processes with no database
URL. Zero-only receipts have no fake charge and no fictitious transaction ID;
real hold releases still reference actual entries. A source-linked refund receipt
proves its recorded effect; the bound against all earlier refunds is currently
checked by the runtime, not an independent complete-history refund verifier.

These are operator attestations of recorded accounting facts. They do not prove
upstream usage truth, client delivery, independent witnesses, globally complete
history or the old Merkle/anchored-day/statement proof claims. Full-chain prefix
verification is linear; it is not a logarithmic Merkle consistency proof. Opening
funding is real Cala accounting but not part of this receipt stream, so this
verifier is not an independent opening/final-balance or sealed-balance verifier.
The HTTP replay fixture returns the original operation/charge; exact replay of
the original completion body or SSE frame stream is not implemented.

## Upstream differences and maintenance

Cala accounting source is unmodified. Unmodified obix 0.21.1 failed release
compilation at Rust's 128-level layout recursion; Cala's release-lock 0.21.0
reproduced the same two failures. The retained vendor distribution of 0.21.1
adds only `#![recursion_limit = "256"]` and two explanatory comments in
`src/lib.rs`. Original per-file hashes, license, source and tests are retained.
No SQL/ordering/hook behavior changes. Revalidate/remove this patch on upstream
or compiler upgrades; no claim that all upstream tests were run. The experiment
was built on Rust 1.99.1; compatibility with the production workspace's Rust 1.98
MSRV was not separately tested. The isolated crate is not included in the
production workspace CI suite, so its local checks are the evidence here.

Other integration costs are real: reconcile production SQLx versions, decide an
explicit custom credits unit (the prototype uses ISO test code XTS), replace
schema-specific reads with scoped Cala repositories, and own the separate proof
protocol. Keeping the accounting dependency is not enough to preserve all
current commercial or evidence semantics.

## Correctness acceptance

| Requirement | Status | Evidence and limitation |
| --- | --- | --- |
| One accounting authority, same transaction | Passed for slice | Candidate links no doubleentry; DbOp writes Cala/operation/usage/evidence/outbox |
| 10/100/1000 funded customers, fixed objects | Passed | `matrix-final/seed-guard/run.log`; 1000 wallets and 10000 keys, fixed catalog |
| 100 balance, simultaneous 80 reservations | Passed | Native race without customer serialization accepts exactly one |
| 80 reserve, 30 charge, final 70/no hold | Passed | `frozen-suite.log`, exact integer assertions |
| Release, zero, bounded refund, replay/conflict | Passed for financial result | Suite; zero-held/free receipts; original charge/refund caps and same-key conflict; HTTP replay returns original operation/charge, not stored completion bytes |
| Different customers proceed independently | Passed for default mapping | Held customer row and native account probe; shared counterexample separately recorded |
| Rollback and pre-commit hook failure | Passed | Financial effects and Cala outbox events rolled back; original admission retained where expected |
| Savepoint release/rollback | Passed | No rolled-back posting/outbox; released scope committed |
| Actual SIGKILL at 8 boundaries | Passed | `faults-final/results.json`; real child termination and lease-respecting recovery |
| Actual lost COMMIT response | Passed | Wire proxy observes server COMMIT then cuts reply; original identity confirms one charge/attempt |
| Cut connection before COMMIT | Passed | No false closure, holds retained pending recovery; final success withheld |
| Whole/SSE success discipline | Passed for fixture | `http-final/results.json`, 8 cases, actual response bytes |
| Foreign customer/account/journal/mixed batch | Passed at adapter boundary | Scope tests; no production RLS/least-privilege certification |
| Pooled scope leakage | Passed for explicit predicates | Alternating scopes; no session-scoped tenant state; full production caller audit pending |
| Paid/zero independent verification and tampering | Passed for named receipt claims | 11 receipts; 4 exported streams verified offline; mutation/customer replacement refused |
| Promotions/credit/subscriptions/quota breadth | Mapping complete, implementation unverified | `design.md` gives per-module/per-capability retained/replaced responsibilities |
| Complete current proof surfaces | Mapping complete, implementation unverified | Merkle, witnesses, sale-log binding, day seals, complete reports/statements not ported |
| Whole uniform 5/20 and SSE uniform 5/20 candidate | Passed for slice; performance qualified | Four completed candidate oracles, 19,800 operations including warmup; SSE20 environment interference |
| SSE uniform 20 control | Resource stop / no completed oracle | 5.916 GiB effective PG exceeded fixed 5.8 GiB; `evidence/resource-stop.json` |
| 80%-hot 20/s pair | Unexecuted | Entire sequence stopped at resource guard; do not extrapolate uniform traffic |
| Full production performance parity | Unverified | Minimal real vertical slice differs from full control; no speedup/adoption claim |

Early development failures are retained: unsupported CEL Decimal `>` overload
(replaced by `!= 0` with integer nonnegative guards), layer spelling mismatch in
the initial verifier (canonicalized from actual Cala events), and release build
recursion. They are not silently discarded or counted as passing final cases.

## Lock structure observed

Holding an uncommitted posting on one customer leaves a different customer's
attributed-account posting free to complete. Changing the mapping to one shared
revenue account blocks it for the 300-ms observation window on an advisory lock.
Adding a synchronous Business revenue account set does the same. A separate
probe pauses after the first outbox pre-commit INSERT and successfully commits a
second customer's complete transaction before releasing the first. This rules
out a mandatory global outbox commit lock in that tested path. Shared funding
was not separately exercised; it needs its own production-load validation.
This result does not prove
no sequence/index/poller bottleneck at saturation. Any shared funding/revenue
or synchronous rollup must be measured, not introduced as a harmless refactor.

## Executed performance results and stop

The predeclared ten-run exploratory matrix ended with **seven completed runs,
one resource-protection stop and two unexecuted hot-customer runs**. This is a
new matrix, separate from the historical baseline's 26/38 result. The guard
stopped `04-control-sse-20-uniform` at 330.638 seconds: effective PostgreSQL
memory was 6,352,736,256 bytes (5.916 GiB), above the fixed 5.8-GiB ceiling.
The owned process group exited with SIGTERM (-15). There was no new OOM event;
VM available memory was still 4,002,549,760 bytes. All affected databases and
partial response logs were retained. The sequence did not continue to the hot
pair, and no threshold/population reduction was used to manufacture a pass.

All completed points have zero measured response errors and passing independent
financial/proof checks. The candidate's four completed runs cover 15,000 measured
requests plus 4,800 warmup operations; all 19,800 operations have one supplier
receipt, one matching usage record, two verified receipts, exactly 192 minor
charged and no pending balance. The three completed controls cover 9,000 measured
requests plus 3,600 warmup operations, with the original independent baseline
oracle passing. The interrupted control has 3,206 recorded completed measurement
responses but no completed full-run oracle; this is partial evidence only.

Latency is measured from submission to terminal response. SSE overhead below
subtracts the common scripted 5,000-ms supplier schedule, not a separately measured
engine-only time. Throughput includes draining the five-second streams. The
common SLO-goodput calculation requires completion <100 ms for whole, or
completion <5,100 ms and first content <300 ms for SSE. Raw client distributions,
schedule delays, maxima and pool observations are in `evidence/measurements.json`.

| Point | Engine | Completed measured | Throughput /s with drain | p50/p95/p99 overhead ms | SLO goodput /s | Status |
| --- | --- | ---: | ---: | --- | ---: | --- |
| Whole uniform 5/s | Control | 1,500 | 5.000 | 67.8 / 83.4 / 114.8 | 4.923 | Completed; environment interference |
| Whole uniform 5/s | Cala | 1,500 | 5.003 | 36.6 / 44.3 / 51.0 | 4.997 | Completed |
| Whole uniform 20/s | Control | 6,000 | 20.000 | 41.0 / 71.3 / 115.0 | 19.713 | Completed |
| Whole uniform 20/s | Cala | 6,000 | 20.002 | 16.0 / 20.3 / 31.0 | 19.993 | Completed |
| SSE uniform 5/s | Control | 1,500 | 4.920 | 71.1 / 94.1 / 152.8 | 4.820 | Completed; environment interference |
| SSE uniform 5/s | Cala | 1,500 | 4.920 | 39.2 / 51.1 / 60.1 | 4.993 | Completed |
| SSE uniform 20/s | Cala | 6,000 | 19.674 | 17.6 / 27.1 / 72.0 | 19.907 | Completed; environment interference |
| SSE uniform 20/s | Control | 3,206 partial | Not valid | Not a full-window result | Not valid | Resource stop; no final oracle |
| SSE 80%-hot 20/s | Both | 0 | Unverified | Unverified | Unverified | Not executed after stop |

The first three numerical pairs are within the frozen max(10%, 5 ms) p95/p99
non-regression tolerance, and completed candidate p95 overhead is below 100 ms.
These are **numerical observations, not formal adoption passes**. Missing full
product/proof parity, one repetition and environmental interference prevent that
conclusion. Neither saturation capacity nor superiority is established.
The candidate's higher offered-rate runs being faster is a warning against
attributing these single sequential windows solely to rate or engine behavior.
The original candidate duration ends when its last response arrives (whole may
end slightly before 300 seconds); this explains the small >offered throughput
rounding, not additional capacity.

## Resources, history and physical storage

The external three-second guard covers the whole PostgreSQL Docker container;
its memory is not an isolated per-database measurement. Application RSS is the
sampled macOS server process, excluding the generator. Connection counts include
observers and engine LISTEN/job connections; a configured request pool cap of 30
is not a guarantee of at most 30 total PostgreSQL sessions.

| Point/engine | Peak effective PG GiB | Peak server RSS MiB | Peak sampled DB sessions | Sampled lock waiters |
| --- | ---: | ---: | ---: | --- |
| Whole 5 control / Cala | 2.762 / 1.119 | 33.6 / 25.5 | 13 / 10 | None sampled / none sampled |
| Whole 20 control / Cala | 3.766 / 1.280 | 37.6 / 30.0 | 14 / 14 | None sampled / 1 WALWrite |
| SSE 5 control / Cala | 3.382 / 1.356 | 110.5 / 28.3 | 15 / 13 | 1 WALWrite / none sampled |
| SSE 20 Cala | 1.401 | 33.9 | 16 | 1 WALWrite |
| SSE 20 control, partial | 5.916 | 217.0 | 33 | None sampled before stop |

No completed database recorded a PostgreSQL deadlock. These are coarse sampled
wait observations, not lock-wait latency distributions. The candidate lacks
pool-acquisition tracing. The control's p95/p99 pool waits were 0.392/0.726 ms,
0.263/0.403 ms and 0.387/0.587 ms respectively for its three completed points
(see the raw summary for exact counts); no comparable candidate percentile is
claimed. A deterministic long-held lock probe, rather than three-second sampling,
provides the evidence for shared-account/synchronous-aggregate blocking.

The funded object census includes Cala, Jobs, evidence and fixture tables and
includes internal foreign-key triggers. Table partitions and partition indexes
are separate categories; partitions are also counted in the table/index totals.

| Funded customers | Schemas | Tables | Indexes | Triggers | Sequences | Table partitions | Partition indexes | Database bytes |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 | 1 | 54 | 98 | 153 | 2 | 2 | 4 | 10,229,427 |
| 10 | 1 | 54 | 98 | 153 | 2 | 2 | 4 | 10,950,323 |
| 100 | 1 | 54 | 98 | 153 | 2 | 2 | 4 | 13,186,739 |
| 1,000 | 1 | 54 | 98 | 153 | 2 | 2 | 4 | 31,987,379 |

All four candidate workload databases retain these fixed object counts. A
read-only late snapshot of the 1,000-customer production control seed counted
1,002 schemas, 11,161 tables, 26,392 indexes and 31,291 triggers. The two schemas
beyond customer families and the control's many commercial tables are part of
that real application footprint; this is not a claim that equal product semantics
fit in 54 candidate tables.

| Dataset | Operations including warmup | Candidate DB bytes, late snapshot | Control DB bytes, late snapshot |
| --- | ---: | ---: | ---: |
| Funded seed | 0 | 32,331,443 | 645,838,515 |
| Whole 5/s | 2,700 | 109,041,331 | 709,785,267 |
| Whole 20/s | 7,200 | 231,454,387 | 747,148,979 |
| SSE 5/s | 2,700 | 109,115,059 | 711,268,019 |
| SSE 20/s | 7,200 candidate; control incomplete | 231,487,155 | 698,439,347 (partial) |

These late snapshots differ from immediate end-of-workload sizes because
background/maintenance and observation time differ; both are preserved. The
candidate's smaller seed does **not** establish lower per-operation storage
cost. It writes balance history, velocity history, entry events, persistent
outbox and two customer receipts. For the first 2,700-operation candidate,
`cala_balance_history` alone occupied 19.3 MB, persistent outbox 17.1 MB,
entry events 10.8 MB, velocity history 10.6 MB and customer evidence 9.9 MB.
Retention, compaction and long-run growth need their own product-consistent design.

The normal Cala jobs ran, and final snapshots show both durable job cursors at
27,605 events for 2,700-operation databases and 63,605 for 7,200-operation
databases, equal to each database's maximum event sequence. Application outbox
pending and nonterminal operations are zero in every completed candidate.
The observed application outbox backlog is transient, not an async substitute
for successful response durability: the receipt/usage/outbox creation already
committed with each financial closure. Production external webhook delivery
semantics remain unimplemented.

## Environmental limits and interpretation

Independent guard traces found external Cargo/Rustc/nextest activity in the
whole-5 control, SSE-5 control, SSE-20 candidate and interrupted SSE-20 control.
The baseline runner independently marked its whole-5 and SSE-5 points
`load_system_limited=true` (one and 27 internal interference samples). External
sampling counts differ because cadence and phase coverage differ. The complete
Cala SSE-20 point also has seven external build samples; it is not clean evidence
of uncontended performance. No owned heavy build ran during this matrix.
The resource stop cannot be causally attributed to the control engine alone.

The matched SQL observer began about 100 seconds into the first control run;
its earlier observations are missing. Guard observations exist from every run's
start. The original observer queried `cala_subscriptions`, but these singleton/
joinable workers store their useful frontier in `job_execution_states` and
`cala_joinable_tips`; the final read-only snapshot supplies those frontiers.
A null subscription list during measurement was not proof that workers were off.

The comparison uses the full implemented minimum vertical chain, including
proof construction, event histories, durable outboxes and normal workers. It is
not bare Cala posting. Nevertheless, the production control also runs many
policies and stronger proof surfaces, has a separate HTTP mock hop and calculates
its ordinary hold (629 minor in this fixture versus candidate 1,024). These costs
and reserve semantics are not equalized. Full oxsum performance parity remains
**unverified**, and the mandatory hot-customer performance requirement is
**unexecuted due to the resource stop**. Neither is promoted to a pass.

## Full replacement work

Replace `Wallet`/`Tenants` bootstrap, schema selection, append and balance readers
with owned account mappings and Cala transactions; replace all direct
`ledger_<customer>` SQL in reconciliation, corrections, payment allocations,
statements and evidence exports. Retain authorization, sale terms, price binding,
quota/promotion allocation, subscription/accounting policy, provider checkpoint
and immutable recovery rules in oxsum. Remove doubleentry's runtime accounting
store only after every writer/reader is converted; never dual-write a charge.

Build/version the evidence subsystem and native/WASM/SDK contract together.
Retain the existing proof claims or explicitly approve precise product changes:
compact inclusion/consistency, trusted signed heads/witnesses, independent
price/sale binding, complete anchored periods, statement/evidence manifests,
sealed balances and source-linked correction histories. `design.md` records
which are implemented, design only or not covered. Test deployed roles, migrations,
backup/restore, outbox/job lifecycle, cold/hot growth and long-run behavior.
Historical test data and old proof bytes are not adoption blockers.

## Reproduction and evidence handling

The frozen build command and hashes are in `evidence/candidate-identity.json`.
`evidence/matrix-manifest.json` pins both executable sets and seed databases.
`source-audit.md` indexes the pinned transaction/hook/worker implementations.
`evidence/input-sources.json` identifies the documents actually inspected; the
shared-storage proposal remained a proposal. The task issue existed before
implementation, and all code lives in the requested worktree/branch.

The exact frozen source is distinct from the later documentation/evidence commit.
To reproduce its measurements, check out `5308b9b978944e00704db47bf54abd879477fec9`
in a new task worktree under `<repo>/.worktrees/`, preserving the shared Cargo
configuration. Do not change the existing task, baseline or control checkouts.
Use fresh names/output paths for every invocation; none of these commands drops
or overwrites a database. Stop other heavy builds before running a matrix.

```sh
# From the frozen task checkout; set these to new local artifact directories.
export CALA_EVIDENCE=/ABS/NEW_CALA_EVIDENCE
export CALA_BINARY=/ABS/FROZEN_ARTIFACTS/oxsum-cala-feasibility
export CALA_PYTHON=/ABS/CALA_VENV/bin/python
scripts/fmt-check.sh
SQLX_OFFLINE=true cargo clippy --manifest-path experiments/cala-feasibility/Cargo.toml --locked --all-targets -- -D warnings
SQLX_OFFLINE=true cargo build --release --locked --manifest-path experiments/cala-feasibility/Cargo.toml

docker exec oxsum-postgres-1 createdb -U postgres oxsum_cala_reproduce_unique
docker exec oxsum-postgres-1 createdb -U postgres oxsum_cala_fresh_catalog
docker exec oxsum-postgres-1 createdb -U postgres oxsum_cala_fresh_contention
CALA_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/oxsum_cala_reproduce_unique \
  SQLX_OFFLINE=true cargo nextest run --manifest-path experiments/cala-feasibility/Cargo.toml --locked --run-ignored all
# suite, catalog and contention each require their own fresh database.
CALA_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/oxsum_cala_fresh_catalog \
  "$CALA_BINARY" catalog
CALA_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/oxsum_cala_fresh_contention \
  "$CALA_BINARY" contention
"$CALA_PYTHON" experiments/cala-feasibility/faults.py \
  --binary "$CALA_BINARY" --output "$CALA_EVIDENCE/faults"
"$CALA_PYTHON" experiments/cala-feasibility/protocol_test.py \
  --binary "$CALA_BINARY" --output "$CALA_EVIDENCE/http"
"$CALA_PYTHON" experiments/cala-feasibility/run_matrix.py \
  --artifacts /ABS/FROZEN_ARTIFACTS --output "$CALA_EVIDENCE/matrix"
```

`run_matrix.py` also needs the retained sibling `baseline-evidence` control
artifacts/seed and `gateway-baseline/scripts/gateway-diagnostic.py`; it is not a
portable production benchmark. The locked Python requirements are beside the
scripts. A newly rebuilt executable must be hashed and given its own artifact
identity; never copy the old binary hash into a new build's manifest. The exact
retained binary can be rerun directly on this host.

The delivered post-processing helpers accept the completed matrix directory:
`observer.py --matrix PATH` records one transient observation every three seconds
while the matrix runs; `snapshot.py MATRIX NEW_JSON` collects read-only catalogs
and worker frontiers after it stops; `summarize.py MATRIX NEW_JSON` computes common
latency/resource summaries from raw records. The as-run observer source is kept
in `evidence/observer-as-run.py`; its original matrix path was fixed, and it began
after the first control had started. The later CLI wrapper does not retroactively
supply missing samples. Candidate pool-acquire latency was not instrumented;
sampled connections and lock waiters must not be described as that distribution.

Original raw results remain under `<repo>/.worktrees/cala-evidence/`, including
the failed attempts and all fixture databases. Curated results in `evidence/`
contain no baseline credential file or `.env`. Build/check logs reuse completed
checks because the frozen Rust code was not changed during measurement. The
nextest result is one orchestrating PostgreSQL test, not dozens of independently
reported test cases; its JSON gate log and fault fixtures describe the exercised
assertions. No whole-workspace or upstream full-test success is claimed.

The control and candidate also use different request generators (the frozen
Rust baseline runner and Python/aiohttp) and different diagnostic overhead.
The control logs detailed phases/pool acquisitions; candidate source has no
matching per-phase tracing. They share assignments, arrival rates, usage and
accounting oracle targets, but are not an engine-only controlled experiment.

The comparison is intentionally bounded to one Business and 1,000 funded
customers. No multi-Business permission certification, pool-acquire tracing for
the candidate, five-repeat confidence estimate, 80/s boundary, long endurance,
partition rollover/retention, production signing-key management or Linux
reference result is supplied. These are unverified, not implicit passes.
The upstream accounting implementation was not changed; the build patch alone
does not establish that future maintenance will be cheap. SQLx/Cala/es-entity/
obix/job upgrades must be tested as a dependency unit against the transaction,
fault and proof boundary before replacing a production engine.

The local evidence archive is `<repo>/.worktrees/cala-feasibility-evidence.tar.gz`
(45,763,868 bytes, 311 files). SHA-256:
`469524bfff21f71721dbb88a7555a5aece9a85d81d3fc18ab3c96c06faa909d3`.
Every archived file was read back and matched against `archive-manifest.json`;
`evidence/archive-identity.json` records that result. The archive includes the
frozen candidate binary and raw/partial measurements, not the Python virtual
environment or baseline credential contents. The original directories and
databases remain intact. The later report and small evidence subset live in Git.
