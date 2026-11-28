# Deterministic gateway persistence failures

Main before fixes: ee1750d58adfdd41a6ed03afc268fa460d6dfb69.
Cache fix: 9f743109 (PR #1263). Durable-success fix: 55a82a6c (PR #1265).

The four assertions in before-durable-success.txt intentionally failed on
unchanged production behavior: whole HTTP 200 after evidence/closure failure,
SSE DONE after closure failure, and finish_reason before evidence failure.
These are failing desired invariants, not expected-failure product passes.
Every fixture used an isolated disposable test database; no shared server was
restarted or killed. The patch records the exact initial test fixture.

Subsequent durable-server-tests.txt executes 816 cases: 815 passed, one retained
old guardrail assertion expected HTTP 200. The contract now requires 503; its
corrected focused rerun is durable-guardrail-recheck.txt. Production code was
unchanged between those runs. Five opt-in tests were skipped. All 75 library
tests passed; two terminal parser cases were rechecked after lint cleanup.
The first Clippy log records a test-only collapsible-if lint and the fixed log
records success. Contract tests and generated types are in durable-contract.txt.

The lost-ack tests use a loopback PostgreSQL wire proxy. It observes the actual
COMMIT completion for the closure transaction and drops that acknowledgement.
The gateway confirms the same durable operation; whole and SSE tests verify
one provider call and one exact 18-minor outcome. Zero charge, pending, replay,
client cancellation, legacy rollback and strict stream faults are also covered.

The diagnostic-comparison.json and per-run subdirectories record bounded
1,000-wallet diagnostics in the new Docker environment. They are not formal
matrix repetitions. Raw safety/request/phase traces and financial per-account
checks stay under .worktrees/baseline-evidence with the retained databases.

Each diagnostic `raw-inventory.json` hashes every retained run file, including
per-customer/per-operation financial evidence and safety traces. Curated
preflight files omit the unrelated host process listing; the unmodified local
original remains covered by its raw digest. The configured pool is a ceiling,
while result.json records actual observed run-database client sessions,
including the separately pooled audit connections.


The combined-validation directory retains full-workspace and process-shared
results plus pinned formatting/Clippy/build identity. The combined retry at
20/s passed all 4,000 requests after an earlier attempt stopped before requests
at its predeclared disk floor. Both attempts remain in the inventory.
The diagnosis report distinguishes the user-authorized current-agent review
from an independent review; it makes no independent-review claim.


Final continuation (2026-11-29): `control-report/report.md` lists 26 complete
points and the interrupted legacy 80/s point. `control-matrix/guard-result.json`
records the memory stop; `control-stopped-recovery/` records the separate clone
recovery and final read-only audit. The source stopped DB and original incident
DB remain unchanged. The original three points are not reused in the new matrix.

`control-stopped-recovery/audit-method.json` explains export/parser and owner-field
corrections in the audit helper. `financial-audit.json` is the final checked
result; prior helper attempts stay in the raw inventory and are not product
failures. The audit checks actual per-entry wallet/income postings, entry IDs,
operation/usage/ledger ownership, all-customer balances, zero reservations and
exact 192-minor charges for recorded completed replies. Recovery cannot turn the
resource-stopped point into a clean performance pass.


`control-bundle.json` identifies the separate portable reviewed-control archive.
Its 1,210 packaged files were all verified against the embedded inventory. Raw
process inventories remain local and hashed; the packaged copies omit unrelated
processes, `.env` and synthetic credential files. The audit helper is archived
at the bundle root; the copy here records its source, not an executable path
relative to this curated subdirectory.
