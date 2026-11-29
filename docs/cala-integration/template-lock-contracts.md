# Template and lock conversion contracts

The current candidate installs the 30 immutable templates listed below. Exact
parameter validation, ordered legs and digest encoding live in
`crates/core/src/accounting/templates.rs`; startup rejects mismatches. The
historical method-policy appendix preserves the baseline semantics but its old
Rust signatures and engine terminology are not the current API. Current symbol
replacement and behavior evidence are in `conversion-inventory.md`.

## Lock ranks

1. Key admission/settlement advisory guard, then Organization authority/admission and Organization FK protection.
2. Business/customer financial advisory guard, before subscription/source/lot changes.
3. Domain source families: subscription/plan/source-document lifecycle; budget/key/membership; operation/watch; lot/draw. Sort IDs within each family.
4. Cala native account/balance locks and posting.
5. Actual-entry projection, invariants, evidence stream/nodes and final hook-capable commit.

A worker claim commits before the financial operation starts; closure rechecks its durable token. No `_in` helper commits or obtains another pool connection. Account operations are per customer; Business counterparties are attributed to that customer. The in-memory admission queue is a bounded pool-protection mechanism, not the correctness lock.

## Workflow ownership

| Workflow | Existing transaction/source owner | Required rank-2 acquisition |
| --- | --- | --- |
| Gateway admission/closure | Wallet holds/settle; operations, billing, usage recovery | After existing key/Organization guards, before quota/subscription and operation/watch rows |
| Funding/payment fulfillment | deposits, solana, payment_orders, manual_receipts, x402 | Before payment/fulfillment source rows; external confirmation outside SQL |
| Promo/credit | promo_lots, bundles, customer_credit, wallet credit | Before lot/draw or credit-term rows |
| Plans/statements | subscriptions, plan_periods, journals, plan_recognition, plan_statements | Before lifecycle/journal/document/payment allocation rows |
| Returns/corrections | request_corrections, nonplan_returns, nonplan_chargebacks, invoice_corrections, statement_payments, refunds | Before refund/dispute/correction/source allocation rows |
| Proof and period closure | usage_anchors, usage_reports, evidence, statements, financial reconciliation | Same guard before usage-day, period or publication snapshot rows |

## Installed template manifest

Every code uses the explicit OXSUM_CREDIT_MINOR unit; zero legs are omitted.
All templates are customer-scoped, including Business counterpart accounts.

| Action | Exact code | Wallet selectors |
| --- | --- | --- |
| `Fund` | `oxsum/fund/v1` | `funding/top_up_in` |
| `BonusGrant` | `oxsum/bonus-grant/v1` | `funding/adjust_in` |
| `Deduct` | `oxsum/deduct/v1` | `funding/adjust_in` |
| `CreditNote` | `oxsum/credit-note/v1` | `funding/credit_note_in` |
| `DepositReversal` | `oxsum/deposit-reversal/v1` | `funding/reverse_deposit_in` |
| `CreditGrant` | `oxsum/credit-grant/v1` | `balances/set_credit_limit_in` |
| `CreditShrink` | `oxsum/credit-shrink/v1` | `balances/set_credit_limit_in` |
| `CreditRepay` | `oxsum/credit-repay/v1` | `credit/repay_credit_in` |
| `PromoGrant` | `oxsum/promo-grant/v1` | `promo/grant_promo_lot_in` |
| `PromoExpiry` | `oxsum/promo-expiry/v1` | `promo/burn_promo_in` |
| `Reserve` | `oxsum/reserve/v1` | `holds/hold_entry, hold_inner, admission` |
| `Settle` | `oxsum/settle/v1` | `settle/settle, settle_in, usage_receipt_in` |
| `RequestCorrection` | `oxsum/request-correction/v1` | `request_correction/append_request_correction_in` |
| `NonplanRefund` | `oxsum/nonplan-refund/v1` | `plan/nonplan_refund_in` |
| `NonplanRestitution` | `oxsum/nonplan-restitution/v1` | `plan/nonplan_refund_restitution_in` |
| `NonplanDispute` | `oxsum/nonplan-dispute/v1` | `plan/nonplan_dispute_in` |
| `NonplanChargebackCorrection` | `oxsum/nonplan-chargeback-correction/v1` | `plan/nonplan_chargeback_correction_in` |
| `PlanAccrual` | `oxsum/plan-accrual/v1` | `plan/plan_journal_accrual_in` |
| `PlanPrepay` | `oxsum/plan-prepay/v1` | `plan/plan_prepay_in` |
| `PlanPrepaySettle` | `oxsum/plan-prepay-settle/v1` | `plan/plan_prepay_settle_in` |
| `PlanRecognition` | `oxsum/plan-recognition/v1` | `plan/plan_daily_recognition_in` |
| `InvoiceCorrection` | `oxsum/invoice-correction/v1` | `plan/invoice_correction_accrual_in` |
| `PlanDailyVoid` | `oxsum/plan-daily-void/v1` | `plan/plan_daily_void_in` |
| `PlanUsageCorrection` | `oxsum/plan-usage-correction/v1` | `plan/plan_usage_correction_in` |
| `PlanDispute` | `oxsum/plan-dispute/v1` | `plan/plan_journal_dispute_recharge_in` |
| `StatementInflow` | `oxsum/statement-inflow/v1` | `plan/statement_cash_in` |
| `StatementOutflow` | `oxsum/statement-outflow/v1` | `plan/statement_cash_in` |
| `PlanVoidPaid` | `oxsum/plan-void-paid/v1` | `plan/plan_journal_void_in` |
| `PlanVoidOpen` | `oxsum/plan-void-open/v1` | `plan/plan_journal_void_in` |
| `PlanRefund` | `oxsum/plan-refund/v1` | `plan/plan_refund_cash_in` |

