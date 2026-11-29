# Cala feasibility design (issue #1269)

Frozen before implementation of the vertical slice, 2026-11-29. Experimental
scope only; no change to the production server or product promises. Main base:
`59a878ed00555e78f76fa9a4061e4b1348971f28`. Current upstream main was verified as
`589f79f69a26b78039b1406bdbeb96b9ce74ccae`; release 0.37.0 is
`7b7c0851f4a42572541564453f55a1d54072a216`. Pin the release and the full lockfile.

## Authority and transaction

Cala alone owns account balances, entries and balance histories. The isolated
experiment has no doubleentry dependency. oxsum experiment rows own immutable
customer/account mapping, operation fingerprint, lifecycle, provider checkpoint,
usage, refund identity and evidence. One Business, one fixed journal, synchronous
customer accounts. Business funding/revenue counterparties are attributed per
customer; they remain Business accounts, not spendable customer funds. Clients
supply neither templates nor counterparties. Separately test a shared Business
counterparty and a synchronous aggregate for contention.

The experiment uses **one SQLx 0.9.1 pool and one hook-capable Cala DbOp** for each
financial boundary. Production oxsum remains on 0.8.6. This proves the new
boundary, not that production Rust types interoperate. Full replacement requires
upgrading the production dependency graph or a maintained compatible upstream
backport. Two commits are forbidden. `DbOp::commit` executes outbox pre-commit
hooks, SQL COMMIT, then synchronous notification hooks. Outbox rows are financial
transaction participants; notifications are not the durability authority.
Use `begin_savepoint`/`with_savepoint`, never raw SQL savepoints around buffered
hooks. Test discarded/released hook scopes, a failing pre-commit hook and actual
COMMIT acknowledgement loss. Resolve the latter by persisted operation identity
on an independent connection; never rerun the provider to discover the outcome.

The provider is simulated; its durable receipts live separately from the
financial transaction. Persist dispatch ownership before calling it, checkpoint
reported usage before final settlement. An uncertain dispatched request is not
reexecuted. Recovery closes unknown usage at zero under a declared conservative
experiment policy, releasing real pending entries. Paid closure uses the durable
checkpoint. Whole/SSE terminal success is conditional on a confirmed complete
operation plus evidence/usage closure. Test real process termination at financial
boundaries and a PostgreSQL wire proxy that loses the COMMIT response.

## Accounts and templates

Integer API: `i64` minor units, 1 credit = 1,000,000. Convert to exact scale-zero
Decimal at the engine boundary; reject fractions/overflow on read. No floats.
All template versions and account IDs are deterministic and server-owned.

| Template v1 | Debit | Credit | Layer | Policy |
| --- | --- | --- | --- | --- |
| Funding | Attributed Business funding | Customer wallet | Settled | Positive authorized amount |
| Reserve | Customer wallet | Attributed Business revenue | Pending | Positive bound; native available limit |
| Close release | Attributed Business revenue | Customer wallet | Pending | Exact original reserve, once |
| Close charge | Customer wallet | Attributed Business revenue | Settled | Recorded usage × pinned price, capped at hold |
| Refund | Attributed Business revenue | Customer wallet | Settled | Source-linked, bounded by charge less prior refunds |

The credit-normal wallet attaches a Cala velocity control before funding:
DEBIT available at PENDING <= 0. Settled credits offset pending debits, so two
80-credit holds cannot both fit in 100. Closure reverses 80 pending and debits
30 settled in the same posting, leaving 70 available/settled. A zero charge
omits settled entries; genuine release still posts. Zero-hold/zero-charge
receipts have no financial posting. No fabricated one-minor marker.

Scoped bindings are checked before every operation. The adapter accepts an
explicit customer context, rejects foreign account/journal/mixed batches and
never retains scope in a pooled session. Shared physical tables are not tenant
authorization; direct database-owner access is outside the API threat model.
Production least-privilege roles/RLS and every existing caller remain a later gate.

## Evidence contract v1 (bounded experimental replacement)

Read actual Cala entries on the same transaction connection after posting.
Balance assertions are tested against Cala; the receipt does not prove the
opening funding or a sealed balance. Canonical typed receipts bind version, Business, customer, operation,
journal, account-purpose binding, transaction/entry identities, integer effects,
request fingerprint, usage, pinned price, charge and released amount. Persist a
per-customer signed hash-chain head and receipt in shared tables in that commit.
The standalone verifier takes independently retained customer, public key and
receipt/head digest; verifies Ed25519, canonical hash, customer/account bindings,
balanced actual effects and price arithmetic. It does not read a live database.
A retained prefix verifies extension when the intervening receipts are supplied.
This is not a Merkle inclusion/consistency protocol and is not a claim of existing
proof parity. An operator signature attests recorded entries; it cannot prove
provider truth, external delivery or that the database operator never lied.

