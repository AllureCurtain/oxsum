# Independently scoped ledgers in shared PostgreSQL tables

Status: design candidate for #1264; no storage implementation or migration has
been approved or performed. Related prerequisites: #1261 (registry reuse),
#1262 (durable response confirmation), #1260 (retained baseline failure).

## Problem and decision boundary

The identity model is already shared rows: users, customer organizations,
memberships and API keys do not each get separate business tables. A personal
or team organization owns an independent accounting ledger. Its first wallet
open currently materializes 11 regular tables, 26 indexes and one view under
`ledger_<tenant>`. One thousand initialized customers therefore materialize
11,000 regular tables and 26,000 indexes.

The retained single-session read-only probe allocated about 220.8 MiB after
planning reads across 1,000 ledgers; a repeated pass was stable. This establishes
per-session metadata amplification, not the incident's exact RSS attribution
or an unbounded leak. Historical H0/D09 also opened and funded 1,000 wallets.
The new reported path additionally reopened wallets per closure, and it ran
normal workers in a different harness. Diagnose those differences first.

The candidate stores multiple independent logical ledgers in a fixed physical
table family. It does not combine customers into one journal, one append lock
or one Merkle tree. Do not start with one partition per customer. Partitioning
and sharding need measured evidence after a fixed shared-table prototype.

A finite cache-fixed diagnostic can establish a provisional local deployment
envelope. It cannot establish unlimited growth. If the 1,000-wallet target
still fails the declared envelope, this backend becomes a prerequisite for
that target. A shared-schema prototype must then be compared with the same
response/cache fixes, workload, binaries and resource instrumentation.

## Required engine scope

| Current constraint or object | Required shared representation |
| --- | --- |
| `ledger_meta.only_row` | Metadata row keyed by existing logical `ledger_id`; retain origin, next position and revision |
| `accounts.account_index`, unique path | Composite key `(ledger_id, account_index)` and unique `(ledger_id, path)` |
| `entries.entry_id`, log index and idempotency | All lookup and uniqueness domains include `ledger_id`; preserve existing IDs and dense order |
| `postings(entry_id, posting_index)` | Composite primary key and composite foreign keys to the same ledger's entry and account |
| posting dimensions | Ledger-scoped posting/axis key and posting foreign key |
| Merkle nodes | `(ledger_id, node_index)`; one root and tree size per ledger |
| periods and overlap exclusion | `(ledger_id, period_id)`; GiST exclusion uses ledger equality and date-range overlap |
| seals, genesis and chain position | Ledger-scoped period reference, hash/position uniqueness and one genesis per ledger |
| clearings and clearing postings | Ledger-scoped identities and foreign keys to accounts/postings |
| checkpoints | `(ledger_id, account_index, currency, layer)` and scoped projections |
| append serialization | Existing logical-ledger-derived advisory key; no global hot lock |

`PostgresStore` must bind a validated ledger scope on construction. Every
query method uses that bound scope. Database constraints prevent cross-ledger
references even if a caller passes a foreign identifier. RLS is not assumed;
if adopted later, its roles, owner bypass and connection/reset behavior need
separate explicit treatment. A caller-supplied optional SQL filter is not an
acceptable isolation boundary.

Changes remain engine-owned migrations under the vendored-engine rules:
mark each departure from upstream, record the decision, run all engine tests.
A new layout/version must fail closed for an old process, rather than silently
opening a partial schema or treating a shared table as a single ledger.

## Core and caller inventory

The engine migration is only one part. Direct physical-schema assumptions
occur in `wallet.rs`, `ledger_source.rs`, `usage_reports.rs`,
`usage_completeness.rs`, `financial_facts.rs`, `customer_readiness.rs`,
`customer_serving_readiness.rs`, `customer_credit.rs`, `request_corrections.rs`,
`nonplan_returns.rs`, `nonplan_chargebacks/{apply,evidence}.rs`,
`invoice_corrections/apply.rs`, `statement_payments/evidence.rs`,
`refunds/dispute_resolution.rs`, and
`evidence/{corrections,application_publication}.rs`.

Replace these with a layout-aware bound ledger interface before switching a
customer. Inventory production SQL separately from corruption/test fixtures;
require a repository search gate for remaining schema interpolation. Existing
usage, recovery, subscriptions, funding and operation projections remain in
`oxsum`, joined to ledger effects in the same PostgreSQL transaction. Proof and
export queries must use the same resolved layout for the entire snapshot.

## Migration and stale-writer fencing

A per-ledger mapping records layout, state and monotonically increasing
generation. Every supported writer, including workers and cached wallets,
must acquire/recheck this mapping in its financial transaction before the
ledger append. Cache entries bind a generation, never an eternal namespace.
Reader snapshots resolve a single generation/layout for their full operation.

A mapping check in new code cannot fence an old binary that never reads it.
Migration therefore requires a compatibility rollout first: all serving and
worker versions support the fence, old process credentials are revoked or old
processes are drained/terminated, and startup refuses unsupported layout
versions. Database privileges or triggers for old physical ledgers must block
unsupported writers, including owner/superuser bypass analysis. The current
single-superuser dev deployment is not an adequate production fence. Choose
and test the precise role/privilege mechanism before implementing migration.

For each ledger:

1. Mark draining under the same fence all writers use; stop new admissions and
   wait for active holds/operations and transactions to reach the defined safe
   boundary. Do not waive evidence merely to hurry migration.
2. Copy into the shared family while preserving IDs, canonical bytes, order,
   postings, log position, hashes, roots, periods, seals and clearing history.
3. Reconcile balances/holds, row cardinalities, idempotency, origin and tree/seal
   chains. Export and independently verify representative existing evidence
   and all migrated heads. Require deterministic equality, not approximate sums.
4. Atomically switch the binding and generation after verification; fail stale
   cached wallets and delayed workers. Retain the old layout read-only for the
   declared rollback window.
5. Reopen admission only after readers/writers resolve the new generation.

Before any new writes, rollback can restore the verified old binding under the
same drain/fence. After new writes, the old copy is stale: rollback requires a
verified reverse transfer/reconciliation under another drain, or forward
repair. Never switch back blindly and never dual-write money as fallback.
Backups and restore must include both mapping state and physical layouts.

## Prototype acceptance

- Two ledgers may have equal local account/log/Merkle/period indices and equal
  idempotency strings; neither affects the other. Malicious foreign ledger IDs
  are rejected at query and composite-constraint boundaries.
- Concurrent appends and retries preserve one outcome per ledger idempotency
  key, dense ordering and independent roots; one blocked ledger does not block
  another except genuine shared resource saturation.
- Reserve, settle, release, subscription draw and request/recovery state remain
  atomic under rollback, process loss, lost acknowledgement and recovery races.
- Existing proof bundles and newly exported proofs retain identity and verify
  before and after migration. Proof scope and privacy do not expand.
- A delayed old writer, cached wallet and background worker cannot write either
  physical copy after the binding switch. Failed copies and interrupted switch
  transactions recover to one authoritative layout.
- Measure fresh and warm sessions at 10, 100, 1,000 and a separately declared
  larger population. Report catalog count, backend memory, pool size, cold
  wallet-open cost, steady-state throughput/latency and migration duration.
  Physical table/index count should remain bounded with customer growth.

The implementation gate is a reviewed specification of all above invariants,
not the existence of this proposal. The original failed baseline remains
preserved and cannot be relabeled as a shared-store control.
