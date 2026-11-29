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
