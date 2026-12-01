# Correctness and validation evidence inventory

Historical local evidence root:
`/Users/yao/dev/projects/oxsum/.worktrees/cala-evidence/integration-20261129`.
The owner deleted this archive, the baseline archive and their compressed copies
on 2026-12-01. Relative evidence paths and retention statements below describe
what existed when each entry was recorded; the raw files are no longer present
for independent replay. Committed tests and reports remain. New measurement
claims require new artifacts and executions.

The implementation is merged through #1275, #1277 and #1278. Main `be4327d0`
passed CI `46631721381` and Release image `46631721090`; the current development
follow-up does not run formal performance or release acceptance. This inventory
preserves earlier failures and coverage limits. Screening outcomes are recorded
separately in the [P4 delivery report](p4-report.md).

## Admission-projection equivalence and hot-window validation

The v9 repair replaces the per-admission evidence history scan with projection
counters maintained inside the posting commit itself (migration
`0150_key_admission_projection`, `crates/core/src/accounting/projection.rs`).
Correctness evidence for the replacement: the scan SQL survives only under
`#[cfg(test)]` as the oracle, and `projection_matches_scan_oracle` in
`crates/core/src/wallet/key_query_tests.rs` builds a mixed history — promo,
bonus, wallet and credit-line pool splits, full and partial settlements across
several booking dates, an unattributed hold, foreign-customer noise and
posting-less actors — then asserts every projection read equals the scan for
every budget window, with assertions proving the fixture exercises nonzero
spend and the settled-entry window filter. The first oracle run exposed a
latent NULL propagation in the scalar projection lookups (a posting-less
actor must read zero, and `NULL + settled` must never collapse to zero); the
shipped reads wrap every scalar half in an outer COALESCE and the oracle
covers the fresh-actor case. Round-trip batching (array inserts for evidence
effects, nodes and actual entries; merged identity probes; conflict-conditional
fact re-reads; one-query invariant balances) is validated by the same suite's
1093/1093 pass at `79214f7f` plus strict clippy and pinned formatting. The
member, team and batched window reads moved to the same projection; the
mandate read remains correlation-keyed scan by design and is documented as
the follow-up. Production-scale confirmation on the retained iteration
database: the hot actor's committed figure is 27,840 minor by both the scan
and the projection, open holds drain to zero, and the run's
pg_stat_statements capture contains no actor-facts scan among production
statements.

## Second prepared-query boundary

The retained v5 legacy hot point has exact financial/proof agreement but unequal
successful counts (4,701/6,000); it remains a failed comparison. Its reported hot
control completed 6,000/6,000 with an exact oracle. Remaining candidate points in
that manifest were not executed after the completed control boundary.
`hot-sse-closure/v5-KEY_*.json` retains read-only custom/generic plans and values.
The custom committed-spend plan scanned `key_events` 10,510 times even though
the facts scan ran once. The `v5-lateral-*` and `v6-KEY_*` diagnostic plans retain
equivalent event-correlated results, with one scan of the selected event set.
The regression now checks both boundaries under both prepared-plan modes.
These are query diagnostics, not new gateway acceptance or a relabeling of v5.
`hot-sse-closure/v6-checks/` records the passing query-plan regression and all
59 affected key, mandate, team, settlement, budget, funding-preview and seed
cases in new retained databases. Strict core all-target Clippy, pinned formatting
and all four screening-report tests passed. Earlier complete-workspace results
remain reusable for unchanged paths; this focused single-crate repair does not
retroactively change their source identities.

## Hot-SSE query regression and focused repair

`continuation-20261130/hot-sse-closure/` retains the failed hot-SSE diagnosis.
`profile-key-queries.py`, the original source snapshot and the `*-final.json`
files reproduce read-only original/fixed EXPLAIN and result equivalence against
the retained failed database. The first query-plan test failed because event-only
materialization could still rescan facts inside its own view. The final two-stage
fact/event boundary passes the scan-count regression. `core-focused.log` records
38 passing key/mandate/team/settlement cases and `budget-consumers.log` records
21 passing member-budget/funding-preview/seed cases. Original failures remain
failed evidence; the new production artifact and screening need their own source
identity. No prior CI or frozen workload is relabeled as execution of this fix.