`StatementMarker`, `ReportMarker`, `UsageAnchor`, `ManifestMarker`, refusal/zero
closure and period seals are explicit evidence events. They have no invented
monetary template or Cala transaction. Read/lock/allocation helpers likewise do
not acquire a fictitious template simply because they appeared in the inventory.

## Historical baseline method policies

### `wallet/funding.rs::top_up`

Parameters: `(&self, key: &str, minor: i64, on: Date)`

 Top-up: cash and wallet balance increase together.

 When the organization owes on its credit line, the deposit repays the line
 first — `debit Cash, credit CreditLine` for the drawn part, the rest into
 the wallet — so paying in restores borrowed headroom before it adds own
 funds: "borrow first, settle monthly" needs the receipt to shrink the debt,
 not to stack on top of it. The repay split is computed under the credit
 lock, which serializes it with `set_credit_limit` and other repaying
 top-ups; a draw racing it only ever makes the drawn figure *larger*, so a
 stale read can under-repay, never over-credit the line past its limit.

 The entry's shape depends on what is drawn, so a retry could compute a
 different split than the one already committed under the same key. The
 derived entry id is looked up before anything is sealed: a committed
 entry under it answers with its own receipt, whatever shape it took.

### `wallet/funding.rs::topup_replay`

Parameters: `( &self, stored: &StoredEntry<SCALE>, minor: i64, key: &str, )`

 Answers for a key that already has a committed top-up entry: the
 stored entry's receipt when it is the top-up being asked for — a cash
 debit of the full amount, pool credits adding to it, whatever the
 repay split (what is drawn moves after a top-up lands, so the
 committed shape is the answer, never the split a retry would compute
 now) — and the key-reuse conflict when the entry is anything else. A
 credit-limit grant also credits a pool; requiring the cash leg is what
 tells the two apart.

### `wallet/funding.rs::adjust`

Parameters: `( &self, key: &str, reason: &str, minor: i64, on: Date, )`

 Adjustment: a signed amount the operator books against the pools, with a
 `reason` that becomes the entry's description — covered by its content hash,
 so the reason is part of the proof.

 A positive `minor` grants credits into the bonus pool — a grant is the
 platform's contribution, never cash-backed. A negative one deducts, drawing
 the bonus pool first: what the platform granted is what it takes back before
 touching money the user paid for. Borrowed headroom is never a pool a
 deduction draws — shrinking what the organization may borrow is the credit
 limit's job, so a deduction deeper than granted plus purchased funds is
 refused even while undrawn credit remains. The pools' `FundedReservations` limit is
 what refuses a deduction the balance cannot carry —
 [`WalletError::InsufficientFunds`], the same refusal a hold gets — so the
 rule holds under concurrency rather than being a read-then-write check; the
 retry only re-reads the split after a racing append moved it.
 Zero is [`WalletError::InvalidInput`]: a no-op adjustment would only be a
 reason-looking entry that moved nothing.

### `wallet/funding.rs::credit_note`

Parameters: `( &self, idempotency_key: &str, reason: &str, minor: i64, on: Date, )`

 Issues a credit note: one ledger entry that gives back credit the
 customer already paid for, without moving money (issue #352, decision
 D12). The posting is the mirror of a settlement's charge — debit
 Revenue, credit Wallet — and the reason is the entry's description, so
 the note is a new fact beside the charge, never a rewrite of it.

 `pub(crate)`: only [`crate::Db::issue_credit_note`] calls it. A retried
 key replays the standing entry rather than crediting twice.

 # Errors

 [`WalletError::InvalidInput`] for a non-positive amount, an empty
 reason, or a malformed key.

### `wallet/funding.rs::reverse_deposit`

