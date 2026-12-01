# Cala integration program

The user-approved final contract is [final-plan.md](final-plan.md), with its
[execution companion](implementation-contract.md). Direction is settled; this
is implementation work, not a renewed engine comparison.

Updated 2026-12-01. The integration is merged into `main`. This is a development
checkpoint; formal performance and release acceptance are later work, outside
the current code-correction follow-up.

| Review unit | Issue | State |
| --- | --- | --- |
| Dependency, unit, transactions, shared schema and evidence contract | #1271 | Merged through #1275 |
| Real wallet/gateway and actual-effect evidence | #1272 | Included in the merged product implementation |
| Complete product, proof and lifecycle conversion | #1273 | Merged through #1277 |
| Complete candidate acceptance and bounded screening | #1274 | Merged through #1278; timing comparisons remain noise-limited |

The implementation routes monetary writes and balances through Cala, while
shared oxsum evidence records actual effects in the same commit. Customer
provisioning inserts shared rows and performs no DDL. The regression tests
`runtime_role_provisions_posts_reads_and_jobs_without_ddl` and
`one_thousand_customer_wallets_share_database_objects` exercise that boundary,
including wallet initialization and funding at 10, 100 and 1,000 customers.
Registration alone does not exercise first-use accounting provisioning.

Main `be4327d0` passed CI run `46631721381`, including all four shards and
engine conformance, and Release image run `46631721090`. These are development
validation results; they do not replace the separate release-candidate or
external certification gates. Current implementation and recorded measurements
are indexed in [the conversion checkpoint](p2-progress.md),
[validation inventory](validation-evidence.md) and [P4 report](p4-report.md).
Intermediate P1 snapshots remain nondeployable historical slices.

- [P1 validation](p1-validation.md): code commits, checks, retained evidence and remaining gates.
- [Conversion inventory](conversion-inventory.md): current symbols, caller and
  test locations, replacement paths and deliberate legacy retention.
- [Template and lock contracts](template-lock-contracts.md): all wallet families,
  preserved preconditions/effects and transaction ordering.
- [Proof capability map](proof-capabilities.md): producer, verifier, tamper coverage and claim boundaries.
- [Validation evidence](validation-evidence.md): original failures, focused repairs, process/proof/restore evidence and CI scope.
- [P4 delivery report](p4-report.md): historical artifact identities, per-case screening outcomes and measurement limits.
- [Evidence encoding](evidence-v1.md): exact tags/fields and independent vectors.
- [Vendor patches](../../vendor/README.md): upstream provenance and removal rules.

The original plans and review boundaries describe the pre-merge execution
contract. The implementation PRs were subsequently merged. On 2026-12-01 the
owner also chose to delete the local `cala-evidence`, `baseline-evidence` and
three compressed archive files. Paths into those archives are historical
references, not available downloadable evidence. Committed source, tests and
reports remain; reproducing the measurements requires newly built, identified
artifacts and new isolated data. No live deployment or existing-data conversion
is claimed.

New candidate databases use `oxsum_cala_integration_*`. PostgreSQL foundation
tests only accept that prefix and retain their database. Use
`OXSUM_CALA_TEST_DATABASE_URL` to run them explicitly; absence is a skipped
execution. Implementation, correctness, screening and release certification
retain separate verdicts.