| Existing proof surface (`docs/proofs.md`) | Experimental mapping / full replacement work |
| --- | --- |
| Entry hash/inclusion (`verify_bundle`) | Signed receipt/retained hash implemented in slice; compact Merkle inclusion not implemented |
| Bill charge recomputation (`verify_charge`, `verify_bill`) | Integer usage/price/hold arithmetic in slice; full versioned line pricing not implemented |
| Retained signed heads | Customer-scoped signed receipt chain; native/browser retained-key UX not migrated |
| Consistency proof | Full-chain prefix extension only; logarithmic proof not implemented |
| Witness cosignatures | Not implemented; signatures do not imply independent witnesses |
| Price and customer sale binding | Pinned simple price/customer digest in slice; independently attested catalog/sale log not implemented |
| Cache v10 | Design only: bind original receipt and zero provider attempts |
| Guardrail v11/v15 and reason commitments | Design only: explicit reason/phase and full-text digest |
| Requested/served model and experiments v12/v13 | Design only: bind immutable routing outcomes |
| Usage reports and anchored day completeness | Not implemented; chain alone does not prove complete periods |
| Day seals and sealed balances | Not implemented; reject backdated writes and prove balance closure in later design |
| Statement anchors | Not implemented; capture and sign immutable rollup/span |
| Evidence bundles v2 | Not implemented; source-linked manifest, snapshots and required included entries |
| Plan recognition effects v2 | Not implemented; every referenced effect must name actual Cala entries |
| Statement repayment/void and invoice correction sources | Not implemented; exact original allocations and reversing entries |
| Application retained evidence reads | Not implemented; retain authorization and immutable original bytes |
| Request-credit corrections | Basic source-linked refund only; original receipt immutable, full export composition pending |
| Admission policy / supplier statements | Not implemented; separate assertion domains remain separate |
| Provider-reported recovery | Checkpoint/unknown-zero semantics in slice; full policy/evidence windows pending |
| Webhook signatures | Not implemented; durable local outbox delivery is not a signed webhook |

## Product replacement inventory

| Current modules | Cala / retained oxsum responsibility | Slice status |
| --- | --- | --- |
| `wallet.rs`, `wallet/{holds,settle,balances,append,funding}.rs`, `tenants.rs` | Replace schema/append/balance authority; retain policy and scoped mapping | Minimal wallet path implemented by experiment |
| `wallet/{promo,funding_preview}.rs`, promo lots | Separate accounts, restricted spend order, expiry and original grant attribution | Design only |
| `wallet/credit.rs`, customer credit | Receivable/credit facility accounts with configured limit; preserve debt semantics | Design only |
| Subscription draws, plans, quota | Same-transaction entitlement reservation/consumption beside Cala | Not implemented |
| `request_corrections.rs`, refunds, nonplan returns/chargebacks | Source-linked reversal and remaining-bound checks | Basic request refund only |
| `usage_recovery/`, durable operations | Preserve CAS/lease, immutable closure and no uncertain retry | Narrow checkpoint recovery only |
| `ledger_source.rs`, financial facts/reconciliation | Scoped Cala entry readers, no schema interpolation | Narrow oracle only |
| `proof.rs`, heads, usage reports/completeness, statements, evidence | Separate atomic evidence subsystem and pure verifier | Only named slice claims above |
| Production gateway/auth/pricing/payment integrations | Retain; adapt financial interfaces, do not reinterpret consent/usage | Not switched |
| doubleentry accounting runtime | Delete after full caller conversion; no dual write | Absent from candidate executable |
| `crates/verify`, browser WASM, SDK/examples | Replace/version proof wire contract together | Not migrated |

No upstream modifications are planned initially. Track actual patches and their
rebase/testing burden in the report, including defects discovered during execution.

## Predeclared gates and comparison

Correctness and bounded catalog growth are mandatory, exact integer equality.
No speed result compensates for an atomicity/ownership/proof failure. A decisive
failure stops expansion, with a minimal reproduction retained. 10/100/1000 means
funded accounts, not lazy identity rows. Count schema/table/index/trigger/sequence/
partition objects separately, including engine/job/outbox/evidence families.

After correctness, use baseline seed 20261128, 1,000 funded customers, reported
128+64-token pricing at 1 minor/token, no model retry/cache; whole and five-second
SSE. Uniform assignment and 80% arrivals to one hot customer. Production
comparisons require actual complete existing operation semantics/workers and a
new matched control; a reduced prototype or bare posting rate cannot certify
that comparison. Any narrower diagnostic is labelled as such and cannot pass
the full-chain performance gate. Do not compare old bytes where claims changed.

Freeze before candidate measurement: p95 overhead <100 ms, zero unexplained
financial/proof drift, zero clean-run recovery, no leaked holds, identical
success rate; non-regression tolerance max(10%, 5 ms) for p95/p99. 30-second
request deadlines, stepped 5/10/20/40/80/160 offered/s; 1,024 outstanding ceiling.
Formal baseline comparison uses 120-second warmup, 300-second windows and five
primary repetitions. Do not label shorter exploratory runs formal passes.

Reuse the baseline external three-second guard: VM available >=1.5 GiB,
effective PostgreSQL cgroup <5.8 GiB, disk free >=8 GiB, no new OOM, at most one
missed sample. Stop the owned process group and retain its database on failure.
No pressure run concurrent with other worktree heavy builds. Report connections,
lock waits, memory, storage/catalog growth, outbox/jobs and shared-account/set
contention; missing observations remain missing.
