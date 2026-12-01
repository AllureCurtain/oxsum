# P1 validation and review boundary

Date: 2026-11-29. Baseline: `59a878ed00555e78f76fa9a4061e4b1348971f28`.
Dependency commit: `6b2eba5bdd67a72f439277bb4feb9d03e7d47fd0`.
Foundation code commit: `40c1d28dce827d101313c118e405741d64832d53`.
The following documentation-only commit does not change tested code.

This delivers the P1 foundation for #1271, not an accounting switch. Production
Wallet still uses doubleentry; P2/P3 must replace it and connect every consumer.
There is no runtime engine selector, dual writer, data conversion or deployment.
Full product correctness/proof acceptance, performance screening and release
certification remain unexecuted for the final candidate.

## Completed checks

| Check | Result |
| --- | --- |
| Pinned formatting; strict Clippy for core/server/verify/testkit, all targets | Passed; verifier rerun after its final wire/module changes |
| Rust 1.98.0, `cargo check -p oxsum-server --all-targets --locked` | Passed; MSRV unchanged |
| Rust 1.98.0, verifier WASM with `--features wasm --locked` | Passed after installing that toolchain's WASM std target |
| Rust 1.99.1 production dependency graph | Core/server build passed; one SQLx 0.9.1 graph |
| doubleentry with postgres/sqlite/serde/witness | 530 passed, 1 pre-existing skipped case; optional Iceberg feature not enabled |
| core/verify/server library tests | 446 passed, 0 skipped; database credentials explicitly supplied |
| Focused core integration: wallet, business, bundle/provider/customer upgrade, request corrections, settlement transaction | 49 passed; 744 tests outside the selected filter |
| doubleentry/core/verify/server doctests | 29 passed, 4 pre-existing ignored examples |
| Pure accounting evidence after final module changes | 4 passed: zero/settlement independent vectors, inclusion and tampering |
| P1 PostgreSQL foundation | 4 passed in fresh retained candidate databases; custom unit, exact integer boundaries, hooks/savepoints/outbox, scope/evidence/seal constraints |
| Vendored core-types including optional JSON schema | 5 passed, including parse/serde/CEL/schema/custom-unit checks |
| obix release reproduction | Unpatched: two depth-130 layout errors; recursion-limit patch: release build passed |
| OpenAPI contract/codegen and frontend build | Passed; generated types current; generated dist placeholder restored |

PostgreSQL tests exercise actual Cala entry events, balances and persistent
outbox payloads. Released savepoints retain hooks; rolled-back savepoints and
failed precommit hooks leave no posting, balance change or outbox event. Shared
evidence appends roll back their position and nodes. Foreign account linkage,
account ownership/normal-balance changes, stream rewinds, overlapping seals and
late writes fail. Identical replay remains valid after sealing.

The 1,031-byte settlement vector contains six entries across pending/settled
layers and two original pools of the same hold. References sort by kind, UUID
and optional purpose, allowing separate original allocations while rejecting
ambiguous duplicates. The 268-byte zero vector has no fabricated transaction.
These are record and inclusion checks; composed business artifact arithmetic,
complete history and browser execution are P2/P3 acceptance work.

## Reproduction and retained evidence

Run `python3 scripts/check-cala-foundation.py --help` for the isolated database
runner. It requires an explicitly supplied local database URL/environment file,
creates a unique `oxsum_cala_integration_p1_*` database and retains it and the log.
`python3 scripts/cala-evidence-vectors.py` independently regenerates both fixtures.
The PostgreSQL tests print/return without execution if their dedicated URL is
absent; such an invocation is not database validation.

Original and rerun logs, failed-build diagnoses, source SQL adaptation inventory,
issue bodies and candidate manifests are retained at:

`/Users/yao/dev/projects/oxsum/.worktrees/cala-evidence/integration-20261129`

`validation-20261129_131020/results.json` records MSRV, library, integration,
doctest and WASM commands/results. Final proof, Clippy, MSRV-WASM and retained
runner logs are separately named `p1-final-*` and `p1-retained-runner.log`.
`source-provenance.json` records exact retained design/experiment source hashes;
`vendor-diff.json` records the narrow deviation from upstream package hashes.
`sqlx-compatibility.json` preserves the original constructed-query audit input;
subsequent migration-fixture and optional SQLite compatibility edits are visible
in the dependency commit. Upstream vendor whitespace is retained byte-for-byte;
`git diff --check` is clean outside those unchanged upstream lines.

Two build issues were fixed, not waived: SQLx's production chrono/time feature
union needs package-local macro preferences; setting runtime DATABASE_URL must
not redirect macro checking to a legacy database. Cargo now defaults to the
pinned dependencies' offline query metadata. No old database was migrated to
satisfy a compiler query.

The complete workspace suite, two-process production fault matrix, restore/roles,
funded catalog growth, real-gateway smokes and 12-window screening belong to the
complete P2–P4 candidate and have not run here. Historical prototype/baseline
results remain unchanged and are not included in the pass counts above.