## Continuation source and pending aggregate validation

The current P4 source is rebased onto P3 `b5d154f2`; its production runtime
is unchanged from `86f8f4b6`. Configured security audit,
strict changed-crate Clippy, formatting, both new rollback regressions, the
supplier-statement/cache HTTP tests and the 1,000-customer structural regression
passed. The old disconnected-backend rollback test was also executed against the
previous implementation and failed as expected. Database object counts at
10/100/1,000 customers were identical: 2 schemas, 734 relations, 132 non-internal
triggers, 6 partitions, 55 routines and 0 policies. These are an isolated unit-level
structural gate, not results of the still-unexecuted new frozen matrix.

Raw logs, the original failed CI/audit logs and statistics-recovery snapshots are
in `integration-20261129/continuation-20261130/`. The complete workspace invocation ran 2,735 tests (2,734 passed, one failed,
six skipped). The one failure selected a different Docker cluster from the
scratch database. The installer test now honors the lifecycle tests' explicit
container selection and its real backup/restore focused run passed; formatting
and strict server Clippy passed again. The original full run remains failed and
is not retroactively renamed as green. The machine reconciliation is
`resume-20261130/latest-workspace-failure-reconciliation.json` under that directory.

At aggregate source `efc23712`, the explicit named-database foundation contracts
passed 6/6 and adapter/commercial contracts passed 27/27. Their newly created
isolated databases and manifests are retained under `resume-20261130/`.
Rust 1.98 locked all-target workspace and verifier-WASM checks passed. The newly
compiled WASM passed 9/9 Node-hosted browser-adapter tests. The packed SDK passed
clean installation and genuine/tampered legacy and Cala verification outside the
repository with fetch disabled; the exact tested tarball is retained in
`resume-20261130/packed-sdk/`. OpenAPI codegen and all 16 contract checks passed
without generated-schema changes, and the guard tests passed 4/4. Commands,
durations and outcomes are in `resume-20261130/checks.json`. This is new native/
WASM/package evidence, not a newly executed graphical-browser or release-image
gate. Production feature inspection again found no doubleentry PostgreSQL or
SQLite writer. The five evidence-adapter, five retained-head adapter and three
description-capacity tests also passed.

The guardrail WASM test initially failed with a missing generated fixture, then
failed again with the actual current fixture because it used the legacy
`entry.description` field. `guardrail-fixture.log` records the passing real-server
producer; `guardrail-original-with-fixture.log` preserves that field-shape
reproduction. The test now requires `oxsum/accounting-evidence/v1`, reads and
mutates the committed `facts.description`, and accepts an external retained
fixture through `OXSUM_GUARDRAIL_FIXTURE`. The three corrected tests passed against
the new module, including all sixteen commitments and malformed/tampered cases.
`guardrail-accounting-wasm-fixed.json` binds the test and fixture hashes; the
fixture and `current-wasm/` remain outside the source tree. Together the browser
adapter/WASM checks cover 25 distinct cases. The failed invocations remain failed
in their original logs; only their diagnosed fixture/consumer failures are
reconciled by the later executions.

Exact-head CI is now green for P3 `b5d154f2` (run `46375379701`) and P4 `efc23712`
(run `46375446212`). Both executed all three integration shards and process-shared
suites. The recorded P3 conformance step executed successfully; P4's was
path-skipped. Terminal job snapshots are
`resume-20261130/pr-{1277,1278}-ci-after-candidate-freeze.json`. The later test/
documentation delivery keeps its own head/check identity. Historical results
below retain their own source identity and do not certify the new binaries.

## Workspace and targeted verification

