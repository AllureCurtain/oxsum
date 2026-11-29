# Implementation conversation prompt

Prepared: 2026-11-29. Copy the text below into a new conversation attached to
`/Users/yao/dev/projects/oxsum`. It commissions implementation only when the user
sends it there. This file has not been dispatched to another conversation.

---

Implement oxsum's Cala integration according to the finalized design:

`/Users/yao/.codex/visualizations/2026/11/28/01a220f3-504d-72d2-80ee-ac458cb8efb5/oxsum-cala-final-plan.md`

The engine direction is settled: Cala is the only accounting writer, with shared
PostgreSQL tables. oxsum retains commercial policy, operation coordination,
payment adapters and complete customer-verifiable evidence. Keep double-entry
accounting, blockchain payment integration and the existing documented proof
scope. Do not reopen Cala versus doubleentry selection, build both backends,
or replace this task with another feasibility-only prototype.

The project has no real users. Use fresh isolated development/test databases;
preserve existing databases, worktrees and all baseline/experiment artifacts.
No production historical-data migration or old experimental proof-byte migration
is required. Read the full plan before changing code. If its files are missing,
locate the retained discussion/experiment sources; do not invent a replacement
contract from this shorter prompt.

Authorization and repository process:

- This prompt authorizes the implementation, isolated worktrees/branches,
  appropriate tests, and repository issues and draft PRs necessary to deliver
  this program. Reuse/update related issue context where appropriate; do not
  duplicate or close unrelated work.
- Follow the applicable AGENTS.md, TODO.md and docs/decisions.md. Preserve the
  user's existing edits and concurrent work. Sync latest main safely and start
  task worktrees under `.worktrees/`. Never commit directly on main.
- Deliver P1-P4 in the plan as dependent, minimal review units. New worktrees
  start from latest main and explicitly replay needed predecessor commits;
  identify dependencies in the PRs. Keep intermediate incomplete stages marked
  nondeployable. Continue through the complete program rather than stopping
  after the first dependency or wallet slice.
- Do not merge into main, deploy, reset/delete existing databases, purchase
  infrastructure, start other conversations, or message other chats/upstream.
  A ready branch/PR is the delivery, not permission to merge.
- Project documentation, comments and commits are English. Communicate progress
  and the final result to me in Chinese.

Read and reuse these existing inputs:

1. `.worktrees/cala-feasibility/docs/benchmarks/cala-feasibility/report.md` and
   `design.md`. Frozen experiment commit:
   `5308b9b978944e00704db47bf54abd879477fec9`. This is successful bounded core
   feasibility, not complete business/proof parity or a full-product speedup.
2. `.worktrees/shared-ledger-design/docs/shared-ledger-storage-design.md` for
   the complete raw-reader/shared-storage inventory. Its engine preference is
   superseded; do not implement that competing backend.
3. `.worktrees/gateway-baseline/docs/benchmarks/gateway-diagnosis-2026-11-28.md`
   and the discussion directory's `oxsum-baseline-v1.md`. Preserve historical
   incomplete results; do not restart their whole matrix.
4. Current core wallet/operation/payment/proof code, `docs/proofs.md`,
   `docs/transparency-log-v1.md`, `crates/server/openapi.yaml`, the verifier and
   SDK/browser consumers. The plan inspected main
   `59a878ed00555e78f76fa9a4061e4b1348971f28`; audit any later relevant changes.

Implementation requirements:

1. Pin Cala 0.37.0 and unify the production SQLx graph around the tested 0.9.1
   stack. Use a hook-capable `FinancialOp`/Cala DbOp for each financial boundary:
   one connection, one final COMMIT. Keep native pre-commit hooks and supported
   savepoint rollback behavior. A rollback callback after an uncertain COMMIT
   must never blindly compensate money. Validate MSRV and the recorded obix
   patch explicitly as the plan requires.
2. Add the explicit `OXSUM_CREDIT_MINOR` custom unit as a documented, tested
   narrow dependency extension. Keep integer minor units and exact scale-zero
   Decimal conversion. Do not ship the prototype's XTS fixture or label credits
   USD/BTC. Cover parsing, CEL, serialization, persistence, events and export.
3. Implement scoped shared account/effect/evidence records. One Business credits
   journal, distinct customer accounts, customer-attributed Business
   counterparties. Customer identity is the existing Organization, not each
   user/key. Follow the chosen explicit scoped-repository/constraint/role model;
   do not claim RLS isolation that is not implemented. No tenant search paths or
   per-customer database objects.
