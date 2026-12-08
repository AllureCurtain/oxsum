# Commercial and authority portal acceptance

Issue #1335, December 8, 2026. This is isolated development evidence against
management image `0bbf2f056eca67256e9553b0bc6fff1884ebcd77`, its separate pinned
Agentgateway and the repaired Vite frontend in this PR. The amd64 image ran
under local Docker on macOS. It came from an unsuccessful candidate workflow;
it is **not a certified release bundle or an exact merged candidate**.

## Journeys and evidence boundaries

| Journey | Execution and observed result |
| --- | --- |
| Owner and staff enrollment | Owner setup/login, finance invitation, invitation acceptance and finance login used browser controls. Email delivery was unchecked. Finance could view payment controls; staff management remained owner-only. |
| Role changes and revocation | Owner API changed the same actor to support, then revoked it. Browser reload showed support navigation without finance controls. Support staff-list read and the revoked actor's business read returned 403. The repaired context-error screen offered working retry, language switch and logout in English and Chinese. |
| Separate customer terms | API setup created two disposable customers and distinct sale books. Two actual requests traversed the separate local Agentgateway into a synthetic supplier. Rates were 1,000,000 and 2,000,000 minor/million tokens; actual recorded charges were **96 and 192 minor**, capped by the reservation. Supplier-reported usage was 100 input/50 output; these are not uncapped 150/300-minor settlements. Bill descriptions retain different sale digests and entry hashes. |
| Top-up | Customer browser created a 10 USD pending order. The intentionally unavailable local-test SDK demonstrated a checkout error without credit. HMAC-signed local `payment_succeeded` and identical replay both returned 200. Fulfillment moved available funds from **99,999,904 to 109,999,904 minor** exactly once. |
| Refund | Customer browser requested a refund; owner browser approved it with a reason. Signed local refund success and replay both returned 200. Refund became succeeded, refundable remainder became zero, and available funds returned to **99,999,904 minor**. |
| Paid renewal | Browser reviewed the exact 1,000,001-minor fee, selected the local Hyperswitch test route and created a 1.01 USD order. Signed success/replay fulfilled it once, adding exactly period index 1 from **December 7, 2026 to January 7, 2027 UTC**. Available wallet funds stayed **99,999,904 minor**. Original periods, accounting snapshots and effects were unchanged. |
| No renewal | The second customer showed renewal due in English and Chinese. It retained exactly its original period and received no new quota. This is controlled-clock preparation, not an elapsed-month observation. |
| Monthly credit | The controlled domain fixture posted an original November usage charge of **101,000,000 minor**, drawing **1,000,192 minor** of wallet credit, then generated a draft. Owner browser reviewed and issued it with 30-day terms, due **January 7, 2027 UTC**, and recorded a clearly labeled synthetic offline repayment for **1,000,192 minor**. The statement became paid; outstanding and current credit used both became zero. No bank payment was made or received. |
| Reconciliation | Owner browser requested a booking-date run for November 1–December 8. The date inputs needed native DOM value/change dispatch after the browser helper did not update React state; the initial empty-date request was refused and retained for retry, then edited. The completed run verified **71/71 sources and 77/77 entries**; all six compared financial totals matched. Its three open `missing_cost` exceptions correctly retain unavailable supplier costs for the local requests. No exception was waived and no financial history was repaired. |

Reconciliation covers billed, collected, earned, deferred, receivable and
refund figures within its declared source scope. It explicitly excludes usage,
funding, discounts, actual service delivery and provider costs, among other
fields retained in `reconciliation-results.json`. It is not complete business
accounting or a supplier-cost certification.

## Controlled preparation

`prepare-fixture.rs.txt` is the source of a temporary ignored in-crate test.
It used the existing test-only `activate_plan_period_at` seam to create both
original periods at **November 7, 2026 08:29:38.5975 UTC**, ending December 7
at 00:00 UTC. Their policy-2 immutable accounting inputs were created with
those original bounds. Initial payment events were normalized test events;
the subsequent browser renewal used actual signed HTTP webhook intake.
Production domain calls recognized/closed the old periods. The original
past-month wallet hold/settlement and usage row were also created through
domain APIs. No Cala table, immutable posting or historical bound was edited.

The temporary module and its `lib.rs` wiring were removed after preparation.
To reproduce, use a fresh, owned, explicitly migrated database, provision the
two local customers/merchant, and supply a private JSON file with
`databaseUrl`, `secret`, `merchantId`, `versionId`, `ownerSession`,
`customers` (each with `organizationId`/`tenantId`) and `output`.
Copy the retained source to `crates/core/src/commercial_browser_fixture.rs`,
wire it under `cfg(test)` and run only its ignored library test with
`OXSUM_COMMERCIAL_FIXTURE_INPUT` pointing at that private file. Never commit
that input or run preparation again against the same customer history.
The browser sequence above then exercises the ordinary server APIs.

## Repairs and visual inspection

- A failed non-401 context read now replaces indefinite loading or cached
  authority with a retry/sign-out screen.
- Order details refresh fulfillment on the fulfilled transition and remove
  stale checkout controls/errors. Plan fulfillment names entitlement
  activation instead of incorrectly claiming wallet credit.
- Monthly repayment invalidates the separate customer credit-terms query;
  the previous card retained its pre-payment borrowing amount.
- Order/refund/business state labels, plan guidance and the Chinese proof
  heading use the locale catalogue. Unknown enum values and raw proof text
  remain verbatim. This is not a whole-product translation audit; unrelated
  supplier-import controls still have English copy.
- Customer statement/order tables keep exact amounts and labels on one line
  in local horizontal scrolling at 390px.

The retained screenshots cover finance/support, revoked-session error,
refund completion, renewal, expiry, monthly review/payment and reconciliation.
Desktop and 390×844 English/Chinese views were inspected; the final narrow
renewal, expiry, monthly and reconciliation views had document width 390px.
Evidence fields and wide tables scroll within their own regions. Earlier
error screenshots are explicitly named `before`; the final screenshots reflect
the relevant repairs. SDK error rendering does not establish a real PSP widget
or external payment certification.

## Validation and cleanup

- Frontend production build passed.
- Contract/security/locale checks: **17 passed**.
- Existing session-surface, plan-standing and credit-input regressions:
  **9 passed**. These support the changed surfaces; they do not substitute for
  the recorded live browser transitions.
- Pinned formatting and `git diff --check` passed. No production Rust changes
  remain; no additional full-workspace run was needed for this frontend PR.
- `python3 check-evidence.py` verifies original plan-row preservation, one
  chained renewal, no expiry renewal, unchanged renewal wallet balance,
  exactly-once top-up/refund, zero monthly debt and scoped reconciliation.
- TaskSpace 28 was finished with no kept pages. TaskSpace 27 from the earlier
  session no longer existed when work resumed. Only this rehearsal's Compose
  project, volumes and Vite listener are cleaned up; open PR worktrees remain.

`manifest.json` hashes retained files and the changed frontend sources.
Credentials, invitation tokens and raw browser network logs are excluded.
All providers/PSP events in this run were local fixtures. The prior real-provider
budget remains 5/5; this work consumed zero additional real calls. No real
payment, publication, deployed-service upgrade or merge occurred. External
gates #740/#741/#742/#744/#745/#746 remain open.