| Check | Retained evidence relative to root | Result and scope |
| --- | --- | --- |
| Complete workspace, enabled legacy engine conformance | `p4-workspace-complete.log` | 2,715 executed: 2,632 passed, 83 failed, 6 skipped; one full invocation retained |
| Focused repairs | `oxsum_cala_integration_p3_20261129_124944_179fef3f/tests.log`, `oxsum_cala_integration_p3_20261129_125601_e7d2ec98/tests.log` | 332 executed/325 passed/7 failed, then 72/72 passed; exact-name reconciliation resolves all 83 original failures |
| Reconciliation machine record | `p4-workspace-failure-reconciliation.json` | Every original failed test maps to a later passing execution; no claim that the original workspace invocation was green |
| Strict changed-crate Clippy | `p4-payments-clippy.log`, `p4-post-rebase-clippy.log`, `p4-freeze-clippy.log` | Core/server all-target and final process-runner checks passed at their recorded source stages |
| Contract and generated consumers | `p4-codegen.log` | OpenAPI, generated TypeScript and SDK contracts passed |
| Packed offline SDK | `p4-packed-sdk-two.log`, `p4-packed-sdk/` | Actual Cala bill, manifest and complete funded-period fixtures verified from a package consumer outside the repository, with network fetch disabled |
| Frontend/WASM adapter | `p4-browser-wasm.log` | 19/19 checks passed |
| Real browser WASM | `browser-proof/result.json` and retained HTML/JS/WASM/fixture | Chromium 156; 8/8 checks passed, including omission/origin/balance/protocol/facts tampering |
| Actual frontend bundles | `p4-candidate-frontend.log`, `p4-control-frontend.log` | Both builds passed; final artifact identity records every generated asset hash |
| Foundation MSRV/native/WASM | `p1-msrv.log`, `p1-final-msrv-wasm-2.log`, `validation-20261129_131020/` | Rust 1.98 foundation graph checks, lib/doc and WASM results; the latter directory's MSRV log names the foundation checkout and is not mislabeled as final aggregate MSRV |
| Aggregate MSRV | `p4-aggregate-msrv-20261130.log` | Rust 1.98 locked all-target workspace check passed in 2m36s at `dfd9a4dd`; this is the aggregate checkout, separate from foundation MSRV |
| Readiness guard | `delivery-20261130/guard-tests.log`, `guard-tests.json` | 4/4 tests at `16271aa2`: unhealthy container, SQL refusal, unavailable readiness and unreadable resources never launch the workload |
| Production dependency reachability | `p4-production-doubleentry-features.txt`, `p4-production-sqlx-features.txt` | Unified SQLx 0.9.1; no production doubleentry PostgreSQL/SQLite writer |
| Source deletion gate | `p4-production-source-audit.txt` | No PostgresStore/LedgerStore; one production Cala posting call in the adapter; reviewed fixed schema/migration, compatibility names and negative-test matches |

The workspace run exercised aggregate core/server suites as well as enabled
vendored doubleentry tests. Six skipped selections remain skipped evidence.
The retained process-shared/generative, jobs and compose-specific results remain
part of the supporting logs, not an unexecuted claim inferred from compilation.

## Process and lifecycle acceptance

All process faults use new retained databases. The external three-second guard
keeps VM available memory at least 1.5 GiB, PostgreSQL effective memory below
5.8 GiB, free disk at least 8 GiB, no new OOM and at most one missed sample.
Production hold/evidence/retry policies are unchanged.