Parameters: `( &self, idempotency_key: &str, reason: &str, minor: i64, on: Date, )`

 Reverses a credited deposit: one ledger entry that takes back purchased
 credit the deposit put in — the exact mirror of a top-up, Wallet debited
 and Cash credited, the operator's reason as the entry's description
 (issue #356, decision D12). The deposit's own credit stays in history
 beside the reversal; nothing is rewritten.

 The draw is on the purchased pool alone — granted credit never stood
 behind a rail payment, so the bonus and credit-line pools are never
 touched. The pool's `FundedReservations` limit is what refuses a
 reversal the wallet cannot carry (the customer already spent the
 credit): [`WalletError::InsufficientFunds`], enforced inside the append
 against the balance the entry would leave, so it holds under
 concurrency rather than being a read-then-write check.

 `pub(crate)`: only [`crate::Db::reverse_deposit`] calls it, under a key
 derived from the deposit id — a retried reversal replays the standing
 entry rather than debiting twice.

 # Errors

 [`WalletError::InvalidInput`] for a non-positive amount, an empty
 reason, or a malformed key; [`WalletError::InsufficientFunds`] when the
 purchased pool cannot cover the debit.

### `wallet/funding.rs::deduction_replay`

Parameters: `( &self, stored: &StoredEntry<SCALE>, description: &Description, minor: i64, key: &str, )`

 Answers for a key that already has a committed deduction entry: the
 stored entry's receipt when it drew the amount asked for, under the
 same reason — whatever its pool split (balances move after a
 deduction lands, so the committed shape is the answer, never the
 split a retry would compute now) — and the key-reuse conflict when
 the entry is anything else.

### `wallet/funding.rs::two_leg_replay`

Parameters: `( &self, stored: &StoredEntry<SCALE>, debit_account: AccountId, credit_account: AccountId, description: &Description, minor: i64, key: &str, )`

 The shared replay check for a two-leg entry: `debit` of `minor` on
 `debit_account`, `credit` of `minor` on `credit_account`, the reason as
 the description. Answers the stored receipt when the entry is exactly
 that, else the key-reuse conflict — the same shape `deduction_replay`
 uses, generalized so every crediting/debiting write replays its own key.

### `wallet/funding.rs::adjust_replay`

Parameters: `( &self, stored: &StoredEntry<SCALE>, description: &Description, minor: i64, key: &str, )`

 Replay for a positive `adjust` (a grant): `debit Adjustments / credit
 Bonus`. The negative `adjust` arm goes through `deduction_replay`.

### `wallet/funding.rs::credit_note_replay`

Parameters: `( &self, stored: &StoredEntry<SCALE>, description: &Description, minor: i64, key: &str, )`

 Replay for a `credit_note`: `debit Revenue / credit Wallet`.

### `wallet/funding.rs::reverse_deposit_replay`

Parameters: `( &self, stored: &StoredEntry<SCALE>, description: &Description, minor: i64, key: &str, )`

 Replay for a `reverse_deposit`: `debit Wallet / credit Cash`.

### `wallet/holds.rs::total`

Parameters: `(&self)`

Private implementation helper; preserves the containing workflow policy and does not choose an arbitrary client template.

### `wallet/holds.rs::hold`

Parameters: `( &self, key: &str, description: &str, minor: i64, on: Date, )`

 Hold: reserves part of the balance in the pending layer; the settled balance is untouched.

 The reservation splits across the pools — the bonus pool funds what it
 can, the wallet carries what it can, and the credit line picks up the
 rest — so the pending debit each pool takes stays inside what that pool's
 own balance covers, which is what `FundedReservations` enforces at
 append. A racing hold can take bonus room between the split's read and
 its write; the retry re-reads and splits again rather than refusing a
 request the combined balance could have served.
 Refused with [`WalletError::InsufficientFunds`] when the balance cannot
 cover it, and with [`WalletError::Forbidden`] when the organization is
 suspended (issue #162) — suspension gates every hold, attributed or not.

 `description` is what the entry says it is, in the caller's words — for a gateway request, the
 record built by [`crate::hold_description`]. An empty description records none; either way it
 is part of the entry and covered by its content hash.

### `wallet/holds.rs::hold_for_service`

Parameters: `( &self, service: &Uuid, key: &str, description: &str, minor: i64, on: Date, )`

 A hold attributed to a service credential: the metering API's hold
 (issue #172). The credential is the entry's provenance actor —
 `svc-<credential id>` — so the hold and its settlement name the
 reporting service the way a key hold names the key. Everything else is
 [`hold`](Self::hold): the same pool split, the same suspension gate.

 # Errors

 As [`hold`](Self::hold).

### `wallet/holds.rs::hold_inner`

Parameters: `( &self, key: &str, description: &str, minor: i64, actor: Option<Provenance>, on: Date, )`

 The body [`hold`](Self::hold) and [`hold_for_service`](Self::hold_for_service)
 share: `actor` is the provenance the hold entry carries, `None` for an
 unattributed one.

### `wallet/holds.rs::hold_replay`

Parameters: `( &self, stored: &StoredEntry<SCALE>, description: &Description, actor: Option<&Provenance>, minor: i64, key: &str, )`

 Answers for a key that already has a committed entry: the stored
 entry's receipt when it is the hold being asked for — same amount,
 same description, same actor — whatever its pool split (balances move
 after a hold lands, so the committed shape is the answer, never the
 split a retry would compute now), and the key-reuse conflict when the
 entry is anything else.

### `wallet/holds.rs::pool_split`

Parameters: `( &self, conn: &mut sqlx::PgConnection, minor: i64, )`

 The split of `minor` across the pools, most-restricted money first: the
 promo pool funds what it can — it is the balance that can expire — then
 the bonus pool, the purchased wallet carries what it can, and the
 credit line picks up the rest. `split.total() == minor` always; any side
 may be zero, and `credit` above what the line still carries is what the
 append's `FundedReservations` check refuses.

### `wallet/holds.rs::hold_entry`

Parameters: `( &self, key: &str, description: &Description, split: PoolSplit, actor: Option<Provenance>, on: Date, )`

 Builds the pending-layer hold entry for a computed split: a pending debit
 on each pool it draws and the pending credit on revenue for the whole
 amount, with the optional provenance actor the hold attributes to.

### `wallet/holds.rs::hold_for_key`

Parameters: `( &self, key: &ActingKey, model: Option<&str>, idem_key: &str, description: &str, minor: i64, on: Date, mandate: Option<&PresentedMandate>, )`

 Hold attributed to an API key, enforcing the key's spend limit when it has one.

 The hold entry carries the key id as its provenance actor, so the key's committed
 spend — settled charges plus outstanding holds attributed to it — is readable from
 the ledger afterwards, even for keys that have no limit today.

 The limit check is serialized per key and atomic with the append: the transaction
 takes a per-key advisory lock, re-reads the limit from the key row (locked, so a
 concurrent limit change cannot slip between the read and the append), reads the
 key's committed spend from the ledger, and only then appends through the engine's
 normal path. The lock is held until commit — after the engine's append committed —
 so a racing second hold for the same key can only read usage that already includes
 the first hold. Two racing holds cannot both pass the check.

 Refused with [`WalletError::KeyLimitExceeded`] when the hold would push the key's
 committed spend past its limit, and with [`WalletError::InsufficientFunds`] when the
 balance cannot cover it — the key limit never overrides the balance.

 `model` is the gateway model the request wants, when the caller names one — the
 `/holds` endpoint passes `None` and is not governed by a model allowlist. A hold
 for a model the key may not use is [`WalletError::Forbidden`].

 The reservation splits across the pools like [`hold`](Self::hold)'s does; the
 split is computed on the transaction's connection so the lock, the limit read
 and the balance read agree on what is committed, and the whole flow retries
 when a racing append invalidates the split it chose.
 `mandate` is a verified `X-Oxsum-Mandate` the caller parsed and checked
 against the key's public half ([`crate::mandates::parse_presented`]).
 `hold_for_key` applies its bounds on top of the key's own — window, cap
 and model — under the same per-key lock, so a delegate's spend is
 checked against the ledger-derived committed figure atomically with the
 append, exactly like the key's own limit.

### `wallet/holds.rs::key_queue_wait`

Parameters: `( &self, key_id: &Uuid, )`

 The in-process queue [`hold_for_key`](Self::hold_for_key) waits in before
 checking out a connection (issue #486).

 The advisory lock inside the transaction serializes one key's holds
 against each other; what it cannot do is keep a waiting hold from pinning
 the pooled connection it already checked out. Under enough concurrency on
 one key every pooled connection is checked-out-and-waiting on the lock,
 and the shared pool times out behind them — a key with no constraints
 could starve every tenant. The semaphore admits `KEY_QUEUE_WIDTH` into
 the locked transaction and parks the rest of the queue on async permits:
 a queued hold holds no connection, so the wait is free until it is
 admitted or `KEY_QUEUE_WAIT` refuses it as [`WalletError::PoolBusy`], the
 same fast-fail a saturated checkout answers.

 The guard lives until the caller's hold resolves, so the permit covers
 every retry the pool-split loop runs — the lock's own serialization stays
 exactly one waiter's depth inside the transaction, and a semaphore keyed
 on the same [`limit_lock_key`] hash can never widen it. Multi-instance
 deployments still serialize on the database lock; the queue only removes
 the in-process part of the pile-up.

 # Errors

 [`WalletError::PoolBusy`] when the queue stays full past `KEY_QUEUE_WAIT`.

### `wallet/settle.rs::settle`

Parameters: `( &self, hold_key: &str, description: &str, actual_minor: i64, on: Date, )`

 Settle: one entry does two things — releases the hold (a reversal in the pending layer)
 and charges the actual usage (recorded in the settled layer).

 The settlement names the hold it releases: `hold_key` is the idempotency key the hold was
 taken under. The held amount is read from the hold entry in the ledger — the entry's
 pending-layer debit on the wallet account — so there is nothing for the caller to assert
 and nothing for a caller to get wrong. The hold's provenance actor is copied onto the
 settlement entry, so both the release and the charge attribute to the key that held.

 `actual` may be less than the held amount; the difference returns to the available
 balance. `actual` of zero amounts to a full release.

 One hold settles at most once. The settlement entry's idempotency key is
 [`settlement_key_for`] of the hold's key, so the ledger's idempotency gate — inside the
 append — refuses a second settlement of the same hold with [`WalletError::Conflict`]:
 concurrent settlements naming one hold cannot both release it, and retrying the
 identical settlement replays it. The wallet's limit still refuses a release the
 outstanding reservations cannot cover, as the backstop behind the pairing.

 Naming a hold that is not outstanding — no entry under the key, or an entry that is not
 a hold — is [`WalletError::HoldNotFound`], refused even when other holds would cover the
 amount.

 `description` is what the entry says it is, in the caller's words — for a gateway turn, the
 record built by [`crate::Settlement::description`], which carries the token counts and the
 prices so a bill proves the arithmetic and not only the total. It must be derived from the
 request alone: two settlements of one hold with different descriptions are different
 requests, and the ledger refuses the second.

### `wallet/settle.rs::settle_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, hold_key: &str, description: &str, actual_minor: i64, on: Date, )`

 [`settle`](Self::settle) inside the caller's transaction: the same
 release-and-charge draft, appended through the engine's borrowed
 transaction so the settlement entry, the operation's terminal row, the
 subscription draw's consumption and the usage row commit as one unit
 (issue #602, D05). The caller owns the commit — a failure leaves nothing
 half-written: no release, no charge, no operation close.

 The outstanding hold, sealed-day check, calendar and append all use the
 caller's connection. A transaction therefore sees its own hold and never
 waits on a second pool slot. The settlement key derives from the hold key,
 so a raced second settle cannot write a different release.

 # Errors

 As [`settle`](Self::settle); the transaction is the caller's to commit
 or roll back.

### `wallet/settle.rs::day_is_anchored`

Parameters: `(&self, day: Date)`

 Whether the daily usage anchor has sealed `day` for this ledger's
 organization (issue #340).

 A wallet opened over a bare ledger schema — the generative tests'
 model-only world — has no `oxsum` tables at all: the seal cannot exist
 there, so the check answers "not sealed" instead of failing the write.

### `wallet/settle.rs::outstanding_hold`

Parameters: `( &self, hold_key: &str, )`

 What the hold taken under `hold_key` reserved in each pool — the promo
 part first, then the bonus, the wallet and the credit-line parts — plus
 the provenance actor the hold attributed to: the API key whose spend it
 counts toward, if the hold named one.

 The hold entry is found by the id it was given when the hold was taken
 ([`entry_id_for`] of the key), and the amounts are the entry's pending-layer
 debits on the pool accounts — the ledger's own record of what was reserved,
 not a caller assertion. [`WalletError::HoldNotFound`] when no entry is stored
 under the key, or when the entry is not a hold.

### `wallet/settle.rs::usage_receipt`

Parameters: `( &self, hold_key: &str, description: &str, actor: Option<&str>, correlation: Option<&str>, on: Date, )`

 The typed zero-cost usage receipt (issue #602, D05): the settlement
 record a turn with no wallet hold still needs — a fully entitlement- or
 grant-covered call that served with zero wallet funds.

 Shaped like the statement- and usage-day anchors: a 1-minor balanced
 `Equity:Adjustments` debit/credit in the *settled* layer, so the marker
 is metadata, not money — no pool moves, no pending reservation, no
 revenue. The idempotency key is `settlement_key_for(hold_key)`, the same
 figure a wallet-hold settlement derives, so a replayed receipt and a
 raced settlement of the same turn cannot both land. The description is
 the ordinary [`crate::Settlement::description`] record — `charged: 0`,
 the subscription block naming what the entitlement paid — so a bill
 proves the turn ran, what it used, and that the wallet was never
 asked.

 `actor` and `correlation` are the turn's attribution — the key id and
 the mandate id it ran under — carried onto the receipt the way a hold's
 settlement carries them, so the key's request history and the mandate's
 record stay complete even though no money moved.

 # Errors

 [`WalletError::Conflict`] when the key is already taken — the turn
 settled, or a different entry claimed it. Storage failures surface as
 [`WalletError`].

### `wallet/settle.rs::usage_receipt_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, hold_key: &str, description: &str, actor: Option<&str>, correlation: Option<&str>, on: Date, )`

 [`usage_receipt`](Self::usage_receipt) inside the caller's transaction —
 the borrowed-append half of the zero-cost settle (issue #602). The
 receipt commits with whatever else the caller's transaction carries:
 the operation's terminal row, the entitlement's consumption, the usage
 row. `tx` is the caller's to commit or roll back.

 # Errors

 As [`usage_receipt`](Self::usage_receipt).

### `wallet/settle.rs::usage_receipt_draft`

Parameters: `( &self, hold_key: &str, description: &str, actor: Option<&str>, correlation: Option<&str>, on: Date, )`

 The receipt's draft: the 1-minor balanced adjustments marker carrying
 the settlement description and the turn's provenance. Shared by
 [`usage_receipt`](Self::usage_receipt) and
 [`usage_receipt_in`](Self::usage_receipt_in).

### `wallet/settle.rs::settled_record`

Parameters: `( &self, hold_key: &str, )`

 The settlement record a hold's settlement committed, when it did: how a
 replayed settlement answers the original outcome — the settlement entry
 id derives from the hold's key, so the read is one probe (issue #172).

 # Errors

 Storage failures surface as [`WalletError`].

### `wallet/promo.rs::pin_promo_draws_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, hold_key: &str, promo_minor: i64, )`

 The promo draw-pinning [`hold`](Self::hold) and
 [`hold_for_key`](Self::hold_for_key) run inside the hold's transaction:
 walks this organization's open lots in deterministic draw order —
 soonest expiry first, never-expiring last — decrements each lot's
 `remaining_minor` by what the hold's promo share takes from it, and
 records each pick in `promo_draws` so the settlement debits the rows
 admission named (issue #609).

 The caller already computed `promo_minor` from the ledger's own pool
 availability inside this same transaction, so the lots' rows and the
 pool agree by construction: `FOR UPDATE` serializes the decrement
 against a racing hold's allocation and against the expiry pass, and the
 lot's `CHECK (remaining_minor >= 0)` is the last-line guard a stale read
 could never over-draw.

### `wallet/promo.rs::consume_promo_draws_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, hold_key: &str, promo_held: i64, actual_minor: i64, )`

 The draw-consumption [`settle`](Self::settle) and
 [`settle_in`](Self::settle_in) run inside the settlement's transaction
 *before* the entry appends: walks the hold's pinned `promo_draws` in
 the order admission took them, marks each row's
 `charged_minor`/`released_minor` (summing to its `amount_minor`
 exactly), and returns each released share to its lot while the lot is
 still open — or totals it for the caller to burn after the entry lands,
 because only the release's pending credits let the burn's settled debit
 keep `FundedReservations`. Returns the amount to burn via
 [`burn_promo_in`](Self::burn_promo_in); 0 when every released share
 went home.

 `promo_charged` is `min(actual, promo_held)`: the promo part of the
 charge the entry writes. A drawn-from closed lot burns rather than
 refunds — expiry and correction never turn promo into cash (issue
 #609).

### `wallet/promo.rs::grant_promo_lot_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, organization: Uuid, source: &str, source_ref: &str, ledger_key: &str, minor: i64, expires_at: Option<OffsetDateTime>, on: Date, )`

 The promo-leg grant a bundle fulfillment or an admin grant posts:
 `debit Adjustments / credit Promo`, booked inside the caller's
 transaction beside the `promo_lots` row it belongs to. `source` and
 `source_ref` are the lot's provenance and idempotency anchor — the
 unique pair makes a replayed grant a no-op; `expires_at` of `NULL`
 never expires.

 Returns `(lot_id, receipt)`; a replay finds the standing lot and its
 standing entry through the anchors rather than granting twice.

### `wallet/promo.rs::burn_promo_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, burn_key: &str, minor: i64, on: Date, )`

 The burn posting an expiry or a cancellation writes: `debit Promo /
 credit PromoExpiry`, a net-zero move out of the spendable pool that can
 never return to refundable money (issue #609). `burn_key` names the
 event — `promo-expire:<lot>` or `promo-cancel:<lot>` — so a replayed
 pass posts the same entry once. Runs inside the caller's transaction
 beside the lot's own close, so the burn and the row update commit or
 roll back together.

### `wallet/promo.rs::reclassify_grants`

Parameters: `(&self)`

 The one-time pool migration (decision D1): moves the unspent remainder of
 historical grants out of `Liabilities:Wallet` into `Equity:Bonus` with a
 single `debit Wallet, credit Bonus` entry under `RECLASS_KEY`.

 `grants` counts the settled credits on Wallet that pair with an Adjustments
 debit — top-ups pair with Cash instead, so money the user paid in is never
 misread as granted. The amount moved is
 `clamp(grants - settled wallet outflow, 0, wallet balance)`: the
 draw-bonus-first convention applied retroactively, so granted money counts
 as spent before purchased money and what survives of it is grants minus
 everything the wallet ever paid out, bounded by what it still holds.

 Idempotent and self-marking: the entry's fixed key makes a second run a
 no-op, which is what makes a failed first pass safe to retry on the next
 `open`. Runs from `open` — the migration is lazy, each ledger reclassifying
 itself the first time it is opened under the two-pool model. Returns
 whether an entry was written. The move is a
 rebalancing between pools — the settled_spend_since read excludes the key,
 and the bills page never lists it (it has no pending, cash or adjustments
 posting, so `classify` has no kind for it).

### `wallet/promo.rs::migrate_legacy_bonus`

Parameters: `(&self)`

 The one-time promo migration (issue #609): moves the aggregate bonus
 pool's *unreserved* balance into a `legacy_migration` promo lot, so the
 historical grants the two-pool reclassification parked in `Equity:Bonus`
 become a lot like every other — the ledger balance moves `debit Bonus /
 credit Promo`, a net-zero rebalancing between two spend-first pools.

 Only the *available* part of the bonus pool migrates: a hold taken
 before this build keeps its pending debit on Bonus, and its settlement
 still releases and charges through that pool — so the migration moves
 `settled + pending-net`, leaving the exact amount the in-flight
 reservations may still draw. The lot the remainder lands in never
 expires (`expires_at NULL`), and its `source_ref` is the tenant id, so
 the unique lot anchor and the fixed entry key both make a rerun a
 no-op. Returns whether a lot was written.

### `wallet/credit.rs::repay_credit`

Parameters: `( &self, key: &str, minor: i64, on: Date, )`

 Repays the credit line and nothing else: cash in, credit-line balance
 restored, the wallet and bonus pools untouched.

 This is the posting a purpose-scoped invoice repayment makes — an order
 exists to settle a drawn receivable, so the whole amount books against
 `CreditLine` and none of it can become spendable wallet balance or a
 granted pool. A `top_up` cannot stand in for it: the top-up's own rule
 credits whatever exceeds the draw to the wallet, which is exactly the
 cash a repayment purpose must never grant.

 The amount is capped at what is drawn: a repayment larger than the
 outstanding debt has nothing to settle, so it is refused rather than
 booking the excess into a pool the purpose forbids. The repay figure is
 read under the credit lock, serialized with `set_credit_limit` and every
 other repaying write, so a stale read can under-pay, never over-credit
 the line past its limit.

 The entry replays under `key`: a crash between the append and the order's
 fulfillment write leaves a committed repayment the retry finds through
 `Self::repay_replay`, and a raced copy of the same repayment reads the
 drawn figure under the same lock.

 # Errors

 [`WalletError::InvalidInput`] for a non-positive amount or one over the
 drawn debt; [`WalletError::Conflict`] when `key` is taken by a different
 entry; storage failures surface as [`WalletError`].

### `wallet/credit.rs::lock_credit_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, )`

 Serialize repayments and limit changes before acquiring the append lock.

### `wallet/credit.rs::repayment_receipt_in`

Parameters: `( &self, connection: &mut sqlx::PgConnection, key: &str, minor: i64, )`

 Verify the original repayment and raw key on the caller's connection.

### `wallet/credit.rs::repay_credit_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, key: &str, minor: i64, on: Date, )`

 Credit-only repayment in the caller's audited transaction.

### `wallet/credit.rs::repay_replay`

Parameters: `( &self, stored: &StoredEntry<SCALE>, minor: i64, key: &str, )`

 Answers for a key that already has a committed repayment entry: the
 stored receipt when it is the repayment being asked for — a cash debit
 and a credit-line credit of the same amount, nothing reaching the
 spendable pools — and the key-reuse conflict when the entry is anything
 else, including a top-up that split part of the same amount to wallet.

### `wallet/request_correction.rs::correction_source_in`

Parameters: `( &self, tx: &mut Transaction<'_, Postgres>, organization: Uuid, source: Uuid, )`

 Read and verify pure purchased-credit funding and cumulative correction.

### `wallet/request_correction.rs::append_request_correction_in`

Parameters: `( &self, tx: &mut Transaction<'_, Postgres>, correction: Uuid, source: &RequestCorrectionPreview, request: &RequestCorrectionInput, actor: Uuid, on: Date, )`

 Append a correction after source/remaining checks under the append lock.

### `wallet/plan.rs::nonplan_refund_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, refund: Uuid, cash: i64, wallet: i64, on: Date, )`

 Retain complete refund Cash and its proven original Wallet allocation.
 The source owner holds the ledger append lock and commits its effect.

### `wallet/plan.rs::nonplan_refund_restitution_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, refund: Uuid, minor: i64, revision: &str, on: Date, )`

 Restore a proven historical wrong-source debit without another Cash leg.

### `wallet/plan.rs::source_account`

Parameters: `(&self, path: &str)`

 Resolve an original-source account against this wallet's registered chart.
 Canonical entry hashes bind account IDs rather than database path labels.

### `wallet/plan.rs::nonplan_dispute_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, dispute_id: Uuid, loss: i64, wallet_minor: i64, on: Date, )`

 Retain complete chargeback Cash outflow and only the proven Wallet part.
 The caller holds the source and ledger locks; no CreditLine debt is invented.

### `wallet/plan.rs::nonplan_chargeback_correction_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, dispute: Uuid, cash_minor: i64, wallet_minor: i64, on: Date, )`

 Compensate old false Cash plus confirmed loss without reopening CreditLine.
 Original retained Wallet funds only the independently bounded actual loss.

### `wallet/plan.rs::plan_journal_accrual_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, journal_id: &uuid::Uuid, charges_minor: i64, discount_minor: i64, promo_minor: i64, on: Date, )`

 The accrual a closing period's journal books: charge lines
 `debit Receivables / credit PlanFees`, discounts `debit Discounts /
 credit Receivables`, promo coverage `debit Promo / credit Receivables`
 — one entry per journal, keyed `plan-journal/<id>/accrual`, inside the
 caller's transaction so the journal row, its lines and the postings
 land or roll back together.

 `charges_minor` is the sum of the charge kinds (base fee, overage, tax);
 `discount_minor`/`promo_minor` are positive magnitudes of the credit
 legs. `promo_minor` must not exceed what the promo pool settles — the
 caller clamps it, `FundedReservations` is the backstop.

 A zero-leg journal (a free plan's 0-total close) posts nothing and
 returns `None` — an entry cannot carry an empty amount set.

### `wallet/plan.rs::plan_prepay_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, order_id: &uuid::Uuid, minor: i64, on: Date, )`

 The prepayment a fulfilled `planPeriod` order books for the period it
 authorizes: `debit Cash / credit UnearnedPlanFees` — deferred revenue,
 not yet the receivable the period close will post. Keyed
 `payment-order/<order>/prepay`; replay-idempotent like every order leg.

### `wallet/plan.rs::plan_prepay_settle_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, journal_id: &uuid::Uuid, minor: i64, on: Date, )`

 Reclassifies prepayment into the receivable a closing journal opened:
 `debit UnearnedPlanFees / credit Receivables` up to what the journal
 still owes. Keyed `plan-journal/<id>/prepay-settle` — one journal
 consumes prepayment exactly once.

### `wallet/plan.rs::legacy_plan_refund_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, entry_id: Option<Uuid>, )`

 Reads the actual legacy refund legs, never inferring cash from a mutable
 journal state. Only the old Discounts/Cash-or-Receivables shape qualifies.

### `wallet/plan.rs::plan_source_credit_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, key: &str, path: &str, )`

 Original source credits, read through this transaction's snapshot.

### `wallet/plan.rs::plan_source_debit_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, key: &str, path: &str, )`

 Actual debit allocation in a source-linked entry.

### `wallet/plan.rs::plan_source_minor_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, key: &str, path: &str, direction: &str, )`

Private implementation helper; preserves the containing workflow policy and does not choose an arbitrary client template.

### `wallet/plan.rs::plan_journal_prepaid_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, journal_id: Uuid, )`

 The original prepayment allocation, retained even after a buggy refund
 lowered a journal's mutable settled counter.

### `wallet/plan.rs::plan_order_chargebacks_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, order_id: Uuid, )`

 Actual chargeback cash entries tied to this order, including a crash
 after posting and before its dispute row became terminal.

### `wallet/plan.rs::plan_refund_cash_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, allocation: &crate::PlanRefundRecovery, old: Option<&crate::plan_refunds::LegacyPlanRefund>, on: Date, )`

 Post the desired cash allocation minus its retained legacy legs. The
 exception debit is explicit reconciliation suspense, never customer debt.

### `wallet/plan.rs::plan_daily_recognition_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, key: &str, minor: i64, on: Date, )`

 Release one completed service day's original deferred fee to income.

### `wallet/plan.rs::invoice_correction_accrual_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, journal: Uuid, earned: i64, deferred: i64, on: Date, )`

 Open a corrected fee's receivable without consuming predecessor cash.

### `wallet/plan.rs::plan_daily_void_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, journal: Uuid, earned: i64, deferred: i64, receivable: i64, collected: i64, on: Date, )`

 Reverse exact v2 net earned/deferred amounts without moving Cash.

### `wallet/plan.rs::plan_usage_correction_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, correction: &crate::PlanUsageCorrection, on: Date, )`

 Remove proven duplicated plan revenue, reducing only original open debt
 and retaining already collected excess as payable. Cash never moves.

### `wallet/plan.rs::plan_journal_dispute_recharge_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, journal_id: &Uuid, dispute_id: &Uuid, cash_minor: i64, receivable_minor: i64, payable_minor: i64, on: Date, )`

 Record the full observed chargeback cash. Only original collected funds
 restore debt; a voided bill draws its payable and excess is review suspense.

### `wallet/plan.rs::statement_cash_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, key: &str, inflow: bool, cash: i64, receivable: i64, payable: i64, suspense: i64, on: Date, )`

 Exact statement payment/return Cash and its original AR/payable allocation.

### `wallet/plan.rs::plan_journal_void_in`

Parameters: `( &self, tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, journal_id: &uuid::Uuid, charges_minor: i64, discount_minor: i64, promo_minor: i64, settled_minor: i64, journal_paid: bool, on: Date, )`

 The reversal a staff void posts: every line's leg reversed in one entry
 — `debit PlanFees / credit Receivables` for the charge sums,
 `debit Receivables / credit Discounts` and `debit Receivables / credit
 Promo` for the credit legs, so the journal nets to zero and no history
 is rewritten. On a `paid` journal the receivable is already zero, so the
 settlement unwinds to `RefundPayable` instead — what the customer is
 owed back. `paid` selects between the two shapes.

### `wallet/plan.rs::promo_settled_in`

Parameters: `( &self, conn: &mut sqlx::PgConnection, )`

 The promo pool's settled balance — the bound a `promo_credit` journal
 line is clamped to before the accrual posts.
