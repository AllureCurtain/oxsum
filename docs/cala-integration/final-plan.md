# oxsum Cala integration: final design and delivery contract

Date: 2026-11-29 (Asia/Shanghai). Design baseline: oxsum
`59a878ed00555e78f76fa9a4061e4b1348971f28`.

Status: final design prepared at the user's request. Cala is the single design
direction; implementation will be commissioned in a separate conversation and
isolated branch. This document does not claim implementation, acceptance,
deployment, database conversion or authorization to merge into main.

This document supersedes earlier engine-choice discussion. The
[implementation prompt](oxsum-cala-implementation-prompt.md) is its execution
companion; the [earlier recommendation](oxsum-ledger-recommended-direction.md)
records the rationale. There is no parallel shared-doubleentry implementation.

## 1. Decisions and scope

Use Cala as an embedded Rust accounting library in the existing single-binary,
PostgreSQL deployment. Cala is the only posting/balance authority. oxsum owns
customer authority, commercial policy, durable operations, payment fulfillment
and customer evidence. Preserve double-entry accounting, blockchain payment
integration and every currently documented proof capability.

Shared physical tables are mandatory. A customer is the existing personal/team
Organization; a user or API key is an actor, not a new ledger. A new customer
adds account, ownership and proof-stream rows, never a schema, table, index,
sequence, trigger, policy or partition family.

The implementation covers every current financial writer, reader and proof
consumer. It does not redesign prices, entitlement policy or payment custody.
Agentgateway and Rig are separate later changes. Use a fresh isolated candidate
database: there are no real users. Preserve current databases and experimental
artifacts; do not build a production historical-data migration or silently reset
an existing deployment as part of this task.

### Fixed responsibility boundary

| Owner | Owns | Must not become |
| --- | --- | --- |
| Cala | Accounts, posting templates, journal transactions/entries, balance/history and native controls | The customer permission system or provider executor |
| oxsum accounting adapter | Scoped bindings, permitted templates, atomic posting/reads, idempotency, source and reservation validation | Another database ledger or independent balance calculator used for spending |
| oxsum domain | Terms, pricing, grants, plans, quota, credit, corrections, operation lifecycle and payment recovery | A caller of arbitrary client-selected Cala accounts/templates |
| oxsum evidence | Canonical records of actual effects, per-customer Merkle history, seals, manifests, signed heads and verification | A second monetary writer or an asynchronously repaired gap in financial closure |

The concrete module boundary is `crates/core/src/accounting/` for Cala and its
transaction/scoping adapters, and `crates/core/src/financial_evidence/` for the
shared proof store. Keep the existing `Wallet` facade while converting its
implementation so domain consumers have a controlled migration. Pure wire
types, canonical encoding and checks live in `crates/verify`. These are modules
inside the existing application, not new services or a generic plugin platform.

## 2. Dependency and credits-unit contract

### One transaction-capable dependency graph

Start from the experimentally tested Cala 0.37.0 release and SQLx 0.9.1. Pin the
direct Cala dependency, lockfile and any patched package revisions. Upgrade the
production SQLx graph to this compatible stack; do not maintain a SQLx 0.8/0.9
bridge across financial effects. Non-financial SQL also uses the unified version.
Review feature changes explicitly, including TLS, time, chrono, decimal and UUID.

Use the known Rust 1.99.1 experiment toolchain for reproducibility, and test the
repository's declared Rust 1.98 MSRV in the dependency phase. Do not claim MSRV
support from the newer build. If a necessary pinned dependency cannot support
1.98, record the smallest demonstrated required MSRV increase in the repository
decision and manifests; do not silently change it or weaken the transaction
design. This is dependency maintenance, not renewed engine selection.

Retain the experiment's obix 0.21.1 recursion-limit patch only if the pinned build
still needs it. Keep upstream provenance, license and the narrow diff, with a
revalidation/removal condition. The final production feature graph must not
enable doubleentry's PostgreSQL writer. Its pure canonical/Merkle/witness helpers
may remain, with default features disabled. Legacy engine conformance remains
required when modifying that vendored crate; do not reformat it incidentally.

### Explicit credits support, with no currency impersonation

The engine unit code is **`OXSUM_CREDIT_MINOR`**, representing one integer credit
minor unit. Customer-facing credits remain six-decimal: `1 credit = 1_000_000`
minor units. At the Cala boundary use exact scale-zero Decimal values, reject
fractions and overflow on both write and read, and use checked integer arithmetic
for totals. Zero effects omit monetary legs. Positive effect magnitudes carry
an explicit debit/credit direction; never float, round or truncate to fit.

The pinned [Currency implementation](cala-final-design-sources/cala-ledger-core-types-0.37.0/src/primitives.rs)
accepts registered ISO/crypto codes. Add a narrow explicit custom-unit extension
to that dependency with a statically known `OXSUM_CREDIT_MINOR` variant/code.
Preserve the existing ISO/crypto behavior and stable code equality, ordering,
hashing and serialization. Do not add a user-controlled currency registry,
string leaking/interning or a USD/BTC/XTS alias. The static representation should
preserve the current Copy/static-string contract where possible.

