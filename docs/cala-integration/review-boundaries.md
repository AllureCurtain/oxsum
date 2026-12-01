# Dependent review boundaries

Historical pre-merge review plan. The implementation chain has since merged;
see the [current program status](README.md). Intermediate snapshots and the
original execution restrictions below are retained as historical context.

This integration is delivered as the four approved dependent review units.
Every branch remains nondeployable until the aggregate P4 acceptance report and
independent review are complete. No intermediate source snapshot is a release.

- P1 (#1271): pinned dependencies/custom credit unit, atomic coordinator and
  canonical evidence foundation. Draft PR #1275 retains its independent checks.
- P2 (#1272): actual-entry Wallet adapter and reservation/settlement/source
  invariants. The existing Wallet facade moves to one FinancialOp. The complete
  chart/template manifest is needed so every facade method has a defined target.
- P3 (#1273): all domain transaction owners/readers, pure proof consumers,
  lifecycle, runtime roles, exports and restore tooling. It depends on P2; the
  facade change and its callers must be reviewed and built together. Intermediate
  review snapshots do not claim standalone compilation or deployment readiness.
- P4 (#1274): production-process faults, matched frozen control, exact accounting
  and full-prefix proof oracles, guarded smoke/screening and final evidence index.

The complete workspace invocation and focused repairs test the aggregate source,
not every intermediate commit. The final validation index identifies exact
artifact hashes and the source tested by each check. Predecessors are replayed
from the same current-main baseline in isolated worktrees; no branch is merged.
