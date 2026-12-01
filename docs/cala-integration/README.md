# Cala integration program

The user-approved final contract is [final-plan.md](final-plan.md), with its
[execution companion](implementation-contract.md). Direction is settled; this
is implementation work, not a renewed engine comparison.

| Review unit | Issue | State |
| --- | --- | --- |
| Dependency, unit, transactions, shared schema and evidence contract | #1271 | Foundation delivered; nondeployable |
| Real wallet/gateway and actual-effect evidence | #1272 | Wallet/gateway converted; local process evidence recorded |
| Complete product, proof and lifecycle conversion | #1273 | Product/proof/lifecycle converted; audit and evidence indexed |
| Complete candidate acceptance and bounded screening | #1274 | Review delivery recorded; frozen structural/smoke/screening blocked by PostgreSQL startup |

The aggregate candidate routes monetary writes and balances through Cala, while
shared oxsum evidence records actual effects in the same commit. Intermediate
P1 history remains explicitly nondeployable. Current implementation and evidence
are tracked in [the conversion checkpoint](p2-progress.md),
[validation inventory](validation-evidence.md) and [P4 report](p4-report.md).
The P4 report distinguishes frozen binaries, tested review SHA, CI skips and
all stopped/unexecuted windows. Final acceptance and release remain open.

- [P1 validation](p1-validation.md): code commits, checks, retained evidence and remaining gates.
- [Conversion inventory](conversion-inventory.md): current symbols, caller and
  test locations, replacement paths and deliberate legacy retention.
- [Template and lock contracts](template-lock-contracts.md): all wallet families,
  preserved preconditions/effects and transaction ordering.
- [Proof capability map](proof-capabilities.md): producer, verifier, tamper coverage and claim boundaries.
- [Validation evidence](validation-evidence.md): original failures, focused repairs, process/proof/restore evidence and CI scope.
- [P4 delivery report](p4-report.md): exact artifact hashes, blocked screening, per-case status and safe continuation.
- [Evidence encoding](evidence-v1.md): exact tags/fields and independent vectors.
- [Vendor patches](../../vendor/README.md): upstream provenance and removal rules.

No main merge, deployment, existing database reset or experiment deletion is
part of this program. New candidate databases use `oxsum_cala_integration_*`.
PostgreSQL foundation tests only accept that prefix and retain their database.
Use `OXSUM_CALA_TEST_DATABASE_URL` to run them explicitly; absence is a skipped
execution, never PostgreSQL acceptance evidence. Full correctness, complete
product proof parity, screening and release certification have separate gates.
