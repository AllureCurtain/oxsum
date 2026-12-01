# Cala integration program

The user-approved final contract is [final-plan.md](final-plan.md), with its
[execution companion](implementation-contract.md). Direction is settled; this
is implementation work, not a renewed engine comparison.

| Review unit | Issue | State |
| --- | --- | --- |
| Dependency, unit, transactions, shared schema and evidence contract | #1271 | Foundation delivered; nondeployable |
| Real wallet/gateway and actual-effect evidence | #1272 | Pending predecessor |
| Complete product, proof and lifecycle conversion | #1273 | Pending predecessor |
| Complete candidate acceptance and bounded screening | #1274 | Pending predecessor |

Current P1 code deliberately does not select between accounting backends or
switch the existing Wallet. Its scoped adapter and proof store are tested in a
fresh isolated candidate database. P1 dead-code allowances are temporary until
P2/P3 wire the consumers; they must be removed before final acceptance.

- [P1 validation](p1-validation.md): code commits, checks, retained evidence and remaining gates.
- [Conversion inventory](conversion-inventory.md): current symbols, caller and
  test locations; pending conversion is explicit.
- [Template and lock contracts](template-lock-contracts.md): all wallet families,
  preserved preconditions/effects and transaction ordering.
- [Evidence encoding](evidence-v1.md): exact tags/fields and independent vectors.
- [Vendor patches](../../vendor/README.md): upstream provenance and removal rules.

No main merge, deployment, existing database reset or experiment deletion is
part of this program. New candidate databases use `oxsum_cala_integration_*`.
PostgreSQL foundation tests only accept that prefix and retain their database.
Use `OXSUM_CALA_TEST_DATABASE_URL` to run them explicitly; absence is a skipped
execution, never PostgreSQL acceptance evidence. Full correctness, complete
product proof parity, screening and release certification have separate gates.
