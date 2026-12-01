# Historical P2/P3 implementation checkpoints

Superseded status snapshots retained for audit. Statements below describe their
original intermediate commits, not the current candidate. See `p2-progress.md`
and the acceptance report for current status.

# P2 implementation checkpoint

This is an intermediate, nondeployable checkpoint for #1272. Production Wallet
still uses the previous engine. This file records exercised adapter behavior;
it does not mark P2 or the integration program complete.

The adapter now installs immutable templates and native available controls,
validates the runtime/chart, reads authoritative Cala balances, and records
complete actual-entry effects and customer evidence on one `FinancialOp`.
Reservations retain original pool allocations; settlement releases those exact
allocations. The purchased-wallet request correction validates the original
charge, source hash, supported billing facts and cumulative correction bound.
Rejected operations poison their owner, so handling an error cannot commit
partial engine/evidence work.

Domain transaction owners and their borrowed helper graph now use the
hook-capable owner. Read-only SQL helpers still borrow `PgConnection`. This is
transaction plumbing, not evidence that customer lock ordering or the production
engine switch has completed. The temporary `domain_transaction` accessor exists
only for the old append path and its old-engine fixture. It must disappear with
that path. No engine-selection option or dual-write mode was added.

`EvidenceEvent` explicitly serializes the protocol, actual record and immutable
business facts. It cannot decode as a doubleentry entry. The scoped event reader
checks canonical bytes, facts, source identity, template digest, complete effect
membership and every actual Cala entry on the caller connection. Historical
heads, inclusion and consistency proofs read shared nodes on that connection.

Validation evidence is retained outside Git at
`.worktrees/cala-evidence/integration-20261129`:

- `oxsum_cala_integration_p2_20261129_062422_739b4c0e`: seven adapter tests
  actually executed against a newly created database, retained afterward. Includes
  native overspend without the application guard, independent customer progress,
  source/replay/invariant refusals, atomic facts and correction bounds, and
  inclusion/consistency checks over every prefix of a seven-event history.
- `p2-ops-clippy.log`: strict Clippy for core, verify and server, all targets.
- `p2-event-codegen.log`: OpenAPI contract checks and TypeScript generation.
- Pure verifier and WASM results are recorded separately; no skipped database
  test is counted as a database execution.

Required remaining P2 work includes production Wallet/gateway conversion,
customer guard ordering, scoped durable identities, new proof consumers, real
process/fault/recovery tests and production whole/SSE smokes. P3 must convert all
commercial/source/lifecycle consumers and remove the old runtime. P4 measurement
starts only after the complete correctness gate. Existing databases, experiments
and baseline claims remain unchanged; no merge or deployment occurred.
# P2/P3 work in progress

This branch is incomplete and nondeployable. No replacement-readiness or release
claim follows from the checks below. Existing databases and experiment records
remain retained. The accepted plan remains `final-plan.md`.

## Atomic commercial closure

Payment fulfillment now uses one FinancialOp for purchased funds, promotional
lots/expiry, plan activation/prepayment, repayment, fulfillment and durable outbox.
Manual receipts, redemption, incoming processor deposits, Solana credit and credit
notes similarly borrow the owner's operation. Caller-connection plan helpers never
open another pool connection while holding financial locks. Customer serialization
precedes subscription/source locks; authority guards retain their prior rank.

The x402 rail commits a durable, scoped dispatch claim before network work. Its
external result is retained before the atomic internal credit. A lost reply or
abandoned claim remains pending reconciliation and cannot authorize another
transfer. A definitive rail refusal can retry; a transport failure is unknown.
Confirmed transfers whose internal closure failed are recovered without calling
the rail. This is an external-side-effect fence, not financial compensation.

The process owns Cala/obix listeners and Jobs; customer facades share them. Runtime
startup validates an already-migrated layout. Test cases must budget the process's
listener connections separately from their deliberately constrained caller slots.
A single pool connection cannot host long-lived LISTEN plus ordinary work.

## Retained execution evidence

Evidence lives outside the source tree at
`../cala-evidence/integration-20261129/`. Tested snapshots were uncommitted; final
commit-level gates remain outstanding.

- `oxsum_cala_integration_p2_20261129_075357_97c62d49`: 16 passed.
- `oxsum_cala_integration_p2_20261129_081449_3900f392`: 1 passed, 19 failed
  because PostgreSQL rejected the new reserved column name `authorization`.
  Corrected to `authorization_json`; failed database retained.
- `oxsum_cala_integration_p2_20261129_081548_df07bafb`: 20 passed, including
  manual-receipt atomic rollback, external I/O without financial locks, unknown
  and abandoned dispatch fencing, and confirmed-payment recovery without resend.
- `oxsum_cala_integration_p3_20261129_081822_f22d8d2e`: all 21 existing
  payment-order and plan lifecycle tests passed.
- Wider commercial suites are being executed. Initial failures exposed Cala's
  capitalized `Settled`/`Pending` JSON spelling in a shared view whose consumers
  require lowercase, legacy fixture SQL, and listener budgets in a single-slot
  pool fixture. These are not accepted regressions; fixes and reruns are pending.

The latest compile before wider test execution covered both aggregate integration
binaries. Rustc reproduced its layout recursion-depth failure in the server test
binary at depth 130; the explicit recursion limit is 256, matching the production
server's necessary setting. No financial algorithm was patched for this.

## Remaining required acceptance

Complete commercial source/lock audit and test-fixture conversion; complete
proof/day/period/statement/export/native/WASM/browser/SDK parity; worker shutdown,
least-privilege and restore tests; two-process faults including real SIGKILL and
uncertain COMMIT; strict lint/fmt/codegen; one complete cross-crate suite; then the
bounded structural, short-smoke and screening measurements. No wider saturation,
repeated formal performance matrix or endurance run is authorized by this phase.