| Scenario | Evidence | Outcome |
| --- | --- | --- |
| SIGKILL before/after admission, dispatch, headers, checkpoint, posting/evidence, deferred COMMIT and settled response | `p4-process-cases.log`, cases under `p4-rehearsal-36b18da8/` | No partial financial closure or duplicate provider execution; interrupted live work recovered within the production policy window |
| Lost COMMIT reply, including failed confirmation reads | `process-lost_ack-*`, `process-lost_ack_unconfirmed-*`; `p4-lost-ack-rerun.log` | Durable identity resolves uncertainty without redispatch; targeted shared-proxy regressions 2/2 passed |
| 100 funds / two 80 holds in independent processes | `process-processes-e2b094/summary.json` | Exactly one accepted; charging 30 leaves 70 settled/available and zero pending |
| Foreign customer deliberately locked | Same process summary | Another process/customer commits reserve/settle while the first financial guard is held |
| Same request at two real server processes | Same process summary | One provider execution and one charge; raced replay is refused or returns its durable result |
| Two SSE requests plus separate maintenance process | `process-processes-e2b094/concurrent-maintenance.json` | Both succeed, pending zero, revoked key 401, expiring promo remains source-bound, credit limit 50, subscription rolls once and previous-month seal is recorded |
| Measurement observer equivalence | `process-processes-e2b094/summary.json`, `p4-concurrent-processes-three.log` | Direct read-only Cala snapshot observer equals Wallet reads for five mixed-state customers; no observer Jobs runtime during timed arrivals |
| Payment fulfillment death and replay | `process-payments-9a023a/summary.json` | Kill at evidence insertion rolls back partial funding; replay credits exactly 2,500,000 once |
| External refund caller death, unknown response and internal evidence death | Same payment summary, `p4-payment-processes.log` | One external POST; independent retry waits 60.1636 seconds, looks up original refund UUID, closes internally once; final available 1,000,000,000 and zero pending |
| Runtime role, incompatible startup and backup/restore | `p3-lifecycle-tests.log`, `p3-backup-operation-tests.log`, `p3-backup-restore-tests.log` and their referenced database directories | Non-owner DDL refusal; new-target restore preserves entries, balances, pending hold/operation and exact proof export; original DB unchanged |
| Source, native controls and transaction hooks | `accounting::{tests,adapter_tests,commercial_tests}` in workspace/focused logs | Native overspend without app lock; source-bound releases, rollback/savepoints/hooks, fractions/overflow, zero events and replay conflicts |

Process directories in this table are relative to `p4-rehearsal-36b18da8`.
The synthetic payment processor verifies durable recovery identities, not an
external rail certification. Process latency numbers include worker polling and
policy windows, not just SQL execution.

The maintenance fixture initially used an invalid plan quota/type and later
passed a month-end date to the month-start seal API. Compile/failed rehearsal
logs remain retained. Corrected fixture `process-processes-e2b094` passes and
also verifies the independent measurement snapshot reader. Production policy
was not changed to accommodate these fixture errors.

## CI and independent review