Verify direct parse, CEL evaluation, serde/JSON schema, posting, balance lookup,
database roundtrip, event/outbox payloads and exports. Inspect every currency
match and conversion in the resolved graph; do not assume one enum edit is
sufficient. Track the extension as an explicit vendor patch and upstreamable
change; publishing or messaging upstream is outside this task. Engine schema
changes, if actually required, belong to its versioned migration mechanism.

The [inspected setup SQL](cala-final-design-sources/cala-ledger-0.37.0/migrations/20231208110808_cala_ledger_setup.sql)
uses string currency columns; that observation is not a completed compatibility
test. Chain/network asset identity, base-unit amounts and conversion terms remain
separate payment facts. A credits account named Cash is not a reconciled SOL or
USD asset balance. Native asset books can be added later with explicit units.

## 3. Shared storage, ownership and access

Create one initial Business credits journal. Within it create separate customer
financial accounts and Business-owned accounts attributed to that customer.
Never let a request synchronously update one shared Business revenue/funding
balance or Business-wide account set. The experiment demonstrated that this can
serialize unrelated customers. Business totals are derived reports; only
rebuildable reporting projections may be eventually consistent.

Use these logical records. Proposed table names may be adjusted once to reuse
an existing equivalent, but every listed constraint and responsibility remains.

| Shared record | Identity and required constraints |
| --- | --- |
| `accounting_runtime` | Deployment ID, Business ID, engine/layout generation, unit contract, compatible binary generation and readiness state; deployment changes only, no per-call update |
| `accounting_accounts` | Unique `(business_id, customer_id, purpose, unit)` and unique engine account UUID; owner kind, attributed customer, journal and normal balance type; immutable after funding |
| `accounting_effects` | Unique `(business_id, customer_id, source_kind, source_id, action, revision)`; fingerprint, template version and deterministic Cala transaction ID; one committed financial effect identity |
| `accounting_effect_entries` | Complete actual engine entry references for that effect; unique engine entry ID, ordinal and immutable scoped effect binding |
| Existing holds and source allocations | Original per-pool reservation amounts, lot/subscription attribution, remaining/closed state and effect references; reuse `open_holds`, promo draws and operation records |
| `financial_evidence_streams` | Unique `(business_id, customer_id, protocol_version, generation)`; immutable origin, current dense position, root/frontier and close watermark |
| `financial_evidence_records` | Unique scoped event identity and `(stream_id, position)`; canonical record and digest; immutable |
| `financial_evidence_nodes` | Shared Merkle nodes keyed by `(stream_id, level, index)` or equivalent proven node indexing; no per-stream sequences |
| `financial_period_seals` | Scoped period identity, non-overlap/closed-boundary rule, covered prefix, balance checkpoint and seal-event reference |

Use compound foreign keys for oxsum-owned customer/effect/evidence relationships,
including source allocation links, so a source ID cannot be rebound to another
customer. Engine UUIDs have one immutable mapping. Do not add business ownership
columns to Cala tables just to duplicate that mapping. Transaction IDs are derived
from deployment/Business/customer/source/action/revision, not from a bare replay
key. Keep a unique database constraint and the immutable intent fingerprint as
the authority, even when IDs are deterministic. Replay requires a complete
existing effect/evidence/source binding. An engine transaction with missing or
conflicting application evidence is an integrity failure; never reconstruct a
financial success from new caller input to hide it.

**Isolation design:** trusted backend access with explicit scoped repositories,
mapping constraints and least-privilege database roles. This phase does not claim
customer RLS across Cala tables. Customer RLS over incomplete mappings would
create misleading assurance and complicate workers. No customer receives direct
SQL access. A compromised database owner can still change data; independent
retained proof inputs address a different threat and do not prevent compromise.

Construct an `AccountingScope` only after resolving existing Business/customer
authorization. All financial reads and writes require it; callers cannot supply
an arbitrary journal, account or template as authority. Background jobs resolve
the same scope from their durable source. An approved workflow can use the
customer's attributed Business accounts; arbitrary cross-customer legs fail.
Application `evidenceRead`, portal and API authorization rules remain in force.

Application SQL uses qualified table names and bound values. Use a single fixed
trusted engine schema/search path required by Cala, never a customer-dependent
search path. Revoke CREATE on runtime schemas/public and use a separate migration
role. Test pooled-scope reuse, restart, least-privilege reads/writes and jobs.
RLS can later be designed as additional defense; it is not a hidden acceptance
promise of this version.

## 4. Account chart and financial semantics

Preserve all 14 accounting purposes in the current
[wallet chart](/Users/yao/dev/projects/oxsum/crates/core/src/wallet.rs).
Every account below is a row, not a table. The existing normal debit/credit type
and financial classifications remain; customer attribution does not change the
Business's ownership of cash, revenues, receivables and adjustments.

