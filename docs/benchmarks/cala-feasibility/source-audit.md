# Pinned source audit

Read together with `design.md`, `report.md` and the executed evidence. These are
source-level observations, not replacements for the runtime acceptance matrix.
The isolated `Cargo.lock` supplies each registry checksum. Cala 0.37.0 maps to
release commit `7b7c0851f4a42572541564453f55a1d54072a216`; this report does not
substitute a later upstream main for the tested release.

| Source in pinned distribution | Observation | Consequence for oxsum |
| --- | --- | --- |
| `cala-ledger-0.37.0/src/ledger/mod.rs`, `begin_operation`, `post_transaction_in_op` | Posting accepts a caller-owned `es_entity::AtomicOperation` and does not commit that operation | Use one DbOp for accounting and business/evidence writes |
| `cala-ledger-0.37.0` migrations and account/journal repositories | Shared named relations store UUID account and journal rows | Customers need scoped account mappings, not a journal/schema per customer; census checks actual objects |
| `cala-ledger-0.37.0/src/velocity/balance/repo.rs` | Velocity balances are locked using currency, journal, account, control, limit and window identity | Attach the available-funds control before funding; native race verifies it, independently of the oxsum customer lock |
| Cala balance/posting/account-set repositories | Shared counterparty and synchronous ancestor updates participate in locking | Attribute Business counterparties or deliberately design rollups; deterministic probes demonstrate contention |
| `es-entity-0.24.0/src/operation/mod.rs`, `DbOp::commit` | Pre-commit hooks execute before SQL commit; post-commit callbacks execute after success | Durable state belongs inside the transaction; a callback is not confirmation after an ambiguous commit |
| `es-entity-0.24.0/src/operation/savepoint.rs` | Savepoint operations retain/merge/discard their hook buffers along with SQL scope | Use the supported savepoint API; raw SQL savepoints alone would not provide this lifecycle |
| `obix-0.21.1/src/out/persist_events_hook.rs` | Persistent event insertion is in pre-commit; cache/notifier work follows commit, with gap handling for abandoned sequence allocations | Event sequence gaps are not missing money; verify persisted identities, not callback delivery |
| `obix-0.21.1/src/out/post_persist_hook.rs` | Persistent post-persist callbacks still run inside the source transaction | A failing callback must abort the enclosing transaction; hook failure is an executed gate |
| `cala-ledger-0.37.0/src/ledger/mod.rs`, `ec_rollup.rs`, `calculation_rollup/mod.rs` | Ledger initialization registers normal balance/calculation workers with Jobs | Start Jobs during the fixture and inspect durable consumption frontiers after workload completion |
| `job-0.21.0/src/poller/recovery.rs` | Keep-alive updates use one quarter of the configured lost-job interval; default is 300 seconds | A heartbeat age below roughly 75 seconds is not itself a stalled job; report state/frontier rather than inferring failure from age |
| Cala currency type | Uses predefined currency parsing | XTS is a declared test-unit convention here; production custom credits remain a design/integration gate |

The source does not supply oxsum authorization, immutable sale terms,
customer-specific proof semantics, or a complete current-product verifier.
Those remain explicitly mapped oxsum responsibilities. Registry source is in
Cargo's normal cache; the only maintained source copy in this experiment is
obix under `experiments/cala-feasibility/vendor/obix`, with its original hashes
and the documented recursion-limit patch.