The P4 aggregate at `dfd9a4dda4eeed35b4dd28bcc4859c3eb5a367a2` has a
[successful CI run](https://github.com/AllureCurtain/oxsum/actions/runs/46274438737).
The retained `p4-ci-green-dfd9a4dd-jobs.json` records successful fmt, Clippy,
lib/doc tests, WASM, frontend, three integration shards, process-shared extras,
Solana end-to-end and the heavy-tier rollup. `p4-ci-extras-green.log` contains
the executed generative and shared-process tests.

That run's **doubleentry PostgreSQL conformance step was skipped by its path
filter**. The earlier local complete-workspace run executed legacy conformance;
that is supporting evidence, not exact-SHA release CI. Foundation and adapter
lib tests also return early without `OXSUM_CALA_TEST_DATABASE_URL` or
`OXSUM_CALA_ADAPTER_TEST_DATABASE_URL`. Ordinary green CI does not prove those
explicit-database checks ran. Their acceptance evidence is the retained local
runs with explicit isolated database URLs, including `p1-postgres-tests.log`,
`oxsum_cala_integration_p2_20261129_062422_739b4c0e/tests.log` and
`oxsum_cala_integration_p2_20261129_085012_6a91e326/tests.log`. The manifests and
logs retain their actual phase/source scopes.

P3 run `46274153123` at `4d7d11eb` initially had a cancelled shard 2/3 and a
failed rollup. The failed-job rerun subsequently **failed** at
`serving::a_cache_hit_records_cache_reuse_and_no_upstream_call`: the second
request lacked `x-oxsum-cache: hit`. That shard ran 796/897 tests: 795 passed,
one failed and 101 were not run after fail-fast. The earlier in-progress snapshot
remains retained; terminal jobs and logs are `delivery-20261130/p3-ci-first.json`
and `p3-ci-failed.log`.

`delivery-20261130/p3-cache-failure-diagnosis.json` records the reproduction
filter and source inspection: cache writes use a detached `tokio::spawn` after
settlement, but this test immediately sends its second request. The dedicated
cache suite already waits for the exact cache source receipt. This supports a
test timing race, but does not rule out an actual cache-store failure without
runtime reproduction. The exact final P4 head `5fdde643` subsequently passed CI
run `46337257806`, including all three workspace test shards; shard 2/3, which
contains the server integration suite, completed successfully. The P4 diff from
`4d7d11eb` changes no files under `crates/server/src` or
`crates/server/tests`, so this is a later pass of the same cache code and test.
The earlier failure therefore did not reproduce, but a single pass does not
remove the test's timing window. Classify it as an intermittent test failure:
before treating the P3 branch as merge-ready, make the fixture wait for this
request's exact `cached_responses.source_entry_id`, following the existing
`cached_source_within` pattern in `crates/server/tests/server/cache.rs`, then
rerun the test.
No production cache policy or assertion should be weakened. The failed P3 run
remains recorded separately from the 83 earlier failures that were reconciled.

PR #1278 had no submitted independent reviews in
`p4-review-before-delivery-20261130.json`. Subsequent delivery CI/review snapshots
live in `delivery-20261130/`; they retain their own exact source SHA. Neither a
required-check success nor a later documentation push retroactively certifies
the frozen `232499d1` binaries. A current recheck of PR #1278 at exact head
`5fdde643` is retained in `delivery-20261130/rechecked-ci-20261130.json`; run
`46337257806` completed successfully across its checks, including all three
workspace test shards and the heavy-tier job. This is a green PR CI result, not
the skipped engine-conformance or exact-artifact release certification.

## Dependent PR checks are not uniformly green

A read of all four draft PRs is retained in
`delivery-20261130/pr-{1275,1276,1277,1278}-status.json`. No PR has an independent
submitted review. The aggregate's earlier passing checks must not be attributed
to an intermediate branch.

| Draft PR / exact head | Observed CI | Meaning for delivery |
| --- | --- | --- |
| #1275 / `26cb9765` | CI `46228860831`: required WASM failed because the Docker build context lacked `/app/vendor/cala-ledger`; remaining fast/heavy jobs passed. Audit `46228860825` failed with two advisories | Foundation source remains a nondeployable review slice; this head is not all-green |
| #1276 / `4ac20e8f` | CI `46271162950`: WASM failed for the same vendor copy; Clippy/lib tests/test archive failed with incomplete conversion symbols/types, including `EventView` and `PeriodSeal`; shards/extras/Solana skipped | This intermediate slice is not independently buildable/merge-ready; complete conversion and build fixes exist in P3/P4, not retroactively in P2 |
| #1277 / `4d7d11eb` | Fast checks and cargo audit passed; rerun shard 2/3 and heavy rollup failed on the cache-hit case above | This exact P3 run remains failed. The later P4 run passed all shards with identical server source/test files; treat the cache test as intermittent and stabilize its async fixture before P3 is merge-ready |
| #1278 / `26040883` | CI `46433945127` passed all checks, including all three test shards and heavy-tier; this is the source SHA screened by the v8 candidate artifact | CI supports the screened source, but the initial hot-SSE screening failed and remains incomplete; exact-artifact release gates and independent review remain open |

Raw failed logs are `delivery-20261130/p1-ci-failed.log`, `p1-audit-failed.log`,
`p2-ci-failed.log` and `p3-ci-failed.log`. The P1 audit reported
`RUSTSEC-2026-0594` and `RUSTSEC-2026-0235`; P3's separate successful audit is
recorded in its PR snapshot, not inferred for the older P1 dependency graph.
No older branch was silently rebased or patched during this P4 continuation.
The dependency stack requires review and independently satisfied checks before
any merge; all four remain draft and no merge is authorized here.

## Evidence reuse and limitations

Earlier work was developed in the P2 checkout and transferred byte-for-byte to
P3/P4 before restoring the source worktree. `p3-transfer.json` and the retained
patches record that transfer. Some old manifests identify a then-dirty predecessor
checkout: their source is the transferred candidate, not merely the old branch
HEAD. Final optimized artifacts have separate exact SHA/hash identities.

The preliminary `artifacts-*-v1` directories are superseded and retained. Use the
frozen manifest's identities, never a mutable shared-target executable. Build the
production binary separately from examples/tests to avoid dev-feature unification.
Local macOS/Docker evidence is not exact-SHA Linux image certification, independent
review, five-repeat performance acceptance or endurance certification.