4. Convert all 14 account purposes and every financial writer/reader. Preserve
   promo/bonus/purchased/credit distinctions, entitlement/quota, grants/expiry,
   credit facilities, prepayment/recognition, invoices/statements, payments,
   refunds, disputes and corrections with exact source bounds. Build the
   method-to-template-to-test inventory. Do not stop at three wallet accounts.
5. Enforce both no overspend and no invented release. Each release must consume
   its actual original reservation once; check pending/settled balances and
   source identity under the shared customer financial guard. Native available
   limits alone do not establish the pending-reservation invariant. Convert
   transaction owners to the plan's consistent lock order and bounded pool usage.
6. Preserve committed admission before provider dispatch and confirmed financial
   closure before whole/SSE terminal success. Keep operations/usage/quota/holds/
   evidence in the same local transaction. Resolve uncertainty by original
   identity, never by repeating inference. Preserve production evidence windows,
   terminal immutability and payment-fulfillment recovery.
7. Implement the complete versioned customer evidence contract. Project actual
   Cala entries, not requested amounts; include funding and all financial effects.
   Shared customer-local Merkle storage, dense rollback-safe positions, period/day
   seals, complete reports/statements/manifests and immutable exports are required.
   Reuse valid pure cryptographic helpers; no second ledger. Evidence-only events
   have no fake monetary entries. Keep the offline verifier independent of Cala/
   SQLx and pass native/WASM/browser checks with retained trust and tamper cases.
8. Change OpenAPI first for wire changes, then migrate server, verifier, browser,
   SDK/examples and documentation together. Update repository architecture,
   decisions, product/proof specifications, development/environment examples and
   relevant install/restore runbooks. Keep TODO as an issue index.
9. Remove the active doubleentry accounting/PostgreSQL storage path after full
   conversion. No dual writes or production engine-selection fallback. Explicitly
   inventory any retained pure verification dependencies. Startup must refuse
   incompatible old layouts, and runtime roles must not create customer tables.

Validation and scope limits:

- Reuse valid completed evidence. Run focused tests while iterating and one
  complete cross-crate suite after integration fixes, plus required formatting,
  strict Clippy, contract/codegen, WASM and affected frontend checks. Follow the
  repository's special rules for modifications to vendored doubleentry. Use the
  existing aggregate integration binaries and shared Cargo target; serialize
  heavy builds/tests against other worktrees.
- Cover exact accounting/source invariants, two-process isolation and concurrent
  writers, actual process death, lost COMMIT replies, hook/savepoint failure,
  offline proof tampering/omission, closing-period races, least-privilege jobs and
  backup/restore. No unsupported feature may quietly disappear to make tests pass.
- After correctness, perform the plan's funded 10/100/1,000 catalog check, short
  real-gateway smoke and one primary screening pass: whole uniform/SSE uniform/
  SSE 80%-hot, both billing profiles, control and candidate; 12 windows with
  120-second warmup and 300-second measurement. The scheduled windows alone take
  84 minutes; report progress and keep resumable evidence.
- Freeze the control/candidate, exact workload, equivalent proof/policy work,
  resources and thresholds before measuring. Respect the documented guard; stop
  and retain evidence when it trips. A missing comparison stays incomplete.
  Fix diagnosed implementation regressions before re-running affected points.
- Do not automatically run five repetitions of all points, the broad saturation
  sweep or eight-hour endurance. Formal repeated performance acceptance is a
  later separately requested task. One screening pass is not a formal performance
  pass, full capacity certification or proof of speedup.

Final delivery:

- Reviewable dependent branches/draft PRs with issues and exact commit identities.
- Complete writer/reader/template/proof capability matrix and removed/retained
  code inventory; dependency/custom-unit/patch records.
- Reproducible correctness, fault, proof, restore and screening results, including
  completed/stopped/unexecuted cases and remaining limitations.
- Clear independent statuses for implementation, correctness/proof acceptance,
  initial performance screening and later release acceptance. A failed required
  correctness/proof gate means the replacement is not ready; do not call partial
  integration complete. An honest resource-blocked performance comparison is not
  a successful comparison and must be reported separately from completed code.
- State explicitly that nothing was merged into main or deployed.

Resolve ordinary implementation details autonomously within this design. Report
a concrete reproduction if a mandatory architecture requirement cannot be met;
do not hide it by weakening evidence, changing financial policy, dropping a feature
or reopening a generic two-engine comparison.