| Account purpose(s) | Required treatment |
| --- | --- |
| `Liabilities:Wallet` | Purchased funds; source-linked eligibility for refunds and corrections |
| `Equity:Bonus`, `Equity:Promo` | Distinct granted pools; promo provenance, expiry and spend restrictions retained |
| `Equity:PromoExpiry` | Expired/cancelled promo sink; never become purchased/refundable credit |
| `Liabilities:CreditLine`, `Assets:CreditFacility` | Drawable line and gross granted facility; drawn debt and reserved headroom distinguished |
| `Assets:Cash`, `Income:Usage`, `Equity:Adjustments` | Customer-attributed Business funding, usage income and explicit operator adjustments |
| `Assets:Receivables`, `Income:PlanFees`, `Income:Discounts` | Invoice debt, gross fee and contra effects kept distinct |
| `Liabilities:UnearnedPlanFees`, `Liabilities:RefundPayable` | Deferred fee recognition and source-linked refund liabilities |

Keep existing eligibility and priority: permitted subscription entitlement first
at admission, then promo, bonus, purchased wallet and credit line for monetary
reservation. Promo lot selection remains restricted by current policy. Hold and
closure use the pinned split, not a newly recomputed allocation that could spend
different funds after a retry. Expiry must not consume a reserved lot amount.
Credit-facility shrink cannot remove drawn or reserved capacity; top-ups repay
drawn credit first according to existing policy.

### Reservation invariant stronger than an available-balance limit

For each spendable credit-normal pool, let `S = settled credits - settled debits`,
`R = pending debits - pending credits`, and `A = S - R`. Require `S >= 0`,
`R >= 0`, `A >= 0`. In addition, each release must refer to an unclosed original
reservation and release no more than its remaining per-pool amount. Aggregate
`R >= 0` alone could still release someone else's hold.

Install native Cala available-balance controls before funding, and retain them
for every spendable pool. The pinned balance `available(PENDING)` combines
settled and pending; it does not alone establish `R >= 0`. The adapter therefore
also checks actual resulting layer balances on the same transaction connection,
plus the source reservation identity/state under the customer lock. It rolls
back on any invariant failure. No success path bypasses these checks. Facility
and receivable-specific source limits also remain explicit business rules.

Mandatory cases include the native overspend race without the application lock,
and separate nonexistent/duplicate/foreign/wrong-pool/oversized release tests
through the production adapter. Do not describe Cala's native control as already
equivalent to the current `FundedReservations` rule.

### Posting contract

Use server-owned, versioned templates with typed validated parameters. Lock the
template digest to the code version; reject a startup/template mismatch instead
of overwriting a live definition. Existing template versions remain interpretable.

| Action | Required recorded effect and identity |
| --- | --- |
| Fund | Debit attributed Cash; credit CreditLine for existing drawn debt first, then Wallet; bind original payment/deposit identity |
| Grant / adjust | Existing authorized adjustment/grant purpose and exact reason; promo lot creation and entries share the commit |
| Reserve | Pending debit each selected spendable pool; pending credit attributed Usage counterpart; bind immutable hold/pool/lot split |
| Release / settle | Reverse exactly the original remaining pending legs, then post actual settled pool debits and Usage credits; close hold once; do not silently charge beyond admitted terms |
| Zero-money or quota-only closure | Persist a real evidence event and quota/operation closure, with no fabricated money leg or Cala transaction |
| Request correction | New bounded source-linked reversing effects with original pool/lot eligibility, preserving original charge evidence |
| External refund / chargeback | Preserve original source allocations and complete Cash/payable effects; distinguish a balance credit from an external payout |
| Credit grant / shrink / repayment | Preserve gross facility, drawn debt, reservations and exact repayment allocation |
| Invoice / plan / statement | Preserve existing accrual, discount, promo coverage, prepayment, recognition, repayment, void and correction legs and generation/source links |

Port the exact current plan/source policies, rather than replacing them with a
generic refund template. The implementation's template manifest must enumerate
every method family in `wallet/plan.rs`, `wallet/funding.rs`, `wallet/promo.rs`,
`wallet/credit.rs`, `wallet/request_correction.rs`, `wallet/holds.rs` and
`wallet/settle.rs`, with caller, parameters, preconditions, effects and tests.
Revisions of an invoice or statement are distinct intentional effects; duplicate
events for one revision are not. Same intent replays recorded results without
recomputing from current prices or balances; conflicting intent fails.

## 5. Atomic operation and concurrency design

Create an internal `FinancialOp` wrapper owning Cala's hook-capable `DbOp`.
Only this coordinator performs the final commit. Domain SQL helpers borrow its
connection/transaction; Cala writers receive the hook-capable operation, never a
bare transaction that cannot retain required hooks. No helper takes a second pool
connection while the financial operation holds locks. Public domain methods may
begin an operation, but `_in` helpers cannot commit independently.

The inspected [DbOp implementation](cala-final-design-sources/es-entity-0.24.0/src/operation/mod.rs)
executes pre-commit hooks before SQL COMMIT and notification hooks afterward.
Its rollback callback may run after an uncertain commit: callbacks must not
issue compensating financial entries merely because they were called. Resolve
the durable source identity first. Use `begin_savepoint`/`with_savepoint`, which
manage buffered hooks; do not use raw SQL savepoints or an unrelated nested DbOp.

