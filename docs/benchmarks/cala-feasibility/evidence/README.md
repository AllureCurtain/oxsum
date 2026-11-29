# Evidence index

This directory is the small reviewable evidence set for issue #1269. Full raw
artifacts and retained databases are indexed in the report. No production
accounting engine has been changed, and no main merge is part of this work.

| File | Evidence |
| --- | --- |
| `candidate-identity.json` | Exact measured Rust source, binary hash, toolchain, dependency/lockfile pins |
| `matrix-manifest.json` | Candidate/control executable identities, source seeds and local-host scope |
| `driver-identities.json` | Hashes of measured drivers, baseline guard and as-run observer |
| `input-sources.json` | Exact repository/discussion/baseline/design documents inspected |
| `initial-repository.json` | Main/task identity and original 26/38 baseline status |
| `catalog.ndjson` | Actual funded 0/10/100/1000 population and object/storage census |
| `frozen-suite.ndjson` | Frozen-release correctness gates, native race, savepoints and hooks |
| `faults.json` | Real SIGKILL/rollback/COMMIT proxy cases and durable snapshots |
| `http.json` | Whole/SSE terminal response checks, including lost acknowledged COMMIT |
| `contention.ndjson` | Attributed/shared/synchronous aggregate and pre-commit outbox probes |
| `exported-proofs/`, `offline-verification.json` | Example paid/zero/refund streams and separate-process verifier invocations |
| `nextest.log`, `clippy.log`, `oxsum-cala-build-freeze.log` | Completed narrow build/check evidence; no upstream full-suite claim |
| `observer-as-run.py` | Exact original observer source; fixed local path, started after first control began |
| `control-production-instrumentation.diff` | Difference reviewed before using the frozen production control |
| `first-template-failure.log`, `first-verifier-failure.log` | Preserved early integration failures |

`exported-proofs/manifest.json` is untrusted transport metadata. The verifier's
customer, public key and retained head must come from an independently trusted
pin; the included fixture seed/key are public testing material. These receipts
establish only the claims documented in the report, not full existing proof
parity. An offline invocation without `CALA_DATABASE_URL` verifies the receipt
payload/signature; the executable still contains database code for other
commands and is not a separately hardened verifier distribution.

The measurement source is frozen at `5308b9b978944e00704db47bf54abd879477fec9`.
Later commits add reporting helpers/documentation and do not replace its results.

The standalone suite's database is `oxsum_cala_frozen_suite_20261129`; the focused
nextest database is `oxsum_cala_nextest_final_20261129`. The contention probe uses
`oxsum_cala_release_locks_20261129_a`; its covered code is unchanged by the later
admission-lease fix. Fault and HTTP database names are recorded per case in their
JSON results. All are retained, including earlier failed development databases.

| Final measurement file | Evidence |
| --- | --- |
| `measurements.json` | Recomputed common metrics; 7 completed, 1 stopped, 2 unexecuted; partial windows labelled |
| `matrix-results.json` | Original sequential driver's results, including stop exception |
| `oracle-summary.json` | Compact independent oracle results for completed points; stopped point has no pass |
| `final-snapshot.json` | Read-only final catalogs, storage, job state/cursors and zero completed-candidate backlogs |
| `resource-stop.json`, `resource-stop-driver.log` | Exact frozen guard stop and preserved sequence termination |

The first `cala-evidence/final-summary.json` outside the repository was an initial
post-processing output; `final-summary-reviewed.json` corrects its completed-run
count and prevents an interrupted window from being represented as a full-window
error rate. Both remain retained. No workload or recorded response was changed.

The checked-in control diff is a display copy with trailing whitespace stripped
from blank context lines. The byte-exact original is retained in the raw directory
and archive; use that original if applying the patch.
