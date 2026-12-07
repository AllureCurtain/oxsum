# Remaining work during the merge hold — 2026-12-07

Refs #1329 and #744. Audited main `0bbf2f05` and acceptance code head
`1ddcd6fc`; the latter passed required PR CI
[47790613487](https://github.com/AllureCurtain/oxsum/actions/runs/47790613487).
PR #1330 stays draft and unmerged at the user's explicit instruction. The hold
does not prevent isolated implementation, review or branch-image rehearsals.
Final release certification still requires a merged source and cannot be
completed by relabeling branch evidence.

## Confirmed software follow-ups

| Priority | Work | Evidence and completion boundary |
| --- | --- | --- |
| First | [#1331](https://github.com/AllureCurtain/oxsum/issues/1331): embedded application origins | `Application` sends management and inference through one transport; quickstart uses separate listeners. A two-listener local fixture reproduced inference reaching management with HTTP 404 and zero gateway requests. Add explicit separate origins, durable retry binding, credential separation and a deployment-shaped regression. |
| Next | [#1332](https://github.com/AllureCurtain/oxsum/issues/1332): provider/recovery rehearsal compatibility | The bounded-provider and artifact-recovery helpers still launch only oxsum, send inference to its management URL and construct legacy ledger origins. The provider helper also starts its fresh database without invoking migration. Update lifecycle/proofs and execute fixture-only acceptance before any external certification. |
| Next | #744: commercial and authority browser journeys | Re-run staff enrollment/revocation, two customer sale schedules, checkout pending/confirmation, refunds, paid-plan renewal/expiry, postpaid statements and financial reconciliation through the intended customer/finance/support roles. Existing domain coverage and historical browser results do not establish current-image acceptance. |
| Next | #1329/#744: complete locale and responsive coverage | Check all newly delivered surfaces in English/Chinese at desktop and 390px, including empty/error/loading/retry states. The receipt heading contains incorrect Chinese wording; some receipt prose and admin/supplier operations remain English. Locale key parity alone cannot detect hardcoded text or poor translations. |
| Maintenance | #1327/#1328: coordinated metrics dependency upgrade | Their exact-head Clippy logs fail because both `metrics` 0.24 and 0.25 appear and `PrometheusRecorder` implements a different `Recorder` trait. Review these as a coordinated compatibility change, then verify metric registration/export. Do not treat either isolated bump as ready. |

The embedded integration suite currently uses `crate::support::app`, which
attaches `tests/support/dataplane.rs` and forwards inference to the real gateway
behind the same origin. This proves useful financial behavior but hides the
deployment-origin gap. The independent two-listener reproduction used unchanged
Python application code, synthetic credentials and temporary SQLite state;
there was no real provider, payment or product database. It created a customer
and key on the management fixture, then observed the ask request on that same
listener. The separate gateway received zero requests. This is a topology
reproduction, not a full production acceptance run.

The provider/recovery findings are a source audit, not executed candidate
failures. `rehearse-artifact-recovery.py:Runtime.start` has no gateway child;
its `gateway()` caller uses the management base. The bounded provider helper
reuses this runtime and retains `oxsum/ledgers/<tenantId>` plus a top-level price
binding check. The fresh Cala restore completed in #1330 used a private Compose
rehearsal, so it does not close these maintained-tool compatibility gaps.

## Current journey coverage

| Contract journey | Current evidence | Remaining acceptance |
| --- | --- | --- |
| J01–J02 first run and owner setup | Original image setup UI; source frontend repairs; local demo/examples | Repaired original-image full onboarding and its documented command path |
| J03–J04 supply and sale | One UI-configured channel/model and 1.2 markup publication | Rotation/probes/denials, in-flight pinning, two distinct customer schedules and edit conflicts |
| J05–J08 payment, consent, staff, first call | UI invitation/redemption, one customer, local whole/SSE and immediate receipts | Actual checkout events, recipient negative cases, finance/support lifecycle and fully entitled zero-wallet usage |
| J09–J12 commercial cycles | Earlier implementation/integration evidence | Current customer/finance/support refund, plan, postpaid and reconciliation browser cycles |
| J13 independent verification | Two current-image proofs, 16 offline SDK checks; original browser WASM positive/negative | Broader current exported formats and scope/tamper matrix, using retained trust inputs |
| J14 exact artifact | Main full CI green; latest candidate failed examples; PR repair CI green | After merge hold lifts: merged-SHA full CI, complete candidate bundle, original-image replay, offline/online bundle validation |
| J15 capacity/soak | Historical local D09: 19.262 completed/s, zero drift | Native Linux 4-vCPU/8-GiB reference, >=20/s and <100 ms p95 overhead, actual eight-hour/fairness run |
| J16 recovery | Fresh Cala restore retained two proofs; one new call settled | Maintained current-artifact rehearsal, compatible upgrade/rollback and timing/drain evidence; legacy conversion stays unsupported |
| J17 independent adoption | Pilot materials exist | Two actual participants, one portal operator and one embedded integrator |
| J18 embedded application | Financial tests through combined test origin; topology gap reproduced | #1331 plus a current-image external application cycle and offline receipt verification |

## External prerequisites and deliberate deferrals

- **#740 providers:** select exact model/protocol scenarios, available credentials
  and a new explicit budget before real requests. DeepSeek's existing allowance
  is exhausted at 5/5. Fixture validation of the repaired harness can proceed.
- **#741 collection:** current primary PSP sandbox capture, delivered callback,
  fulfillment and refund need the merchant environment. Live-money evidence is
  a separate authorized action. Newly added payment/chain implementations need
  clearly scoped external evidence before being described as certified.
- **#742 endurance:** supply the declared native Linux environment. A short
  Mac/emulated result cannot close the eight-hour gate or change its target.
- **#745 pilots:** obtain two independent participants and their environments;
  internal agents or author-operated fixtures cannot substitute.
- **#746 publication:** select the artifact, version and destination separately
  after acceptance. No release, npm publish, registry push or live upgrade is
  part of the current merge hold.

#1311's original Phase-1 text and #1232's browser migration scope need a
completion-criteria review against merged #1312 and its evidence. Their open
state does not mean those implementations are absent. The standalone Solana
Node signing example is explicitly outside the browser Kit migration in its
README. Do not create a second migration merely from the old issue title.

#1048 Hyperswitch deployment and #1117's full on-chain vault direction are
deliberate deferrals, not prerequisites for the selected first operator journey.
Direct Stripe remains the accepted primary payment route. Broader collection
features can retain explicit unsupported/uncertified boundaries.

Dependency PRs #1325 and #1326 have successful latest CI runs
[47730205774](https://github.com/AllureCurtain/oxsum/actions/runs/47730205774) and
[47730446922](https://github.com/AllureCurtain/oxsum/actions/runs/47730446922).
Their older cancelled runs left failed roll-up entries; those must not be
confused with the actual current metrics compilation failures in
[#1327](https://github.com/AllureCurtain/oxsum/actions/runs/47730484842) and
[#1328](https://github.com/AllureCurtain/oxsum/actions/runs/47730497397).
All remain unmerged. Separate review and relevant validation still apply.

## Recommended order

First repair the two deployability/tooling gaps in separate issue worktrees,
then complete the commercial/authority/locale branch-image journeys while
independent reviews proceed. Reuse valid unchanged tests; do not repeatedly run
the entire workspace to produce more counts. Keep external gates visible and
prepare their reproducible commands without spending or contacting anyone.
When the user lifts the merge hold, integrate only reviewed green changes and
freeze one merged candidate for the final artifact and external checks.