### Request lifecycle

1. **Admission commit:** resolve current authority and freeze allowed terms;
   reserve quota and money; persist operation, idempotency/fingerprint, hold,
   watch and recovery ownership. Read actual posting entries, persist evidence
   and tree state. Commit before upstream dispatch. With uncertain admission,
   confirm its durable identity before authorizing dispatch.
2. **Provider phase:** preserve attempt identity, dispatch ownership, evidence
   checkpoints and cancellation policy. Run network/model work outside SQL
   transactions. A financial retry never becomes an implicit second provider call.
3. **Closure commit:** validate lease/CAS and original reservation; apply usage
   policy and pinned terms; release/charge; finish quota/watch state, persist
   usage, actual-effect evidence, required durable webhook/outbox work and
   terminal financial state in one operation. External delivery happens afterward
   and retains existing signing/retry semantics. Failed CAS, invariant or evidence
   creation rolls everything back.
4. **Confirmation:** retain the current durable-success contract from decision
   #1262. Whole responses and SSE terminal suffixes require confirmed financial
   closure. An HTTP 200 or streamed content is not a completion guarantee.
   Uncertain COMMIT is read by original identity on a new connection; unresolved
   outcomes stay pending/unknown and withhold success.
5. **Recovery:** normal workers use the same adapter and source identity.
   Preserve configured evidence windows, consent, partial/unknown distinctions
   and terminal immutability. Do not copy the experiment's short leases or
   blanket unknown-zero policy into every production path.

Financial-effect identity persists for as long as its source can be retried.
Deleting a 24-hour HTTP replay cache must not delete that deduplication guard.
Keep the current public replay contract; this project does not promise byte-for-
byte SSE replay where the current product does not provide it.

### One customer financial lock, explicit ordering

Use a transaction-scoped lock keyed by stable Business/customer identity for all
customer financial and proof writes. It replaces separate ledger-append/credit
serialization responsibilities; do not retain reverse-order legacy locks.
Initially accept serialization within a customer to preserve accounting and
dense proof ordering. No in-memory mutex is a distributed correctness boundary.

Lock rank for a financial path is:

1. Existing key-admission/settlement advisory guard, when applicable, then
   organization authority/admission guard and organization FK protection.
2. Customer financial guard, before subscription lifecycle/source row changes.
3. Domain source locks in a declared order: subscription/plan/source-document
   lifecycle, then budget/key/membership rows, then operation/watch and lot/draw
   rows as applicable. Sort IDs within a family; business helpers never acquire
   a rank 1 or 2 guard after holding rank 3 rows.
4. Native Cala account/balance locks and posting.
5. Actual-entry reads, invariant assertions and customer evidence tree updates;
   transaction hooks and COMMIT. Post-commit notifications take no financial locks.

The implementation must convert every writer that currently locks a payment,
subscription or refund row before calling Wallet. Nonfinancial authority editors
must retain compatible organization/key ordering. Claiming a worker lease can
be a separate short transaction ending before the financial operation; recheck
its token in closure. Never retain a claimed row lock across the later operation.
Handle batches one customer per transaction; do not introduce cross-customer
transfers in this change. Multi-effect writes within one customer use a stable
account order. Reuse the source's established source-order constraints inside
rank 3 and record the resulting lock graph before converting that workflow.

Keep bounded per-key/customer queues off the pool and bounded database lock
acquisition with rollback/retry, so a hot customer cannot occupy the whole pool
while waiting. Retries keep source identity and do not execute the provider.
Test concurrent gateway, expiry, limit change, refund, subscription rollover,
key revocation and evidence sealing with at least two server processes.

## 6. Complete customer evidence design

The experimental signed receipt chain is not the production proof contract.
Implement a separate shared evidence store while retaining established pure
Merkle and signed-note primitives. No new cryptographic algorithm is required.
The verifier remains independent of Cala, SQLx and database access, and builds
for native Rust and WASM.

### Versioned record and provenance

Introduce `oxsum/accounting-evidence/v1` with a distinct hash domain. Its canonical
record contains, in fixed field order:

- Protocol/version, deployment and proof origin/generation, Business/customer,
  event UUID, dense stream position, event kind, booking date and recorded time.
- Source kind/ID/action/revision, normalized intent fingerprint and the committed
  business payload schema/digest (or typed canonical payload).
- Ordered actual Cala transactions: journal, transaction ID, template/version,
  and all ordered entries with entry UUID, ordinal, account UUID, purpose/owner
  binding, unit, layer, debit/credit and integer minor amount.
- Original hold and per-pool allocation references, charge/release amounts and
  source corrections where applicable; operation/attempt and pinned terms/usage
  references within the existing recorded-evidence scope.
- Versioned structured billing payload retaining all supported pricing, sale,
  routing, cache, guardrail, recovery, subscription and reason-commitment fields.

