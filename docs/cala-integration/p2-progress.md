# Wallet and complete product conversion checkpoint

The aggregate candidate uses Cala as its sole monetary authority. Wallet keeps
its public facade; its posting, balances, reservations, actual-effect readers and
customer proof stream use shared tables. No live doubleentry writer or backend
selector remains. This is a nondeployable review candidate. Process-fault
evidence is recorded;
frozen structural/smoke/screening gates are blocked by PostgreSQL startup and
independent review remains open. See the [P4 report](p4-report.md).

Commercial payment, credit, promotion, plan, invoice, statement, refund, dispute
and correction workflows use the same hook-capable FinancialOp. External money
transfers keep durable source identities outside SQL, including the x402 dispatch
fence and confirmation recovery without resend. Zero monetary effects produce
explicit evidence events without fictional Cala transactions.

Proof consumers use the versioned EvidenceEvent, scoped origin, actual entries,
immutable facts and shared Merkle history. Period exports support full-prefix
recomputation and explicitly distinguish a trusted checkpoint. Native, WASM,
browser and packed SDK paths preserve the documented proof boundaries.

## Completed validation

Evidence root: `.worktrees/cala-evidence/integration-20261129`.

- One complete workspace run (`p4-workspace-complete.log`): 2,715 executed,
  2,632 passed, 83 failed, 6 skipped. The failed run is retained verbatim.
- Focused repairs (`p4-failed-suites-three.log`): 332 executed, 325 passed,
  seven failed. Final focused run (`p4-failed-suites-four.log`): 72/72 passed.
  Exact test-name reconciliation resolves all 83 original failures. This is
  combined evidence, not a claim that the original full invocation was green.
- Strict changed-crate Clippy: `p4-clippy-three.log` passed.
- Packed SDK with actual Cala bill, manifest and full-history fixtures:
  `p4-packed-sdk-two.log` passed outside the repository with network fetch disabled.
- Runtime-role, migration/startup refusal, pending-operation backup/restore,
  native/CEL/unit tests and prior affected frontend checks remain recorded in
  their retained logs. See the [validation inventory](validation-evidence.md)
  for exact source scopes,
  aggregate Rust 1.98 success, actual browser verification and CI limitations.

The historical phase notes are retained in
[p2-historical-checkpoints.md](p2-historical-checkpoints.md). They include failed
attempts and superseded implementation descriptions. No existing database or
experiment was deleted and no main merge or deployment occurred.