Canonicalization uses the existing fixed-width, length-prefixed binary writer:
explicit enum tags, checked integers, UUID bytes, typed options and counted
sequences. Transactions/entries/source references have specified stable order;
duplicate IDs or noncanonical order fail verification. Hash with SHA-256 under
the new record domain, then use the existing Merkle leaf/node domain separation.
Never hash an arbitrary serializer's unordered map. Freeze precise tags/field
encodings and native/browser golden vectors in the first implementation phase.
Every payload version has a deterministic encoder or an existing immutable
canonical artifact digest; unknown versions fail unsupported, not silently pass.

Read all actual entries after Cala posts, on the same connection. Verify complete
membership, journal/account/unit binding, per-layer conservation, exact magnitude
and applicable source shape before creating the record. Do not build a purported
actual-effect record only from template input or intended amounts. All monetary
effects, including initial funding and grants, must have evidence; a trusted
balance history cannot start at the first charge and omit its opening funds.

For zero operations and anchors, use an evidence-only event with an empty effect
list and explicit event kind. No self-transfer of one minor unit and no invented
Cala transaction ID. Use an evidence event ID plus explicit accounting references
in the versioned API; do not present an evidence-only ID as an engine entry ID.

### Tree, sealing and publication

Under the customer financial guard, allocate the next position from the locked
stream row, append the record and O(log n) nodes/frontier, and update the root in
the financial transaction. Rollback leaves neither a position gap nor an effect.
Customers have independent origins, positions and roots even in one journal.

A new database/proof generation gets a new origin containing deployment,
Business/customer and generation. Never reuse the old origin with a restarted
tree, or imply consistency between unrelated histories. Reuse existing key
publication, retained-head and witness mechanisms for the new origin. Sign only
committed heads; a signer may lag but must identify the actual signed size/root.
Witness absence remains explicit, not a fabricated verification failure/pass.

Preserve sealed-date rules with the same customer guard on every dated financial
writer and closing worker. Closing establishes the covered pre-seal prefix,
account/unit/layer balance checkpoint, usage-day commitments and closure marker
atomically. The marker binds the prefix/checkpoint, then becomes a new leaf;
it must not hash a tree root that recursively includes its own hash. Ordinary
late writes into a closed period fail; corrections use new permitted-date
source-linked entries, and never reopen an immutable customer charge.

Reuse `usage_day_log`, usage anchors and evidence mint inputs where their roles
fit. Daily updates and charge evidence share closure; day sealing races under
the same guard. Manifest minting keeps the current frozen-input/retry behavior:
reuse a durable captured snapshot on retry, and refuse an orphan/mismatched
marker instead of publishing different bytes for its digest. This does not mean
holding a database transaction open while rendering or delivering a PDF.

### Proof parity acceptance

| Existing capability | Required result after replacement |
| --- | --- |
| Entry inclusion and customer binding | Recompute canonical effect-record hash; verify inclusion and expected customer/origin |
| Retained-head consistency | Existing logarithmic Merkle consistency verification over the customer's stream |
| Signed heads / witnesses | Existing signature/trust and witness-pin semantics, for a new unambiguous origin |
| Charge / bill arithmetic | Full supported line pricing and sale/price digest bindings, including supported payload versions |
| Cache, routing, experiments, guardrails and recovery | Preserve committed factual fields and existing limits on what they prove |
| Usage reports / anchored completeness | Rebuild covered day leaves from included rows and verify their anchored map; omission/tampering fails |
| Period and balance closure | Validate covered prefix/checkpoint and balance effects within the documented scope; completeness requires the full covered records from genesis or a trusted prior checkpoint |
| Statements / plan recognition / invoice corrections | Every referenced official financial effect present and source-linked; frozen document scope retained |
| Evidence bundles | Exact immutable manifest/artifact bytes, referenced effects, required inclusion and signed trust inputs |
| Offline/native/browser/SDK | Same semantic verdict and tamper failures, no database or Cala runtime dependency |

The proof layer does not prove actual provider token truth, service quality,
client delivery, external payment finality or witness independence. A Merkle
inclusion proof for selected charges alone is not a complete balance proof.
Separate operator-attested checkpoints from recomputation using complete records.
Preserve the precise boundaries in [docs/proofs.md](/Users/yao/dev/projects/oxsum/docs/proofs.md).

Update OpenAPI first, then server, verifier, WASM, frontend and SDK/examples
together for changed proof fields. New output has an explicit protocol version;
an old decoder must not accidentally interpret it as a doubleentry entry. Keep
legacy pure fixture decoding in an isolated legacy module where already useful,
but do not make old experimental byte compatibility or old live storage a gate
for the new implementation. Preserve old artifacts unchanged.

## 7. Payment and blockchain boundary

Keep current Stripe and blockchain adapters and their product policies. Cala
does not broadcast chain transactions or confirm a payment for oxsum. Persist
payment intent and stable external identity, verify the incoming event under the
rail's finality rules, then atomically post credits, record evidence and mark
internal fulfillment. Restart between external confirmation and internal COMMIT
reuses the same source identity. For multi-event transfers, use event-level
identity where the rail supports them, not a transaction hash alone.

Outgoing refunds retain durable intent, processor/chain tracking, verification
and source-bound internal effects. Network actions never join SQL COMMIT. No
retry sends a second payout merely to discover whether the first succeeded.
Reorgs/reversals use the rail's explicit policy and new corrective records.
Per-model-call on-chain settlement and noncustodial vaults are separate product
extensions, not promises supplied by the engine switch.

## 8. Conversion inventory and deletion gate

| Current area | Conversion requirement |
| --- | --- |
| `wallet.rs`, `wallet/*`, `tenants.rs` | Replace PostgresStore, per-schema bootstrap, registry and balance/posting paths with the bound adapter; preserve facade behavior |
| `operations.rs`, `holds.rs`, `usage_recovery/*`, gateway closure | Hook-capable shared transaction and durable-success/recovery contract |
| `promo_lots`, subscriptions/plans, credit, financial source modules | Convert all financial transaction owners; preserve source restrictions and complete template coverage |
| `ledger_source`, financial facts/reconciliation/readiness | Shared actual-entry/evidence readers on caller connection/snapshot; verify source binding, not mutable labels |
| Corrections, returns/chargebacks, invoices, statement payments, refund dispute handling | Replace direct schema SQL and preserve exact original allocations, revisions and bounds |
| Heads, usage reports/completeness/anchors, statements, evidence | New shared proof storage and actual-effect reference contract; immutable exports and current verification scope |
| `crates/verify`, server routes/OpenAPI, browser, SDK/examples | Versioned wire transition, identical pure checks and retained-trust UX |
| Startup, migration, jobs, backup/runbooks, testkit | New engine/layout readiness, least-privilege operation, isolated test data and lifecycle |

Use the [raw-reader inventory](/Users/yao/dev/projects/oxsum/.worktrees/shared-ledger-design/docs/shared-ledger-storage-design.md)
and [experiment capability map](/Users/yao/dev/projects/oxsum/.worktrees/cala-feasibility/docs/benchmarks/cala-feasibility/design.md)
as starting lists, then audit current source. Search production code for
`ledger_`, dynamic schema construction, `PostgresStore`, `LedgerStore`, engine
`append`/migration calls and direct Cala posting calls outside the adapter.
Review matches rather than deleting every string blindly; historical docs,
negative tests and pure legacy verification are legitimate retained matches.

Before declaring integration complete, produce a current-symbol inventory with
`old writer/reader -> replacement -> behavior test -> retained/removed reason`.
No production route or worker may retain an old authoritative writer or a
runtime engine-selection switch. Intermediate branch commits can be incomplete
but are never deployable with mixed accounting; tag their readiness explicitly.

## 9. Deployment, history and rollback

The migration command initializes the engine's official migration chain and
oxsum-owned shared tables with its privileged role. Application startup uses
runtime credentials and checks engine/layout/unit/template compatibility before
starting listeners or workers. No schema creation during customer registration.
Use existing database identity and deployment-generation mechanisms where they
fit; do not add a mutable per-call global fence row.

Candidate credentials are scoped to its new database. Old binaries/workers keep
their old database and are not given the candidate URL or role. Startup rejects
a legacy or incompatible database instead of bootstrapping a second layout.
This fresh-database isolation replaces a speculative production cutover project.
Do not rewrite historical migration files or delete the existing database.

Back up Cala accounting/event history, mappings, operations, reservations,
payment/source links, canonical evidence and proof checkpoints consistently,
along with separately protected signing keys/configuration. Test restore and
reconcile entries, balances, operation closure and exported proof roots. Pending
jobs/outbox delivery resumes idempotently; missing post-commit notifications do
not imply missing money.

Retain authoritative history by default for this development adoption. Report
bytes per accepted operation and growth of entries/events, balance/velocity
history, evidence nodes, jobs/outbox and WAL. Do not truncate authoritative
engine history to improve a benchmark. A cleanup policy can remove only material
proven rebuildable and unnecessary for replay/proof guarantees; document and
test it first. No per-customer partitioning as a storage shortcut.

After candidate writes, rollback means restore a consistent candidate backup
or fix forward. The old database is a stale, separate history; switching the
URL back is not financial rollback. No automated reset, dual write or data
deletion is part of this plan.

## 10. Implementation order and review boundaries

This is one integration program with four dependent deliverables, executed
serially in the separate implementation conversation. One logical issue/PR per
deliverable follows repository rules; related dependency stacks remain unmerged.
New worktrees start from current main and explicitly replay required predecessor
commits. Keep the aggregate candidate reviewable and identify each dependency.
The conversation continues through the whole program, not only the first slice.

| Phase | Concrete outcome | Exit evidence |
| --- | --- | --- |
| P1: dependency and contract foundation | Pinned graph/custom unit; `FinancialOp` and scope types; complete account/template/lock inventory; OpenAPI and precise proof encoding/vector specification; shared migrations | MSRV/build result, currency roundtrip/CEL checks, one-commit/savepoint/hook tests, schema/constraint review |
| P2: real wallet and proof path | Funding, reserve, release, settle, bounded request correction and zero closure through actual gateway; actual-entry evidence/Merkle/head verification | Native balance and source-hold tests; two-process isolation; fault recovery and independent proof checks; small whole/SSE smoke |
| P3: complete product conversion | All commercial/payment/source writers/readers, period/statement/report proofs, SDK/WASM and lifecycle converted; old runtime removed | Capability matrix has no omitted required rows; code-search/dependency gate, source/period tests, restore and deployed-role checks |
| P4: integration and bounded measurement | Frozen complete candidate and matched control; initial real workload comparison and final review | Focused checks plus one complete cross-crate suite, one primary screening pass, exact financial/proof oracles and explicit limitations |

P1/P2 completion does not mean the engine switch is ready. Keep deployment off
until P3/P4 acceptance. Use normal commits and draft PRs when the new conversation
is instructed to implement and deliver them. Do not merge main, deploy, close
unrelated work or send cross-chat/upstream messages from this design discussion.

## 11. Acceptance and measurement budget

### Correctness has exact, non-negotiable outcomes

Reuse unchanged valid experiment checks, but execute affected production paths:

1. Per-unit/per-layer conservation; exact integer boundaries/fractions/overflow;
   correct source and template version; zero events without fictional postings.
2. 100 funds / two concurrent 80 holds: one succeeds. Reserve 80 / charge 30:
   settled and available 70, pending zero. Another customer progresses while
   the first is deliberately locked.
3. No release without its hold, duplicate release, wrong-pool/source release,
   over-refund, source reassignment, promo-to-cash conversion or invalid credit
   shrink. Source-linked bounds survive replay and worker concurrency.
4. Admission and closure are all-or-nothing with quota, usage, financial effects,
   evidence and operation state. Rollback/savepoint/hook failure leaves no orphan
   effect, proof position or false terminal result.
5. Real SIGKILL at admission, dispatch/checkpoint, posting/evidence and COMMIT
   boundaries; lost COMMIT reply and failed confirmation reads. Recovery stays
   within declared policy windows and never discovers state by reexecuting a
   paid call. Include payment fulfillment and external-refund retry identities.
6. Foreign customer/account/journal/source IDs, mixed batches, stale authority,
   pooled scope leakage and two-process races are rejected as appropriate.
7. Complete business matrix: promotions/expiry, credit, subscriptions/quota,
   plan prepayment/recognition, invoice/statement generations, payments, refunds,
   disputes, corrections and zero-cost cases. Preserve supported gateway surfaces.
8. Offline/browser proof parity and tampering/omission/wrong-origin/unknown-version
   failures; consistent day/period seals, trusted checkpoints and frozen exports.
9. Normal workers, migration/startup roles, incompatible-layout refusal,
   backup/restore and dependency feature graph pass their declared checks.

### Bounded measurements, performed after correctness

Keep the historical baseline at **26/38 completed, one resource stop and 11
unexecuted**. The Cala prototype's **seven completed runs, one resource stop and
two unexecuted hot-customer runs** remain bounded slice evidence. Do not relabel
either as this integration's acceptance, and do not repeat their entire matrix.

Freeze the new comparison manifest before candidate measurement. Control is a
current complete oxsum revision with the accepted durable-closure fixes. Candidate
is the same product with this accounting change. Policies, workers, proof work,
provider transport, instrumentation, dataset and resource envelope are equal;
the versioned proof formats may differ while their required claims match.

Reuse baseline seed `20261128`, 1,000 funded customers / 10 keys each, one minor
per reported input/output token and 128+64 tokens per main fixture. Fund each
customer sufficiently (baseline 1,000,000,000 minor), use real accepted legacy
and provider-reported policy profiles separately, and keep cache/model retries
disabled only for performance fixtures. Preserve 30-second deadlines and 1,024
outstanding ceiling. Arrival scheduling is open-loop and accounts for drops.

Run in this order:

1. **Structural gate:** fully initialize/fund 10/100/1,000 customers; count every
   object family including jobs and evidence. Counts stay constant with customer
   growth. Do not require the full implementation to have the prototype's exact
   54 tables/98 indexes. Measure catalog/connection memory separately from row data.
2. **Short production smoke:** whole and five-second SSE at 5 offered/s for each
   billing profile, 30-second warmup and 60-second measurement per candidate
   point, with an exact oracle. This is four short windows, not a capacity claim.
   Stop for correctness/resource faults before broad measurements.
3. **Branch-delivery screening:** at 20 offered/s run whole uniform, SSE uniform
   and SSE 80%-hot, for both billing profiles, control and candidate. Use
   120-second warmup at 10 offered/s rotating all customers, then 300-second
   measured windows, one repetition per point:
   12 windows, 84 minutes of scheduled warmup/measurement before setup/drain.
   Interleave order, retain every result and publish the exact oracle. This is
   a bounded initial comparison, not a formal performance pass or speedup claim.
4. **Later formal performance acceptance:** the original baseline rule remains
   five repetitions per primary point. Extending this matrix to 60 valid windows
   requires about seven hours of scheduled warmup/measurement before setup/drain.
   Schedule that as a separately requested acceptance task once the implementation
   has been reviewed; reuse valid screening runs only when artifact, configuration
   and environment identity match. Do not launch it automatically from the initial
   implementation prompt. Preserve resumable manifests and variation reporting.

If a control point hits the guard, mark that comparison incomplete. Continue
safe independent correctness work, but do not lower the population, relax
proofs or silently raise limits to manufacture a comparative pass. A replacement
envelope or exploratory lower rate must be declared before a new run and labeled
separately. Do not automatically run the wider saturation sweep or eight-hour
soak; those remain release-capacity/endurance work, not this branch's initial gate.

Apply the following thresholds to the screening report, and require them over
the repeated runs for formal primary performance acceptance: exact financial/proof
equality against the independent oracle; no unauthorized/duplicate execution or leaked holds;
zero unexplained clean-run recovery repairs; equal correct success counts;
p95 added completion overhead below 100 ms for the declared mock schedule;
and p95/p99 content/completion non-regression within `max(10%, 5 ms)` of control.
Report errors/timeouts in the denominator, planned-arrival latency, first content,
terminal completion and drain. Overhead is an end-to-end upper bound, not pure
engine time. Publish run variation and quiet-cohort sample counts; noisy evidence
is inconclusive, never a speedup claim.

For the already used local rehearsal envelope, retain the three-second guard:
VM available memory at least 1.5 GiB, effective PostgreSQL memory below 5.8 GiB,
disk free at least 8 GiB, no new OOM and at most one missed sample. Record actual
host/VM/process placement, total connections, pool and lock waits, CPU/RSS,
job lag, storage/WAL growth and provider emission times. No concurrent heavy
builds; respect the shared Cargo target. Changed hardware needs a separately
declared guard/envelope. Local evidence is not Linux release certification.

### Tests and readiness labels

Use existing aggregate core/server integration binaries and focused nextest
filters while iterating. Run pinned formatting, strict Clippy for changed crates,
contract/codegen, verifier WASM and affected frontend checks. Because the final
change is cross-crate/dependency/migration work, run one complete workspace suite
after focused fixes; reuse results when code is unchanged. Any changes inside
vendored doubleentry follow its comment/decision/full-test rule. Do not generate
new top-level integration test binaries or new shared build targets.

Report these statuses separately: design finalized; integration implemented;
correctness/proof accepted; primary performance measured; release certified.
Branch delivery requires complete code/correctness/proof gates and an honest
screening result, including any blocked comparison. A failed correctness gate
blocks replacement readiness. A screening regression needs a diagnosis and fix
or an explicit unresolved finding; it cannot be labeled accepted. Missing or
stopped evidence blocks the corresponding performance claim, but does not erase
completed implementation. Final release still follows the existing
exact-SHA full CI and image gates, including later capacity/endurance requirements.

## 12. Delivery and source evidence

The implementation delivery contains linked dependent branches/PRs and issue
criteria; a complete conversion/template/proof matrix; dependency/unit/patch
records; migration/restore/operator instructions; exact tested SHAs; and a
resumable evidence bundle with completed/stopped/unexecuted cases. Include a
clear statement that no main merge or deployment occurred.

Update repository docs with code: architecture/product/proofs/transparency spec,
decisions, API/OpenAPI, development/environment examples, user verification guide,
integrations/SDK examples and relevant self-hosted runbooks. TODO remains a short
issue index. This design session itself edits only discussion records outside
the repository and runs no implementation tests or benchmarks.

Authoritative inputs:

- [Cala feasibility report](/Users/yao/dev/projects/oxsum/.worktrees/cala-feasibility/docs/benchmarks/cala-feasibility/report.md), frozen experiment `5308b9b978944e00704db47bf54abd879477fec9`.
- [Experiment design and capability map](/Users/yao/dev/projects/oxsum/.worktrees/cala-feasibility/docs/benchmarks/cala-feasibility/design.md).
- [Shared-storage caller inventory](/Users/yao/dev/projects/oxsum/.worktrees/shared-ledger-design/docs/shared-ledger-storage-design.md).
- [Original baseline rules](oxsum-baseline-v1.md) and [retained execution diagnosis](/Users/yao/dev/projects/oxsum/.worktrees/gateway-baseline/docs/benchmarks/gateway-diagnosis-2026-11-28.md).
- [Pinned OpenMeter/Lago/Bria source review](oxsum-billing-application-patterns.md); architectural references, not runtime certifications.
- [Dependency source manifest](cala-final-design-sources/manifest.json): eight locally inspected, hash-pinned files from Cala 0.37.0 and es-entity 0.24.0. New observations concern Currency, balance layer rollup and commit/savepoint hooks; no new upstream runtime claims.
- [Existing proof scope](/Users/yao/dev/projects/oxsum/docs/proofs.md), [transaction decisions](/Users/yao/dev/projects/oxsum/docs/decisions.md), and the current core/verify source at the baseline SHA.
