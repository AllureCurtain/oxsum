# Operator launch execution ledger

## Current checkpoint (2026-12-07)

Main is `0bbf2f056eca67256e9553b0bc6fff1884ebcd77` (#1324). Since the
December 3 checkpoint, #1312 merged the Agentgateway data plane, ExtProc v2,
multi-cloud channels and browser Solana Kit migration. #1314–#1320 delivered
the source quickstart and commercial-v2 backend; #1321–#1324 connected the
catalog, client setup, margin/pricing, multi-rail collection and request drawer
to the portal. #1311 and #1232 remain open records; implementation presence
does not by itself settle their remaining acceptance/scope.

Full CI [47647146488](https://github.com/AllureCurtain/oxsum/actions/runs/47647146488)
passed on that exact SHA. The new
[candidate attempt 47779706574](https://github.com/AllureCurtain/oxsum/actions/runs/47779706574)
failed its fresh-install developer examples gate; manifest/bundle production
was skipped. The examples still called the management listener for inference
after the data-plane split. Its image passed the image smoke but is a diagnostic
artifact from a failed candidate, not a certified release bundle. The older
December 3 green bundle cannot certify the newly merged implementation.

The [current acceptance report](evidence/operator-acceptance-20261207.md)
records owner/customer portal setup, redemption funding, whole/SSE calls through
Agentgateway, independent proofs and fresh Cala backup/restore. Two original
calls charged 120 minor units each; the restored database preserved both proofs
and a new call charged 120, ending at available 999,640 and reserved zero.
Local fixtures and a source frontend are explicitly separated from checks on
the original candidate image. The follow-up repairs the example/demo gateway
lifecycle, Stripe method serialization, default 1.2 multiplier validation and
drawer stacking. Fifty-eight maintained-example assertions, the streamed demo,
focused regressions and frontend checks passed locally.

#1329 and #744 stay open. After protected integration, freeze the merged SHA,
run executed full CI and the candidate workflow on that SHA, validate its whole
bundle, then repeat the repaired portal journeys on the original image. Full
J01–J18 coverage, including plan/refund/team and remaining localization, is not
claimed. Current recovery covers a fresh Cala database with retained keys;
there is no legacy financial-history conversion.

#740 real-provider certification, #741 provider/payment/chain certification,
#742 native Linux 4-vCPU/8-GiB endurance, #745 two independent pilots and #746
publication/deployment remain open. DeepSeek's allowance is still **5/5 used**;
no further provider attempt or real payment occurred. At this checkpoint GitHub
has no Release; four unrelated dependency PRs (#1325–#1328) remain open.

The subsequent [remaining-work audit](evidence/remaining-work-20261207.md)
reproduced the embedded example's separate-origin failure (#1331) and identified
stale provider/recovery rehearsal assumptions (#1332). These are implementable
software gaps, not external credential blockers. PR #1330 remains a draft under
the user's explicit merge hold; its code head `1ddcd6fc` passed required CI
47790613487. The audit/docs follow-up does not change the tested code. There
are now 15 open issues; the two new issues define separate minimal repair PRs.

## Previous checkpoint (2026-12-03)

PRs #1301, #1303, #1306, #1307 and #1309 are merged. The relay includes
native/Rig/Agentgateway comparison and opt-in shared Chat aliases across OpenAI
and Anthropic. `OXSUM_CHAT_RELAY=true` enables the documented text/tool subset
under legacy terms; local fixtures do not certify real-provider interoperability.

The frozen candidate is `822127369a5cf019317b8e4315bc3678824b828a` (#1309).
Full CI 47023517483 passed on that exact SHA, including engine conformance and
all heavy integration stages. Candidate workflow 47026649386 passed all nine
gates; the complete bundle validated offline and online. The loaded amd64 image
config ID is `sha256:f264c1cd8bd2626fbace85a9a37dc23564f1c6de1643fb54f9cfb0d0d472bd9a`,
SDK `verify-oxsum-bill@0.1.0`, runtime schema `0151_channel_model_aliases`.
This supersedes the pre-Cala November candidate and the preliminary `14c3ade2`
candidate. #1309 repaired the separate embedded acceptance command's stale test
target and legacy-only consumer helper; the complete command now passes.

[Candidate evidence](evidence/candidate-82212736-acceptance.md) records actual
frontend owner setup, shared-alias whole/SSE/tool calls, exactly-once charges,
external scoped wallet consumption with a local signed payment event, offline
SDK/browser proof checks and fresh Cala backup/restore. The five original calls
charged 70 minor total with no replay charge or remaining holds. Restored entry
bytes/hashes matched; new calls settled normally. This is scoped candidate-image
acceptance, not completion of all J01–J18 journeys. API configuration does not
count as the full UI setup journey; plan/refund/team and full localization
acceptance remain. Current Cala installations require a fresh database; November
recovery evidence cannot certify conversion from legacy history.

#1307 closes #1304's tooling: an eight-hour profile, open-loop load counts,
production workers and durable per-customer checkpoints. The local D09 run
offered 6,000 calls and completed 5,875, with 118 capacity skips and seven scheduler
skips, zero request failures and zero final drift. Its 19.262/s completion rate
(including drain) misses 20/s; [evidence](evidence/endurance/README.md). #742
still needs native Linux 4-vCPU/8-GiB hardware and actual eight-hour/fairness
certification. The current Mac and 3.8-GiB Docker VM do not qualify; the optional
Windows/WSL host was unreachable on this check.

DeepSeek's durable ledger is **5/5 attempts used**, last used 2026-11-20
07:47 CST (2026-11-19 23:47 UTC); earlier 4/5 statements below are historical.
No further provider call was made. #740 real-provider certification, #741 full
payment certification, #744 remaining candidate journeys, #745 independent
pilots and #746 publication/deployment remain open. Next actions and precise
limits are retained in the candidate evidence; no launch-complete claim follows.

## Previous checkpoint (2026-11-15)

Main is [`8cca80a2`](https://github.com/AllureCurtain/oxsum/commit/8cca80a2efcbfd9f2b5ad809a7d0f536dbc0fd9a) (merge of [#1219](https://github.com/AllureCurtain/oxsum/pull/1219), 2026-11-14). This supersedes the 2026-11-12 checkpoint below, which recorded main at `d4232c7d`.

**Software queue.** There are no open pull requests. [CI](https://github.com/AllureCurtain/oxsum/actions/runs/43610120866) and [Release image](https://github.com/AllureCurtain/oxsum/actions/runs/43610120822) on `8cca80a2` completed successfully. The Solana top-up rail ([#1117](https://github.com/AllureCurtain/oxsum/issues/1117) Option A) and its hardening follow-ups are on main, including #1127–#1131, #1139–#1154, #1174–#1189, [#1207](https://github.com/AllureCurtain/oxsum/issues/1207)/[#1208](https://github.com/AllureCurtain/oxsum/pull/1208), [#1209](https://github.com/AllureCurtain/oxsum/issues/1209)/[#1210](https://github.com/AllureCurtain/oxsum/pull/1210), [#1211](https://github.com/AllureCurtain/oxsum/pull/1211), and [#1212](https://github.com/AllureCurtain/oxsum/issues/1212)/[#1213](https://github.com/AllureCurtain/oxsum/pull/1213). CI improvements [#1217](https://github.com/AllureCurtain/oxsum/pull/1217), [#1218](https://github.com/AllureCurtain/oxsum/pull/1218) and [#1219](https://github.com/AllureCurtain/oxsum/pull/1219) are also on main: locale and schema-inventory checks run pre-merge; `scripts/setup-dev.sh` installs the pinned nightly rustfmt and enables `.githooks`; mold/sccache downloads retry; `.dockerignore` excludes `**/node_modules`; intermittent settlement tests wait on a wall-clock deadline; the heavy tier runs pre-merge on pull requests that touch crates, migrations, Cargo files, toolchain/nextest config or `ci.yml` (or that carry the `ci:heavy` label), and a `heavy-tier` roll-up job reports on every event, including when the tier is skipped.

**Correction to the 2026-11-12 text.** Conservation umbrellas [#768](https://github.com/AllureCurtain/oxsum/issues/768), [#779](https://github.com/AllureCurtain/oxsum/issues/779) and [#829](https://github.com/AllureCurtain/oxsum/issues/829) were closed as completed on 2026-11-12; they are not open.

**Remaining owner issues are external or directional, not pending software integration.**

- [#744](https://github.com/AllureCurtain/oxsum/issues/744) N18 final candidate acceptance — **re-frozen 2026-11-15 at `8dface36`** (full-tier CI [43665157037](https://github.com/AllureCurtain/oxsum/actions/runs/43665157037), release-candidate [43666706400](https://github.com/AllureCurtain/oxsum/actions/runs/43666706400), all nine gates passed, bundle validated offline and online; image `sha256:026d55cf…`, `verify-oxsum-bill@0.1.0`, schema 0139). J01–J14, J16 and J18 were re-run on that image and pass at the candidate-image / local-fixture tier; J07 confirms the #1072 fix — [evidence](evidence/candidate-8dface36-acceptance.md). `cc16bb8f` is superseded. J15 (declared-hardware capacity + 8h soak) and J17 (two independent pilots) remain external blockers; real provider/PSP tiers stay under #740/#741.
- [#742](https://github.com/AllureCurtain/oxsum/issues/742) N16 — a local darwin-arm64 rehearsal exists; it is uncertified on the declared 4-vCPU/8-GiB Linux environment. The 82.* host measured 3.6 GiB RAM ([#1048](https://github.com/AllureCurtain/oxsum/issues/1048)).
- [#745](https://github.com/AllureCurtain/oxsum/issues/745) N19 — kits are integrated; two external participants are absent.
- [#746](https://github.com/AllureCurtain/oxsum/issues/746) N20 — publication and deployment remain unselected and unauthorised. The last `deploy.yml` run was 2026-11-01 on `bc34ea6c`, not current main.
- [#740](https://github.com/AllureCurtain/oxsum/issues/740) N14 — DeepSeek whole/SSE certified on `cc16bb8f`; the 2026-11-12 ledger recorded the budget at 4/5 attempts (not re-verified since); other matrix rows remain.
- [#741](https://github.com/AllureCurtain/oxsum/issues/741) N15 — Stripe test-mode top-up was certified 2026-11-11; Airwallex remains blocked on the provider side; live payment is excluded.
- [#725](https://github.com/AllureCurtain/oxsum/issues/725) is the program umbrella; [#622](https://github.com/AllureCurtain/oxsum/issues/622) T31 holds the same external gates.
- [#1048](https://github.com/AllureCurtain/oxsum/issues/1048) Hyperswitch on 82.* is deferred (RAM).
- [#1117](https://github.com/AllureCurtain/oxsum/issues/1117) remains open as the direction record: Option A is implemented; Option B (full on-chain vault) is not started.

Issue closure alone does not certify journeys or release artifacts. No launch-complete or publication claim follows from this checkpoint.

## Previous checkpoint (2026-11-12)

[Verified integration and acceptance checkpoint](evidence/acceptance-checkpoint.md)
supersedes pending-integration and provider-budget statements in the historical
log below. **All 25 PRs the 2026-11-11 checkpoint recorded as open are now
merged** (#975–#1029); post-merge work through #1057 is also on main at
`d4232c7d`. N00/N01/N02/N07/N08 owner issues are closed; the remaining open owner
issues hold only journey/external/candidate gates, not pending software
integration. Issue closure alone does not certify journeys or release artifacts.

Monthly credit approval, inspection, atomic issuance, repayment and staff-verified
payment are integrated in #1005/#1008/#1010/#1012/#1014/#1016 with browser
evidence on merged heads. Quota/price, consent/delivery, dispute outcomes,
journal correction, reconciliation dates, complimentary binding, credential
isolation, sale pricing/locale and provider rotation/status repairs are
integrated in #977/#979/#980/#982/#985/#987/#989/#991/#993/#995/#996/#1020–#1026/#1029.
Invoice reissue apply is integrated in #1030; Stripe refund recovery in #1049;
Airwallex TLS cap and deposit-refund recovery in #1042/#1043; sale gating and
effective-window repairs in #1055/#1056/#1057.

Finance comparison verified 15 source and 20 ledger entries with six equal totals
and four explicit missing-cost exceptions. The provider budget is 4/5 attempts
reserved state after candidate certification consumed attempts 3–4/5 (2/5
remaining, 16,896 CNY millionths reserved, 52 estimated usage). The complete
actual PSP certification, reference soak and independent pilots remain
unperformed. The checkpoint retains their requirements.

Thirteen merged worktrees and nine superseded local branches were removed on
2026-11-12; the journal records their identities. Conservation umbrellas
#768/#779/#829 were closed as completed on 2026-11-12; they are not open. (Corrected 2026-11-15.)

## Historical execution log

Updated: 2026-11-10 (Asia/Shanghai). Owner: this task. Umbrella: [#725](https://github.com/AllureCurtain/oxsum/issues/725).

Updated: 2026-11-11 (Asia/Shanghai). Owner: this task. Umbrella: [#725](https://github.com/AllureCurtain/oxsum/issues/725).

Read this file on every resume, then reconcile actual main, worktrees, issues/PRs, CI and the persistent provider budget before proceeding. The [accepted contract](CONTRACT.md) preserves every N/R/J requirement; the [baseline evidence](evidence/baseline.md) distinguishes observed results from pending candidate acceptance.

### Historical state snapshots

- #997 implements staff-authorized monthly wallet credit terms, separately from
  plan receivable caps. Atomic ledger/terms/audit, exact historical replay,
  permission and single-connection tests passed, alongside bilingual desktop/mobile
  browser success, lost-response retry and rejected-shrink correction. One complete
  workspace run passed 2,261 cases with the known #975 bundle-upgrade fixture failure;
  that exact test passed with the pending repair. [Evidence](evidence/customer-credit-terms.md).
  Independent review/protected integration, monthly statement management/payment
  and final-candidate acceptance remain.

- #1007 implements bounded Business monthly statement inspection with separate
  bilingual customer UI, immutable rows, exact recorded money and fresh authority.
  27 related + five final focused tests and 2,260 workspace cases passed; the known
  #975 bundle-upgrade fixture is the sole baseline failure. Browser 20+2 pagination,
  bilingual detail/mobile and read-side-effect checks passed. [Evidence](evidence/monthly-statement-reads.md).
  Independent review/integration and #1006 monthly issuance/repayment remain.

- #1007 implements bounded Business monthly statement inspection with separate
  bilingual customer UI, immutable rows, exact recorded money and fresh authority.
  27 related + five final focused tests and 2,260 workspace cases passed; the known
  #975 bundle-upgrade fixture is the sole baseline failure. Browser 20+2 pagination,
  bilingual detail/mobile and read-side-effect checks passed. [Evidence](evidence/monthly-statement-reads.md).
  Independent review/integration and #1006 monthly issuance/repayment remain.

- #1013 repairs deployment monthly repayment before staff portal reuse: period
  cap, credit-only cash, FIFO standing/events and source-bound audit are atomic;
  exact paid retry retains its original entry. Baseline HTTP failure reproduced;
  2,266 full workspace cases and seven final fault/concurrency regressions passed,
  with strict core/server Clippy and contract/format checks. Independent review,
  protected integration and #1006 staff reference/portal acceptance remain.
  [Evidence](evidence/monthly-payment-atomic.md).

- #1015 completes the staff monthly payment implementation on prerequisites #1012
  and #1014: shared verified references across all three manual receipt sources,
  atomic credit-only cash/FIFO/audit, original paid replay and current authority.
  2,284 full-workspace cases passed before the final manual-order extension; all
  52 final affected cases and strict core/server Clippy passed afterward. Actual
  Chinese/English desktop/mobile, lost-response exact retry, duplicate refusal,
  Support boundary and customer paid/balance acceptance passed. Browser space
  and local listener are closed. Independent review, protected integration and
  final candidate remain; provider budget is unchanged.
  [Evidence](evidence/monthly-staff-repayment/README.md).

- #1007 implements bounded Business monthly statement inspection with separate
  bilingual customer UI, immutable rows, exact recorded money and fresh authority.
  27 related + five final focused tests and 2,260 workspace cases passed; the known
  #975 bundle-upgrade fixture is the sole baseline failure. Browser 20+2 pagination,
  bilingual detail/mobile and read-side-effect checks passed. [Evidence](evidence/monthly-statement-reads.md).
  Independent review/integration and #1006 monthly issuance/repayment remain.

- #1013 repairs deployment monthly repayment before staff portal reuse: period
  cap, credit-only cash, FIFO standing/events and source-bound audit are atomic;
  exact paid retry retains its original entry. Baseline HTTP failure reproduced;
  2,266 full workspace cases and seven final fault/concurrency regressions passed,
  with strict core/server Clippy and contract/format checks. Independent review,
  protected integration and #1006 staff reference/portal acceptance remain.
  [Evidence](evidence/monthly-payment-atomic.md).

- #960 records integrated `ac7bb191` customer browser readiness, explicit free
  terms, successful local SSE call and immediate offline WASM proof with
  wrong-hash rejection. [Evidence](evidence/first-call-browser/README.md). Paid
  collection/commercial/team/candidate acceptance remains distinct.

- #901 personal customer model/sale/sample funding readiness is implemented on
  `feat/customer-serving-readiness`, locally integrating pending dependency
  PRs #910/#911/#913. Focused core/HTTP, strict changed-crate Clippy and frontend
  checks and 2,182 complete workspace cases passed; browser execution is blocked
  by the missing prior task space, as recorded
  in [evidence](evidence/customer-serving-readiness.md). Independent approval
  and protected main integration remain; no provider call occurs on the read.
- #946 records isolated development browser acceptance on `98238b38` for fresh
  owner setup, public profile, provider/model, exact published customer prices,
  collection conversion, customer invitation/verification, staff roles and mobile
  layouts. Observed staff-preview failure is repaired in #950 (2,191 full checks,
  strict Clippy and original-link browser retry); section reload is repaired in
  #956. Further checkout/commercial/embedded browser and final candidate gates
  remain. [Evidence](evidence/browser-acceptance/README.md).
- The persistent provider allowance is **4/5 attempts**, with 33,792 CNY millionths
  reserved and 104 millionths conservative peak-rate usage estimate. #944/#945
  retain the two completed DeepSeek development scenarios and the candidate
  re-certification consumed attempts 3-4/5 on `whole-candidate`/`sse-candidate`.
  Historical 0/5 entries below are superseded; no provider call was made during #946.

- #909 implements the immediate receipt slice of #901: scoped successful
  accounting reads, exact private verification links and no closed-report
  prerequisite. 2,156 workspace checks and 59 final affected checks passed;
  strict core/server/web Clippy, contract/frontend and real browser/WASM
  positive/negative checks passed. Independent review/integration remain.
  [Evidence](evidence/first-call-receipt.md). The model/key/funding slice remains #901.

- #848 independently compares captured financial sources with verified official
  postings and retains immutable attempts and explicit exclusions. Twenty-two
  new source/fault cases, 49 related core/upgrade checks, seven HTTP checks and
  2,098 complete workspace tests passed; changed-crate strict Clippy, frontend
  and independent review passed. Protected integration remains; N11/J12 browser
  and exact-candidate conservation remain separate.
  [Evidence](evidence/independent-reconciliation.md).
- #849 atomic funded/free admission integrated in PR #892 (`7e2c6216`), with
  post-merge CI `42558914887` green. #854 cancellation, #859 team deletion and
  #875 evidence budgeting remain before complete customer readiness. #894's
  focused-validation policy integrated in PR #895 (`397d07b0`).
- #869 bounded provider tooling integrated in PR #871 (`2c2a739d`); actual
  provider development exercise #944 passed whole/SSE with 2/5 attempts,
  CNY0.016896 retained reservations and CNY0.000052 peak-rate usage estimate.
  [Evidence](evidence/deepseek-development.md). #872 portal/embedded pilot
  kits integrated in PR #874 (`e36d4303`); actual independent participants and
  J17 results remain absent.

- Main CI `42550669522` on `134a4aae` exposed concurrent evidence descriptor
  publication failing the statement-scope unique index. #891 repairs both scope
  indexes while retaining deterministic identity and immutable bytes. Five
  focused core checks, core-only strict Clippy and independent source review
  passed; integrated in PR #893 (`dcd226c6`).
  [Evidence](evidence/evidence-publication-race.md).

- #876 repairs clean offline consumer scope and raw JSON, requires separate
  price/sale verdicts and connects consistency to the retained bill head. Eight
  packed-SDK/transport groups and v13/v14/v2 export rejection matrices passed;
  independent review passed; integrated in PR #889 (`5d70ef34`). Candidate acceptance remains.
  [Evidence](evidence/offline-evidence-scope.md).

- Main CI `42498733548` on `23b6547` exposed an early cancellation in the real
  payment-worker fixture. #850 waits for durable fulfillment before stopping the
  worker; 19 payment checks, strict Clippy and independent review passed.
  Integrated in PR #852 (`5dc49dc`); included in the 1,995-check #838 combined run.
  [Evidence](evidence/payment-worker-completion.md).

- #846 implements the N21 stable application/account foundation in
  `.worktrees/application-accounts` (`feat/application-accounts`), including exact
  provisioning/archive and rotated-credential metering replay. Contract and
  frontend checks passed; migration 0114 follows integrated 0113 on `b3eb063a`.
  The 39 core and 13 HTTP PostgreSQL checks passed, zero skipped; the full suite
  passed 2,003 tests with six existing opt-ins skipped. Strict Clippy and final
  independent review passed; PR #855 integrated as `42b80a24`. [Evidence](evidence/application-accounts.md).
  Owner portal #853 integrated in PR #857 (`8f92546d`); full embedded J18 remains pending.

- Current integration checkpoint: `e53e303a`, including #838 daily accounting, #835 checkout routing,
  #843 actor-scoped business readiness, #840 non-plan chargeback cash and #850
  durable payment-worker test completion. Earlier `8a51109` includes required green checks and
  independent review for #821 historical usage compensation, #823 model/routing
  UI, #825 diagnostics, #832 safe backup/restore, #834 merchant settings, #836
  financial statement review, #837 atomic dispute resolution and #839 real
  development-artifact recovery. CI acquisition repairs #824/#830 are integrated.
  Earlier bullets retain their historical evidence; #809/#811/#818/#819/#820/#826
  are integrated software, with browser/candidate acceptance still separate.
- #835 integrated in PR #844 (`23b6547`): explicit per-rail merchant selection,
  safe customer choices and retained-version checkout retry; 1,948 full workspace
  checks, strict Clippy and independent review passed. Browser/PSP acceptance remains. Remaining main
  software includes #777 debt repayment, #848 runtime
  independent reconciliation, #841/#842 refund/legacy cash repairs, customer
  N09 readiness and full N21 embedding.

- Starting baseline: `0314cbd3d5439adbc904a327a8e16704b344a0af`. Latest reconciled integrated source: **`e35e557`** after repair PRs #797, #798, #804, #807, candidate promotion #806, API authority #808, refund conservation #812, digest deployment #813 and settled-usage repair #815. Local and remote main matched at the repair checkpoint; #697 and #724 remain complete.
- All **26 PRs** in the initial operator-launch batch are merged. [The integration checkpoint](evidence/integration-reconciliation.md) lists their actual merge commits. No PR from that batch still awaits integration; historical review-pending entries below describe their earlier checkpoints.
- Bundle replay/history repair [#797](https://github.com/AllureCurtain/oxsum/pull/797) (`04e4bec`), statement-prepayment repair [#798](https://github.com/AllureCurtain/oxsum/pull/798) (`c97e5f7`) and checkout descriptions [#804](https://github.com/AllureCurtain/oxsum/pull/804) (`465061d`) are integrated after required PR checks and source review. [Payment evidence](evidence/payment-replay-regressions.md), [statement evidence](evidence/statement-prepayment-once.md), [checkout evidence](evidence/checkout-authority-docs.md).
- The complete non-fail-fast local run on `c97e5f7` passed 1,871 tests, failed five and skipped nine existing opt-in/known-defect tests. Main [CI 42451016182](https://github.com/AllureCurtain/oxsum/actions/runs/42451016182) also failed integration shards. The original repaired paths passed; the remaining migration/inventory/refund-fixture/journal-order failures are repaired under [#805](https://github.com/AllureCurtain/oxsum/issues/805). PR [#807](https://github.com/AllureCurtain/oxsum/pull/807) integrated these repairs as `4c9f20e`. Its [evidence](evidence/integrated-regressions.md) records the repaired combined gate: **1,877 passed, zero failed, nine existing opt-in/known-defect skips** before submission. Main CI [42455448333](https://github.com/AllureCurtain/oxsum/actions/runs/42455448333) on `4c9f20e` and [42456337788](https://github.com/AllureCurtain/oxsum/actions/runs/42456337788) on `0b06184` subsequently completed successfully; this is not an assertion that conditional engine checks executed. No candidate acceptance follows from a fast PR or path-filtered run.
- N00, N01, N02, N07 and N08 owner issues are closed; the other 17 unit issues remain open. Issue closure and merged implementation do not certify complete journeys. N07/N08 still need browser acceptance, and all new software needs final candidate validation.
- Daily revenue recognition/reporting passed the complete #838 validation in PR #851; independent runtime reconciliation #848, explicit statement repayment, customer readiness, full embedded lifecycle and final candidate acceptance remain. Model/routing and merchant setup/selection software are integrated. Image promotion, digest deployment and original SDK publication tooling are integrated (#806/#813/#816), with local real-npm evidence; no public publication has been performed. H1–H6 repairs, historical compensation #809 and lifecycle locking #811 are integrated; their original checkpoints remain in the dated history below. [Forward-usage evidence](evidence/plan-usage-once.md).
- Candidate **`cc16bb8f`** is frozen as of 2026-11-11. After the merge-storm repairs, main required two fixes before a candidate could gate: a `timestamptz` µs-vs-ns test assertion (#1032) and the `verify-examples` conditional-skip gate (#1033). Full-tier CI [42951039071](https://github.com/AllureCurtain/oxsum/actions/runs/42951039071) on `cc16bb8f` passed all twelve jobs including engine conformance and process-shared, then release-candidate [42953183423](https://github.com/AllureCurtain/oxsum/actions/runs/42953183423) passed every gate (fmt/clippy/libDocTests/wasm/frontend/consumer/examples/image/smoke) and emitted the v2 manifest: image `configId sha256:7c8938ce…`, `verify-oxsum-bill@0.1.0`, all SHA256SUMS. This supersedes historical run [42338752086](https://github.com/AllureCurtain/oxsum/actions/runs/42338752086) on `813c788`. The freeze is software validation only — J01–J16/J18 acceptance against the built image, real-provider/PSP certification and publication remain separate verdicts. Provider budget is **4/5 attempts, CNY0.033792 reserved, CNY0.000104 peak-rate usage estimate** after the candidate whole/SSE re-certification consumed attempts 3-4/5.
- Continuation follows the user's November 8 instruction: repair the integrated regressions and stale records first, then finish one focused issue through checks, PR and normal protected merge before allowing a backlog to accumulate. Independent work may proceed in parallel; heavy Cargo jobs share one serialized build slot. Required protection and actual validation are never bypassed.
Verified local/remote main is `5285fc0b3bc825b0707bba675ea5d1ff0efa903d`.
[Integration status](evidence/integration-status-november-nine.md) records the
GitHub merge identities checked for #914. Earlier dated entries below remain
historical evidence, not current pending-integration claims.

- Independent reconciliation #848 is integrated in PR #896 (`a60e14ca`),
  retaining 2,098 workspace passes and independent review. Browser/candidate
  N11/J12 conservation remains.
- Gateway admission #849, cancellation boundary #854 (PR #897, `b20934c4`),
  team deletion #859 (PR #902, `bbbcd154`) and bounded evidence #875
  (PR #904, `1f00c5bf`) are integrated. #905–#907 repair exact regression
  fixtures through current main.
- Application account/key lifecycle #846/#866 and owner grant forms are
  integrated. Application entitlement/model/sale reads are PR #910; verified
  human linking, scoped checkout/evidence, signed notifications and the clean
  external application remain #747.
- Forward non-plan loss #840, exact refund cash/recovery #841 (PR #868,
  `f3802d5e`) and historical chargeback recovery #842 (PR #903, `070cf4be`)
  are integrated. #829/#779 remain open pending an explicit acceptance audit;
  this status edit does not certify them. Named partial/full statement repayment
  #777 remains implementation work.
- Personal immediate receipt PR #911 and funding primitive PR #913 are
  submitted; #901 model/sale/checklist completion is in progress. Guardrail
  whole-response flat-fee repair PR #908 is also submitted. PRs #908/#910/#911/
  #913 have required CI green but no independent approval; the approval gate
  remains unsatisfied. No protection is bypassed.
- Provider/model and merchant editors/checkout selection are integrated in
  #823/#834/#844. Complete browser journeys remain. Development-artifact
  upgrade/restore/rollback #833 integrated in PR #839 (`8a51109c`); final
  candidate rehearsal and reference capacity remain.
- Main CI `42596801912` on `5285fc0b` passed its executed jobs. This is not an
  exact full-CI/engine candidate acceptance. No new candidate is frozen or
  published. Complete software and all applicable artifact gates before release.
- Bounded provider tooling and pilot kits are integrated (#871/#874). Provider
  activity remains **0/5 attempts, CNY 0**. Genuine PSP credentials and two
  independent pilot participants remain absent; no live payment, external contact,
  paid cloud, public publication or existing-service upgrade was performed.
- The user authorized deleting useless merged worktrees. Thirty-eight merged
  worktrees were removed; active dependent work and detached regression baselines
  were retained. Branch refs were retained. Shared build output is not a task
  worktree and was kept.

## Task graph

Status describes implementation: `planned`, `in_progress`, or `integrated`. `integrated` means the listed implementation is on main; it does **not** mean browser, journey, external or candidate acceptance passed. The next-action column and R/J tables retain those gates. Commit identifiers below are merge commits; individual evidence files preserve their original development SHA and environment.

| Unit / owner issue | Depends on | Implementation status | Integrated PR / commit | Remaining software, evidence and next action |
| --- | --- | --- | --- | --- |
| N00 [#726](https://github.com/AllureCurtain/oxsum/issues/726) — Rebaseline and execution contract | baseline | integrated | [#749](https://github.com/AllureCurtain/oxsum/pull/749) / `8df5cdc` | Contract and R/J ownership adopted; keep current status synchronized after every integration. |
| N01 [#727](https://github.com/AllureCurtain/oxsum/issues/727) — Current product claims | N00 | integrated | [#767](https://github.com/AllureCurtain/oxsum/pull/767) / `03f21e9` | Current documentation aligned; maintain claims alongside each new implementation. [Evidence](evidence/current-product-claims.md). |
| N02 [#728](https://github.com/AllureCurtain/oxsum/issues/728) — Runnable demo and first run | N00 | integrated | [#751](https://github.com/AllureCurtain/oxsum/pull/751) / `4618446`; [#772](https://github.com/AllureCurtain/oxsum/pull/772) / `dd945d7` | Local exact settlement/offline tamper and isolation checks passed. Rerun the clean first-run journey on the candidate. [Demo](evidence/current-demo.md); [isolation](evidence/example-isolation.md). |
| N03 [#729](https://github.com/AllureCurtain/oxsum/issues/729) — Owner setup, profile and settings | N00 | integrated | [#750](https://github.com/AllureCurtain/oxsum/pull/750) / `4f45c89`; [#758](https://github.com/AllureCurtain/oxsum/pull/758) / `8169ef0`; [#771](https://github.com/AllureCurtain/oxsum/pull/771) / `8a9df3c` | Owner/profile/settings development browser evidence integrated in #958, including reload repair #956. Complete fresh candidate J02 remains. |
| N04 [#730](https://github.com/AllureCurtain/oxsum/issues/730) — Provider/channel administration | N03 | integrated; **closed 2026-11-12** | [#755](https://github.com/AllureCurtain/oxsum/pull/755) / `a78ae04` | Acceptance audit closed the unit on integrated evidence: UI-configured provider reloads, OLD1→NEW2 secret rotation without readback (masked tails only; sole-credential removal refused), a working route serving a pinned in-flight SSE stream across removal/repoint, and staff credential-add 403 denial — [provider-rotation-browser](evidence/provider-rotation-browser/README.md). Real-provider certification stays under N14. |
| N05 [#731](https://github.com/AllureCurtain/oxsum/issues/731) — Sale books and customer terms | N04 | integrated | [#775](https://github.com/AllureCurtain/oxsum/pull/775) / `89c59e9` | Sale software integrated in #775. Distinct-customer and pinned in-flight browser evidence is PR #995; bilingual sale fix #996 passed desktop/mobile reacceptance, including retained feedback language repair. Review/integration and candidate J04 remain. |
| N06 [#732](https://github.com/AllureCurtain/oxsum/issues/732) — Merchant setup and readiness | N03 | in_progress | [#762](https://github.com/AllureCurtain/oxsum/pull/762) / `db2dca8` | Pinned stack and persistence/local dummy payment/refund checks passed. #831 merchant setup UI integrated in PR #834 (`0ea3ef3d`); #835 explicit checkout selection integrated in PR #844 (`23b6547b`); HTTPS SDK/automatic callbacks remain; real PSP certification is N15. [Evidence](evidence/hyperswitch-sandbox.md). |
| N07 [#733](https://github.com/AllureCurtain/oxsum/issues/733) — Customer invitation and registration | N03 | integrated | [#781](https://github.com/AllureCurtain/oxsum/pull/781) / `392fe74` | Invitation/local SMTP/registration implementation integrated; browser invitation and registration evidence recorded in #958. Final candidate J06 remains. |
| N08 [#734](https://github.com/AllureCurtain/oxsum/issues/734) — Staff invitation and roles | N03 | integrated | [#782](https://github.com/AllureCurtain/oxsum/pull/782) / `ab39dde` | Staff authority integrated; preview/consent repair #950 and Finance/Support invitation, role and revocation browser evidence recorded in #958. Final candidate J07 remains. |
| N09 [#735](https://github.com/AllureCurtain/oxsum/issues/735) — Readiness and first bill | N03–N08; N10 outcomes | in_progress | [#845](https://github.com/AllureCurtain/oxsum/pull/845) / `df4ad4f` | Business/customer readiness and receipt/funding implemented through #916 with #910/#911/#913 integrated. Actual 2/5 to 5/5 readiness, zero-wallet/free call and offline WASM evidence is #961. Complete candidate J02/J08 remains. |
| N10 [#736](https://github.com/AllureCurtain/oxsum/issues/736) — Commercial journeys and repairs | N05–N09; N11 financial policy | in_progress | [#761](https://github.com/AllureCurtain/oxsum/pull/761) / `c9297d7`; [#764](https://github.com/AllureCurtain/oxsum/pull/764) / `c7926fe`; [#766](https://github.com/AllureCurtain/oxsum/pull/766) / `90a25ea`; [#778](https://github.com/AllureCurtain/oxsum/pull/778) / `8cf0794`; [#780](https://github.com/AllureCurtain/oxsum/pull/780) / `c79a588`; [#784](https://github.com/AllureCurtain/oxsum/pull/784) / `65e8b07` | Statement debt sources/repayment and financial repairs integrated through #953. Portal corrections #980/#982 and monthly operations #1005/#1008/#1010/#1012/#1014/#1016 are integrated. Invoice reissue apply is integrated in #1030. Bundle purchase/return and paid-plan activation/cancel evidence is #974; policy-2 renewal/change/cancel/expiry evidence is #1022 with guidance/mobile repairs #1020/#1021. Final J09–J12 candidate journeys remain. |
| N11 [#737](https://github.com/AllureCurtain/oxsum/issues/737) — Daily revenue and reconciliation | N00; #779 integration | in_progress | [#783](https://github.com/AllureCurtain/oxsum/pull/783) / `2e11e9b`; [#784](https://github.com/AllureCurtain/oxsum/pull/784) / `65e8b07` | Daily recognition/evidence #851 and independent source comparison #896 integrated. Finance browser comparison in #985 verifies 15 sources/20 entries and six monetary totals, with four missing-cost exceptions retained. Exact-candidate conservation remains. |
| N12 [#738](https://github.com/AllureCurtain/oxsum/issues/738) — Independent evidence delivery | N09–N11 | integrated; **closed 2026-11-12** | #858 | Retained-head WASM verification integrated in PR #861 (`b67a2d3b`); period/statement portal #863 integrated in PR #865 (`cbabfafd`); complete discoverable retained trust/evidence flows and genuine candidate exports verified offline with rejection matrix. |
| N13 [#739](https://github.com/AllureCurtain/oxsum/issues/739) — Artifact promotion and deployment | N00 | integrated; **closed 2026-11-12** | [#753](https://github.com/AllureCurtain/oxsum/pull/753) / `1cc5e0a` | Byte/provenance gate and original config/layer promotion integrated (#806 / `0b06184`), with isolated registry transport checks passed. #810 explicit digest deployment/runtime evidence and compatible rollback are integrated in #813 (`941434a`); 16 focused tests passed. #814 original SDK publication integrated in #816 (`45a833e`), with 11 checks and real npm loopback-registry byte/lifecycle/conflict/redirect rehearsal passed. Actual candidate publication/runtime/rollback acceptance remains; an isolated digest-deploy/rollback rehearsal against the frozen `cc16bb8f` candidate image passed 2026-11-11 — the loaded archive's `org.opencontainers.image.revision` matched the source SHA, `--check-config`/`--migrate-only`/`--detach` landed `/readyz ready (0131_invoice_corrections)` and `/api/v1/version` `{gitSha cc16bb8f, version 0.1.0, schemaVersion 0131_invoice_corrections}` exactly as the manifest records, a local-registry push supplied a real `sha256:` digest and a deploy-by-digest + same-schema rollback returned to the retained `cc16bb8f` artifact with the same three version fields. This ran the real candidate image under `linux/amd64` emulation on the operator host; it is not a verified-candidate `deployment_plan` (that still needs authorized GHCR provenance) and not live service authority. [Gate](evidence/candidate-format.md); [promotion](evidence/candidate-image-promotion.md); [deployment](evidence/candidate-digest-deploy.md); [SDK publication](evidence/candidate-sdk-publication.md). |
| N14 [#740](https://github.com/AllureCurtain/oxsum/issues/740) — Selected real-provider certification | N04,N05,N12 | in_progress | — | #869 bounded current-authority guard and isolated artifact runner passed boundary tests and local whole/SSE/offline rehearsal. Tooling integrated in PR #871 (`2c2a739d`); #944 executed whole/SSE on frozen development source `1e3dc087`, both HTTP 200 with exact settlement and offline proofs. The candidate re-certification ran whole/SSE on frozen `cc16bb8f` under `-candidate`-tagged scenarios, both HTTP 200 with exact settlement and offline proofs. Budget is 4/5 attempts after the candidate consumed attempts 3-4/5; other matrix rows remain. [Development](evidence/deepseek-development.md) / [candidate](evidence/deepseek-candidate.md) evidence. |
| N15 [#741](https://github.com/AllureCurtain/oxsum/issues/741) — Primary PSP certification | N06,N10,N12 | in_progress | — | Real Airwallex cloud-demo credential verified live (account `dfdf8e44…`, hosted-page-only). Order→real-provider-intent leg certified 2026-11-11: two deposits bound to live `api-demo` PaymentIntents (`int_sgpvfdzq7ho1vp8fsls` `REQUIRES_PAYMENT_METHOD`, `int_sgpvdzck4ho1vrm6mzz` provider-`CANCELLED`). Two surfaced defects **fixed**: #1040 — `ProviderHttp` now caps `api-demo.airwallex.com` at TLS 1.2 per destination (merchant-scoped Airwallex calls reach it directly; PR [#1042](https://github.com/AllureCurtain/oxsum/pull/1042) `c0861153`); #1041 — Airwallex deposit-refund recovery adapter + `refund.settled`/`refund.failed`/`payment_dispute.requires_response` event normalization (PR [#1043](https://github.com/AllureCurtain/oxsum/pull/1043) `c5bff175`; Stripe deferred). Capture/webhook **still blocked at provider side**: `checkout-demo` hosted page renders blank (captcha-gated SPA), zero `payment_intent.*` events in `merchant_event_inbox` (no reachable webhook endpoint; `/webhooks` config → "Insufficient permissions"). Sandbox not production; live payment excluded. [Evidence](evidence/airwallex-sandbox.md). **Stripe rail certified the missing leg 2026-11-11** on test mode (`acct_1UTw4r1WfAYEIQ1B`, livemode `false`): the `82.*` deployment got `OXSUM_STRIPE_SECRET_KEY`+`OXSUM_STRIPE_WEBHOOK_SECRET` on the same image digest (`--pull never`, env change only, no binary promotion); endpoint `we_1UaWo21WfAYEIQ1BislYKRen` → `/api/v1/webhooks/stripe` subscribed to `checkout.session.completed`/`expired`. `POST /topups/stripe` minted a real Checkout session, a `4242…` hosted payment cleared it, Stripe signed+delivered `checkout.session.completed` (`evt_1UaWrF1WfAYEIQ1BGsnmb1Qe`, `payment_status=paid`), and deposit `771eddea` went `pending→credited` with `received_minor=5000000` + ledger `entry_id 36cda362` — full capture→webhook→credited certified. Stripe refund recovery stays `UnknownRefund` (deferred scope; `charge.refunded`/dispute not consumed, endpoint trimmed). [Evidence](evidence/stripe-sandbox.md). |
| N16 [#742](https://github.com/AllureCurtain/oxsum/issues/742) — Capacity, fairness and soak | Stable N04–N12,N21 | in_progress | [#773](https://github.com/AllureCurtain/oxsum/pull/773) / `81c1500` | Local capacity/soak rehearsal 2026-11-11 (darwin arm64, 12-core/24-GiB host — NOT the declared 4-vCPU/8-GiB environment). `soak.sh` harness retargeted to the aggregate `server` test binary. Default dev workload passed: 100 req, 0 failures, 0 drift, 0 open holds, conservation exact. `--d09` workload passed on this host: 1000 accounts / 10,000 keys / 1000 ledger schemas / 100 concurrent streams / 300 s; 5923 requests, 0 failures, admitted 19.74/s, completed 19.42/s; TTFT p50 22 ms / p95 67 ms / p99 227 ms, overhead-upper-bound p95 90 ms; accounting conservation exact — 5923 ops all `succeeded`, charged 41461 = expected, **0 open holds, 0 reserved minor, 0 balance drift**. D09's ≥20/s and <100 ms p95 targets are approached locally but remain **uncertified off the declared hardware**; the eight-hour soak requires the declared environment and is out of scope here. Preserve D09 thresholds. |
| N17 [#743](https://github.com/AllureCurtain/oxsum/issues/743) — Diagnostics, upgrade and restore | N13; final after N16 | integrated; **closed 2026-11-12** | — | #819 diagnostic endpoint/collector integrated in #825 (`22e2ad7`), with final eight Rust and ten loopback CLI checks passed. #827 private backup/restore integrated in #832 (`8d18170`). #833 development-artifact upgrade/drain/separate restore/same-schema rollback and three offline old/new proof sets integrated in PR #839 (`8a51109c`). **Candidate-adjacent development-artifact rehearsal 2026-11-11 passed** — `rehearse-artifact-recovery.py` with three distinct native binaries: old `844d3176` schema 0130 (bin `9de572eb…`), current/frozen candidate `cc16bb8f` schema 0131 (bin `5ab73110…`), compatible rollback `fa9d65fe` schema 0131 (bin `67cef897…`), SDK `verify-oxsum-bill-0.1.0.tgz` (`a3ce6672…`). Drain 286 ms → upgrade 0130→0131 migrate 1129 ms (credential reused, signing key retained) → separate-database backup/restore (signing identity preserved) → compatible same-schema rollback (0 reserved) all landed; old + restored-old + restored proof bundles verified offline via the candidate SDK (0 network fetches, tampered inputs rejected). Native binaries = development-artifact evidence, NOT final-candidate provenance; the image/digest gate remains. [Runtime evidence](evidence/artifact-recovery.md). [Diagnostic evidence](evidence/operator-diagnostics.md). |
| N18 [#744](https://github.com/AllureCurtain/oxsum/issues/744) — Final integrated candidate | N01–N17,N21 | in_progress | candidate run [43666706400](https://github.com/AllureCurtain/oxsum/actions/runs/43666706400) / `8dface36` | Re-frozen 2026-11-15 at `8dface36` (supersedes `cc16bb8f`): full-tier CI [43665157037](https://github.com/AllureCurtain/oxsum/actions/runs/43665157037) green incl. engine/process-shared/solana-e2e, nine manifest gates passed, v2 bundle validated offline+online (image `sha256:026d55cf…`, `verify-oxsum-bill@0.1.0`, schema 0139). J01–J14/J16/J18 re-run on the candidate image at the candidate-image/local-fixture tier — [evidence](evidence/candidate-8dface36-acceptance.md). J15 and J17 remain external; final manifest verdict pending them. |
| N19 [#745](https://github.com/AllureCurtain/oxsum/issues/745) — Two independent operator pilots | N18 + participants | planned | — | #872 portal/embedded kits, exact-candidate intake and participant result template integrated in PR #874 (`e36d4303`). Actual two outsiders are absent; no contact or pilot run has occurred. Internal agents cannot supply J17 evidence. [Kits](pilots/README.md). |
| N20 [#746](https://github.com/AllureCurtain/oxsum/issues/746) — Selected publication/deployment | N18 + action authority | planned | — | Complete tools and isolated rehearsal. Public registry/package/release publication and existing-service upgrades remain unperformed under this run. |
| N21 [#747](https://github.com/AllureCurtain/oxsum/issues/747) — Embedded application integration | N03,N05–N07,N10–N12 | integrated; **closed 2026-11-12** | [#786](https://github.com/AllureCurtain/oxsum/pull/786) / `f9f637d`; [#791](https://github.com/AllureCurtain/oxsum/pull/791) / `d2b12ab`; `test/j18-candidate` | Account/key/entitlement, consent, scoped wallet/bundle/plan/statement checkout, original-byte evidence, signed notifications and durable external application integrated through #943/#949. Browser consent/receiver evidence is #977. 2026-11-11 candidate rehearsal: the full `app.py` journey ran against the frozen `sha-cc16bb8f` image on local provider/payment stubs — owner bootstrap→channel/price/terms/merchant/route/app/ten-scope credential all over `business/*` HTTP→signup→key→checkout→signed-webhook fulfillment→ask (40 minor, no provider spend)→trust→receipt→planPeriod→paid statement→publish→evidence→archive→lost-response idempotent replay (one charge)→offline verify PASS×3 on the candidate's own SDK tarball→wrong-namespace/revoked/after-archive refusals. Recorded as an **isolated candidate rehearsal**, not J18 certification — clean-consumer, real-notification-stack and exact-candidate adoption gates remain. |

### Historical repair checkpoints (superseded by current checkpoint)

| Issue | Worktree / branch | State | Completion boundary |
| --- | --- | --- | --- |
| [#793](https://github.com/AllureCurtain/oxsum/issues/793) | `.worktrees/payment-replay-regressions` / `fix/payment-replay-regressions` | integrated #797 | Bundle replay and historical upgrade checks repaired; combined regression gates passed. |
| [#795](https://github.com/AllureCurtain/oxsum/issues/795) | `.worktrees/statement-prepayment-once` / `fix/statement-prepayment-once` | integrated #798 | Closing prepayment applies once; fully covered statements become paid; renewal remains separate from older debt. |
| [#794](https://github.com/AllureCurtain/oxsum/issues/794) | `.worktrees/launch-progress-reconciliation` / `docs/launch-progress-reconciliation` | integrated #796 | Initial integration reconciled; each new unit maintains current progress. |
| [#803](https://github.com/AllureCurtain/oxsum/issues/803) | integrated PR #815 (`e35e557`) | closed | Forward once-only wallet/credit usage repair validated and integrated; 69 focused and 1,899 workspace passes, all H1–H6 active. |
| [#809](https://github.com/AllureCurtain/oxsum/issues/809) | integrated PR #821 (`68b3441`) | closed | Explicit source-proven historical correction integrated; 1,912 full and 60 final combined checks passed. |
| [#811](https://github.com/AllureCurtain/oxsum/issues/811) | integrated PR #817 (`1ebb7e41`) | closed | Plan statement lifecycle serialization integrated; six controlled and 53 combined checks, strict Clippy and independent review retained. |
| [#820](https://github.com/AllureCurtain/oxsum/issues/820) | integrated PR #836 (`6c03cf1`) | closed | Atomic financial void and aggregate dunning integrated; 1,937 full and 66 final focused checks passed. |

| [#843](https://github.com/AllureCurtain/oxsum/issues/843) | `.worktrees/business-readiness` / `feat/business-readiness` | integrated #845 | Authoritative business setup facts and role-aware UI; 1,950 full workspace tests and 25 focused checks, strict Clippy, contract/frontend build and independent review passed on `d0ea03c`. PR #845 integrated as `df4ad4f`. [Evidence](evidence/business-readiness.md). Customer readiness remains separate. |
| [#849](https://github.com/AllureCurtain/oxsum/issues/849) | PR #892 / `7e2c6216` | integrated | 23 targeted, 248 related and 2,070 complete workspace checks passed; strict Clippy and source review passed. Post-merge CI `42558914887` green; #854/#859/#875 remain before customer readiness. [Evidence](evidence/funded-call-admission.md). |
| [#854](https://github.com/AllureCurtain/oxsum/issues/854) | integrated PR #897 (`b20934c4`) | closed | Cancelled-plan boundary quota repair integrated; focused PostgreSQL and independent review evidence retained. |
| [#859](https://github.com/AllureCurtain/oxsum/issues/859) | integrated PR #902 (`bbbcd154`) | closed | Team deletion and reassignment admission serialization integrated; controlled monetary and quota-funded races included. |

The six older retained worktrees listed in the [checkpoint](evidence/integration-reconciliation.md) contain no tracked edits; their corresponding work has integrated. Check ownership and dependents before removing them. Their presence does not represent six unfinished feature implementations.

## Requirement ownership

These verdicts are final integrated requirement acceptance, not implementation status. All remain pending until their full mapped journeys pass; partial development evidence is recorded below.

| Requirement | Unit issue ownership | Journeys | Verdict |
| --- | --- | --- | --- |
| R01 | N01/#727, N02/#728, N03/#729 | J01 | pending |
| R02 | N03/#729, N08/#734, N09/#735 | J02,J07 | pending |
| R03 | N04/#730 | J03 | pending |
| R04 | N05/#731 | J04 | pending |
| R05 | N06/#732, N10/#736, N15/#741 | J05,J09 | pending |
| R06 | N07/#733 | J06 | pending |
| R07 | N09/#735 | J02,J08 | pending |
| R08 | N10/#736, N11/#737 | J09–J12 | pending |
| R09 | N12/#738, N18/#744 | J13 | pending |
| R10 | N13/#739, N18/#744, N20/#746 | J14 | pending |
| R11 | N14/#740, N15/#741 | J05,J08,J09 | pending |
| R12 | N16/#742, N17/#743 | J15,J16 | pending |
| R13 | N19/#745 | J17 | pending |
| R14 | N21/#747 | J18 | pending |

## Journey evidence

| Journey | Accountable unit issues | Current tier / verdict | Evidence / next action |
| --- | --- | --- | --- |
| J01 | N01/#727, N02/#728 | local development passed; candidate pending | [Demo](evidence/current-demo.md) and [example isolation](evidence/example-isolation.md) passed their declared scope; repeat clean first run against the final artifact. |
| J02 | N03/#729, N09/#735 | candidate-image browser passed (local fixtures) | 2026-11-12 candidate run on frozen `cc16bb8f` image: owner setup, business console and readiness checklist exercised through the real portal — [candidate-journeys](evidence/candidate-journeys/README.md) J02 row. Development-tier earlier pass in [owner-browser-setup](evidence/owner-browser-setup.md). |
| J03 | N04/#730 | candidate-image browser passed (local fixtures) | 2026-11-12 candidate run: loopback channel approved through the UI, secret rotated AAAA→BBBB and the served call logged the new bearer — [candidate-journeys](evidence/candidate-journeys/README.md) J03 row; prior HTTP rotation evidence in [provider-rotation-browser](evidence/provider-rotation-browser/README.md). |
| J04 | N05/#731 | candidate-image browser passed (local fixtures) | 2026-11-12 candidate run: draft published, customer book assigned, override scheduled, preview resolves exact book/version/schedule — [candidate-journeys](evidence/candidate-journeys/README.md) J04 row; pinned in-flight terms evidence in [sale-browser](evidence/sale-browser/README.md). |
| J05 | N06/#732, N15/#741 | candidate-image browser passed (local fixture PSP); real PSP pending | 2026-11-12 candidate run: top-up order `36d6af06` provider-pending → fulfilled on signed `payment_succeeded` (`evt_accept_pay_0001`, applied) — [candidate-journeys](evidence/candidate-journeys/README.md) J09 row covers the same checkout leg. Genuine PSP verdict remains N15. |
| J06 | N07/#733 | candidate-image browser passed (local SMTP) | 2026-11-12 candidate run: invitation mailed via local Mailpit, reserved invite accepted, key shown once, open-registration toggled and restored to invite-only — [candidate-journeys](evidence/candidate-journeys/README.md) J06 row. |
| J07 | N08/#734 | candidate-image browser passed; defect #1072 filed | 2026-11-12 candidate run: Finance/Support invited under role emails, role-scoped consoles verified; revocation surfaced a dead-end login loop filed as #1072 — [candidate-journeys](evidence/candidate-journeys/README.md) J07 row. |
| J08 | N09/#735, N14/#740 | real whole/SSE development and candidate calls passed; full journey pending | #944 passed exact settlement/offline proofs on frozen development artifacts; the candidate re-certification passed whole/SSE on frozen `cc16bb8f` consuming attempts 3-4/5. Finish readiness/browser and final-candidate acceptance; preserve the shared 4/5 consumed attempt journal. |
| J09 | N10/#736, N15/#741 | candidate-image browser passed (local fixture PSP); real PSP pending | 2026-11-12 candidate run: refund `0c3f72bd` approved, signed `refund_succeeded` applied → `succeeded` refund + credit note `094f2624` (19,999,920 minor), wallet returned, zero suspense — [candidate-journeys](evidence/candidate-journeys/README.md) J09 row. Actual PSP tier remains N15. |
| J10 | N10/#736, N11/#737 | candidate-image browser passed (local fixture PSP) | 2026-11-12 candidate run: plan bound `pendingPayment` (timer granted nothing), order `545bd110` fulfilled on signed event → period 0 activated by `paymentOrder`; two paid calls 22+22=44 minor, third refused 402 on remaining-quota boundary; cancel → `cancelAtPeriodEnd`, early renewal refused — [candidate-journeys](evidence/candidate-journeys/README.md) J10. |
| J11 | N10/#736, N11/#737 | candidate-image browser passed for paid-statement path; open-receivable path unreachable | 2026-11-12 candidate run: statement `15d28ed8` journal `b1f6feeb` `planFee +4,000,000` / `paymentApplied −4,000,000`, `state=paid`, aging all 0; credit limit 0 means no draw facility exists so open/past-due repayment is honestly unexercised — [candidate-journeys](evidence/candidate-journeys/README.md) J11 + [bundle](evidence/candidate-journeys/j11-statement-evidence.json). Surface defect filed as #1073. |
| J12 | N11/#737 | candidate-image browser passed (local fixtures) | 2026-11-12 candidate run: Business Reports reconcile to recorded facts (Usage/Rated/Entitlement 44 µcr, Funding ~24 cr, Net billed = Collected 4 cr, Refunded ~20 cr, Receivable 0, deferred 4 cr); daily reconciliation run `matched`, 0 exceptions; customer Usage page attributes 44 µcr to the channel — [candidate-journeys](evidence/candidate-journeys/README.md) J12. Policy/conservation evidence: [independent-reconciliation](evidence/independent-reconciliation.md). |
| J13 | N12/#738 | development entry verifier passed; full candidate pending | [Demo](evidence/current-demo.md), [sales](evidence/sale-book-editor.md) and [example](evidence/example-isolation.md) checks cover their declared exports. Complete N12 delivery/trust retention and full final-candidate rejection/compatibility matrix. |
| J14 | N13/#739, N18/#744, N20/#746 | local gate and registry transport passed; candidate/deploy pending | [Candidate format](evidence/candidate-format.md) and [#801 registry transport](evidence/candidate-image-promotion.md) tests passed in their declared fixture scope. Image promotion integrated in #806; #813 digest deployment/rollback tooling is integrated with local HTTP and mocked Docker state evidence only. #814 SDK tooling integrated in #816 (`45a833e`), with real npm/local registry transport evidence. Real candidate publication/deployment/rollback remain; no new candidate exists. |
| J15 | N16/#742 | unperformed for this stage | Clock fixtures are repaired; capacity/fairness and eight-hour soak still require their workload, conserved accounting and declared qualifying hardware. Preserve D09 thresholds. |
| J16 | N17/#743 | diagnostic development checks passed; candidate rehearsal unperformed | #819 diagnostics integrated in #825; #827 backup/restore integrated in #832; #833 actual development-runtime drain/upgrade/restore/rollback and old/new proofs passed, review/integration pending. Final candidate and representative-data gates remain. Isolated candidate upgrade/restore/compatible rollback, new calls and old proofs after restore remain. |
| J17 | N19/#745 | external pending; kits integrated | Portal and embedded pilot kits integrated in PR #874; two actual outsiders must execute and report the journey. No external contact is authorized in this run. |
| J18 | N21/#747 | partial scoped API fixtures passed; isolated candidate rehearsal passed; certification pending | [Provisioning](evidence/integration-scopes.md) and [billing reads](evidence/integration-billing-read.md) passed narrow checks. 2026-11-11 rehearsal drove `examples/embedded-application/app.py` end-to-end against frozen candidate `sha-cc16bb8f`: ten-scope credential issued over owner `business/*` HTTP only, runtime never used owner credentials; local provider/payment stubs consumed no real budget; signed-webhook fulfillment, receipt/evidence exports and offline `verify-oxsum-bill-0.1.0` PASS (receipt + evidence + nine negatives) on the candidate's own artifact; lost-response replay settled once; wrong-namespace/revoked/after-archive refusals held. Fixture/blocked steps recorded: merchant-version pin stranded one order, endpoint-v1 loopback unreachable from inside the container (replaced by host-gateway), portal-UI endpoint approval bypassed via the documented internal destinationPolicy path. Clean-consumer, real-notification-stack and exact-candidate adoption gates remain for certification. |

## Environment and action boundaries

| Item | Current state | Next action / affected gate |
| --- | --- | --- |
| E0 local development | ready: toolchain, PostgreSQL 17, isolated worktrees | Serialize heavy Cargo work; preserve other projects/resources |
| E1 browser/mail fixtures | original task space 4 is still absent on current inspection; only unrelated user-owned spaces 0/1 exist; local Mailpit capture ready | Browser skill requires explicit user direction before claiming another space or replacing the unavailable task space. Keep browser acceptance pending while independent software proceeds; source/build checks do not replace it |
| E2 DeepSeek | #944 whole/SSE and candidate whole/SSE passed; four attempts consumed | Preserve completed scenario records; remaining scenarios stay separate and cannot automatically repeat these exercises |
| E3 Hyperswitch | pinned task stack running; fresh keys/merchant/dummy connector persist | Prior public HTTPS tunnel attempts failed TLS; complete merchant UI/selection and callback topology; #760 retry safety has integrated and needs candidate revalidation |
| Genuine PSP sandbox | external_pending: usable test credential absent | N15 needs Stripe test-account API credential in the fresh Hyperswitch test connector; fixture tests proceed |
| E4 reference capacity | external_pending for qualifying host; local diagnostics pending | The last observed aarch64/4-GiB Docker environment is not native amd64/4-vCPU/8-GiB. Do not relabel emulation or lower D09 thresholds |
| E5 live payment | unperformed; excluded from this run | Named payer/provider/amount authority needed for eventual certification |
| E6 independent pilots | participants absent; kits integrated in PR #874 | Actual two outsiders and exact-candidate reports required for J17 |
| E7 publication/remote upgrade | unperformed; excluded from this run | N13/N20 tooling and isolated rehearsal proceed; no dispatch of publishing/deploy workflows |
| Mail | local capture only | No external delivery/recipient requirement for local acceptance |

## Shared real-provider expense record

Scope: the entire November 8 operator-launch execution, including all PRs, resumed contexts and processes. Ceiling **CNY 0.10 total**, default two inference calls, maximum **five upstream attempts**, at most **32 output tokens** per attempt, thinking explicitly disabled. Retries, failures and ambiguous timeouts consume attempts. No other paid service or automatic recharge.

Durable machine record (outside worktrees, ignored): `local-notes/operator-launch/provider-budget.json`. Read it before any live attempt; reserve the conservative bound and fsync before network transmission. If it is missing, inconsistent or exhausted, fail closed until reconstructed from retained evidence. Do not reset it when creating a worktree. A new worktree does not create a new budget.

| Attempts used / maximum | Reserved CNY | Reconciled CNY | Price verification | Result |
| --- | --- | --- | --- | --- |
| 2 / 5 | 0.016896 | 0.000052 peak-rate usage estimate | Official model/price/thinking docs read 2026-11-10 | Whole and SSE HTTP 200, 9 input/1 output tokens each; exact settlement and offline proof passed (#944) |
| 4 / 5 | 0.033792 | 0.000104 peak-rate usage estimate | Official model/price/thinking docs reread 2026-11-11 | Candidate whole/SSE HTTP 200, 9 input/1 output tokens each; exact settlement and offline proof passed on frozen `cc16bb8f` (attempts 3-4/5) |

Use integer CNY millionths in the machine record (`100000` ceiling). Before sending, record provider/model/price source/date, serialized input bound, output cap, reserved cost and attempt identity. Afterward retain sanitized usage/result/cost evidence. Account for ambiguous outcomes conservatively; oxsum wallet freezes do not enforce the upstream cash budget.

## Integration and acceptance events

These are historical checkpoints. Earlier open/review-pending statements remain as recorded at that time; current implementation state is in the task graph above. Development passes apply only to their stated source and artifact.

| Date | Event | Source / evidence | Next action |
| --- | --- | --- | --- |
| 2026-11-08 | Baseline reconciled; #725 and N00–N21 issues created | `0314cbd`; [baseline](evidence/baseline.md); zero attempts/spend | Integrate N00; continue N01/N02/N03/N13 |
| 2026-11-08 | N03.a initial owner browser flow submitted | PR #750 / `fc9c23a`; [development evidence](https://github.com/AllureCurtain/oxsum/blob/fc9c23a/docs/roadmap/operator-launch/evidence/owner-browser-setup.md) | CI passed; reviewer pending; remaining N03 profile/settings still required |
| 2026-11-08 | N02 demo submitted | PR #751 / `66f7dee`; exact 34-minor settlement, offline verification and tamper rejection; zero provider spend | Review pending; no final candidate claim |
| 2026-11-08 | N13.a candidate byte/provenance gates submitted | PR #753 / `be12af2`; [development evidence](https://github.com/AllureCurtain/oxsum/blob/be12af2/docs/roadmap/operator-launch/evidence/candidate-format.md); CI 42396428383 green | Real review pending; continue promotion/deployment implementation |
| 2026-11-08 | N04.a connection editor started | Child #754; fresh-main worktree `feat/business-providers` | Implement, browser-check and submit owner authority workflow |
| 2026-11-08 | N04.a owner provider editor submitted | PR #755 / `c8c7327`; [development evidence](https://github.com/AllureCurtain/oxsum/blob/c8c7327/docs/roadmap/operator-launch/evidence/business-providers.md); 11 tests and listener checks passed | CI/review and browser acceptance pending; no live inference/spend |
| 2026-11-08 | N03.b persistent business profile submitted | PR #758 / `917f918`; 1,810 workspace tests passed after migration inventory fix; [development evidence](https://github.com/AllureCurtain/oxsum/blob/917f918/docs/roadmap/operator-launch/evidence/business-profile.md) | CI passed; real review and browser acceptance pending; no spend |
| 2026-11-08 | N06 pinned local switch persistence and signed-event smoke passed | Child #757; source `cf913c5`; #759 binary `7a328782…c193a`; USD 2 paid / USD 0.50 simulated refund / 1,500,000 credit-minor ending balance | Automatic callback/browser/real PSP pending; all temporary failed tunnels stopped |
| 2026-11-08 | N10 refund callback correlation repair and retry audit | #759: immutable intake + trusted exact-version correlation; 25 focused tests passed. #760: discovered body IDs required by pinned switch, and ambiguous retries must retain reservations | #759 submitted as PR761 with 1,811 workspace tests passed; #757 submitted as PR762; implement #760 without transferring old attempts to new identities |
| 2026-11-08 | N10 body identity and lost-response recovery exercised | #760 uncommitted source; 53 focused tests passed plus corrected fixture rerun; actual pinned switch smoke `10cff05172cf`, binary `e2a779bb…dfccef`: one create per operation despite two dropped responses; duplicate refund `HE_01`; exact 1,500,000 ending balance | Workspace test active; review pending. Legacy admin reversal adapter isolated as #763; no provider spend |
| 2026-11-08 | N10 recovery hardening and N01 claim audit | #760 first workspace run: 1,815 passed/6 skipped; edge checks cover real timeout, history, cross-order ID and fair recovery paging. One repeated-setup fixture fixed and passed. Final fmt/Clippy/workspace/build/switch sequence active. N01 source audit corrected setup, proof scope, historical versus current certification across 14 documents | Submit after final validation; 0 provider attempts/spend; genuine approval still missing on all eight submitted PRs |
| 2026-11-08 | N10 order recovery submitted and legacy reversal advanced | PR #764 / `1f63ce0`; 1,818 workspace passes, 6 opt-in skips; pinned switch smoke `e35ff27c2c6c`, binary `7b60c71e…d9ffc30`, one create per operation under response loss. #763 has 14 actual PostgreSQL-backed test passes; new edge/upgrade tests active | CI/review pending; no paid model attempts or spend |
| 2026-11-08 | Legacy reversal recovery submitted; collection authority defect isolated | PR #766 / `fee44e4`: 1,813 workspace passes, exact pinned-switch lost-response smoke. #765 rejects customer-controlled collection conversion; core/UI implemented, 29 focused core passes, HTTP capability fixture issue fixed and rerun pending | Code CI/review and remaining final checks; no real-model attempts/spend |
| 2026-11-08 | N01 claims submitted; collection and example isolation verified | PR #767 / `1d7d545`, CI 42413369646 passed, Entire trail164 review pending. #765: 1,813 workspace passes/6 opt-ins skipped, fmt/strict Clippy/frontend/server build passed; additional boundary tests active. #769: eight isolation unit checks passed, actual frozen-artifact walkthrough running with PR #751 source | Submit remaining fixes after verification. #768 accepted for commercial authority. No actual model requests/spend; no merges or candidate freeze |
| 2026-11-08 | Collection submitted; sales and isolated examples exercised | PR #771 / `96ec4bd`. Final full run has one measured job-clock fixture failure; #770 is independent and must be integrated/rechecked. Sales local binary `d1ee30d7…69fe6` preserved23 under midstream default69 and billed secondcustomer46; signed evidence verified offline. #769 defaultbuild/pack plus52essentialassertions pass | No merge/candidate claim; strict Clippy/review/browser gates remain; 0 paid attempts/spend |
| 2026-11-08 | Reconciled all fifteen submitted PRs | Main remains `0314cbd`; required code CI passed. #771/#772/#773/#775 Entire trails165–168 explicitly report no reviewer approval. Budget remains 0/5 attempts and CNY0 | Preserve real review gate; continue bundle child #774 and remaining independent work |
| 2026-11-08 | Fresh reconciliation and plan authority split | Remote main remains `0314cbd`; #775 `d5c29b3` required code CI42421954534 green, genuine review pending. #774 strict Clippy passed; full workspace test enumeration continues after successful compilation. #776 implementation proceeds on #771; #777 created before its software work to preserve explicit statement repayment | No merges/candidate freeze, browser acceptance or provider spend; 0/5 live attempts |
| 2026-11-08 | Bundle authority submitted | PR #778 / `08eadd7`; 1,818 workspace tests passed, 6 explicit opt-ins skipped, 232.217s; strict Clippy, formatter, frontend, Node exact-money test and actionlint pass. Migration inventory ordering failure was fixed and fully rerun | CI/review and actual browser pending; #776 focused PostgreSQL validation active; 0 paid attempts/spend |
| 2026-11-08 | Bundle CI reconciled and plan payment HTTP boundary passed | #778 code CI42424903361 passed; Entire169 checks/findings/up-to-date pass but genuine approval missing. #776 has49 core and46 extended PostgreSQL passes,15 HTTP payment passes, strictClippy2m44s passed; final workspace active, with refund-after-activation recovery covered | No merges/candidate freeze or actual browser acceptance; 0/5 live attempts/CNY0 |
| 2026-11-08 | N07 started and finance correction child retained | Fresh-main branch `feat/customer-invitations` for #733; reviewed existing consent, registration and mail authority before contract changes. #779 tracks source-audit findings on plan refunds, usage and statement/journal conservation; original N10/N11 requirements retained | Plan #776 full validation remains active; no provider attempts/spend or external contact |
| 2026-11-08 | N21.a scoped provisioning submitted | PR #786 / `8481b15`: `customersProvision` scope wired into `require_integration`; `POST /api/v1/business/customers` provisions namespace-bounded service-managed customers idempotently via `(business, externalId)` + grant-table replay. Migration `0105` widens `integration_credentials_scopes_check` to 1–3 items. 4 core + 3 server provisioning tests pass; fmt/strict Clippy clean. Scope set reduced to the one enforceable scope — deferred scopes documented in evidence | CI/review pending; no provider attempts/spend |
| 2026-11-08 | N21.b scoped billing read submitted | PR #791 / `6424800`: `billingRead` scope + service-only `GET /business/customers/{id}/billing`. `Db::integration_customer_tenant` runs `require_integration(BillingRead, Some(customer))` `FOR SHARE` then returns the org's `tenant_id`; the server opens that tenant's `Wallet` for the same balance/bills shape `Principal` sees. Rebased onto main post-#786 — migration `0106` widens the scopes check to 1–4 (carries `customersProvision`), and provisioned customers now share the grant table the billing read enforces. Foreign/ungranted → 404, `customersRead`/`meteringWrite`/`customersProvision` → 403, revoked/expired → `InvalidCredentials`, forged → 401, session → 401. 4 core + 2 HTTP tests pass; fmt/strict Clippy clean | CI/review pending; no provider attempts/spend |
| 2026-11-08 | Confirmed plan-refund allocation and inverse chargeback fixes validated | #802 branch `fix/plan-refund-cash`, implementation `97e598e` on main `4c9f20e`; 1,897 workspace passes, 18 new refund cases, strict Clippy and independent review passed; [evidence](evidence/plan-refund-cash.md) | PR CI/integration pending; H1, daily recognition and statement repayment remain; no provider/payment spend |
| 2026-11-08 | Initial batch integration reconciled after the Codex-to-Claude continuation | 26 merged PRs through `c79a588`; [checkpoint](evidence/integration-reconciliation.md); CI [42446328206](https://github.com/AllureCurtain/oxsum/actions/runs/42446328206) failed in all three integration shards; 0/5 paid attempts/CNY 0 | Repair #793/#795 and reconcile #794 first; finish dependency-ready software through timely per-feature PR/normal merge; no candidate claim. |
| 2026-11-08 | N13.b candidate image promotion prepared (#801) | Original config/layer byte upload, immutable pull, gzip preservation, idempotent version and conflict refusal passed against a pinned task-owned loopback registry; 39 candidate Python tests, formatting and workflow lint passed | Review/integration pending. No GHCR publication, application deployment or final-candidate claim; SDK/digest deployment remain separate units. |
| 2026-11-08 | N13.b integrated and N13.c deployment prepared | #806 normal merge `0b06184`; #810 has 55 candidate Python tests including real loopback HTTP/mocked Docker deployment→upgrade→same-schema rollback, Compose config, fmt/bash/actionlint passes | #810 review/integration pending. No real oxsum digest runtime, public push, live SSH or J14 acceptance; SDK publication remains next. |
| 2026-11-08 | H1 forward usage repair validated; financial hypotheses all active | #803 implementation `eebc6e5` on main `941434a`; 69 focused and 1,899 complete workspace passes, six existing opt-in skips, strict Clippy, four contract checks and independent review passed; [evidence](evidence/plan-usage-once.md). #812 main CI42458690184 passed; #813 integrated | Submit/integrate #803 promptly; historical compensation #809 and locking #811 remain in progress. N11 daily policy still unimplemented; no provider/payment spend. |
| 2026-11-08 | N13.c integrated and N13.d SDK publication prepared | #813 normal merge `941434a`; #814 has 66 candidate Python checks, actual npm11.19.1 original-byte loopback publication/download/idempotency/conflict/lifecycle/redirect checks, fmt/actionlint passes | #814 review/integration pending. No public registry action or final-candidate/J14 claim. |

| 2026-11-08 | N13.d integrated and N17.a diagnostics prepared | #816 normal merge `45a833e`; #819 six core/HTTP and ten real-loopback collector checks, strict Clippy, contract generation and frontend build passed | #819 complete run on `61f6d98`: 1,905 passed, six existing opt-in skips; two source reviews passed with bounded refinements. Final eight Rust/ten Python checks and strict Clippy passed; PR integration pending. Diagnostics do not close candidate upgrade/restore or J16. |

| 2026-11-08 | N17.a integrated and N17.b backup/restore prepared | #825 merge `22e2ad7`; #827 ten fault tests, eight install tests, strict Clippy and two isolated PostgreSQL container/local-URL modes passed; [evidence](evidence/safe-backup-restore.md) | Review/integration pending. Synthetic 105-ms dump/155-ms restore is not candidate/J16 or representative capacity evidence. |

| 2026-11-08 | N17.b integrated and N17.c actual runtime rehearsal passed | #832 merge `8d18170`; frozen `45a833e` → `8d18170` native artifacts, compatible `68b3441` rollback, retained keys, six exact stub calls, three offline proof sets; [evidence](evidence/artifact-recovery.md) | #833 review/integration pending. Development artifact evidence does not close final-candidate or representative-data J16. |

## Resume procedure

1. Read this ledger and the accepted contract; inspect ignored `local-notes/operator-launch/state.json` and `provider-budget.json` without printing credentials.
2. Fetch/reconcile main and check open PRs/CI/worktrees. Preserve unrelated edits and resource ownership. A merged PR is not pending work.
3. Repair known integrated regressions first. Then select a dependency-ready unfinished issue; use a fresh worktree, contract-first implementation and meaningful checks. Submit each completed unit promptly, follow its PR checks through normal protected merge, and investigate post-merge failures before building a backlog. Independent work may run in parallel; serialize heavy Cargo jobs.
4. Update task/R/J evidence after merges and acceptance, and both expense records after each reservation/outcome. Keep all unfinished software visible.
5. Freeze a candidate only after software dependencies. Run executed full CI including engine/process-shared suites and actual artifact browser/embedded/offline/deploy/restore checks. Never transfer an older pass to changed code.

| 2026-11-08 | Statement financial review and historical correction combined | #820 runtime snapshot `a478413` on integrated #809 main `68b3441`: 1,937 workspace passes, six existing opt-ins skipped. Retained document-only void debt remains in customer/admission projections; both financial void routes preserve correction payable. [Evidence](evidence/statement-review-finance.md) | Final explicit already-void debt restoration passed in 66 focused core/HTTP checks; PR integration remains. Repayment #777, dispute atomicity #826 and N11 remain separate. |

| 2026-11-09 | Daily policy implementation and review | #838 focused snapshot `65aad22`: 25 daily/arithmetic/evidence-fault checks, 49 HTTP, 12 migration/upgrade and 93 verifier checks passed; strict Clippy, wasm, contract/frontend and formatting passed. The earlier legacy/core selection passed 135 checks. Durable exact evidence inputs repaired the independently reviewed mint/crash race. [Evidence](evidence/daily-plan-recognition.md). | Final runtime/test snapshot `561bfb5` on main `5dc49dc` (including #840/#850) passed 1,995 complete workspace checks, zero failures and six existing opt-ins in 292.685 seconds; required PR checks passed. PR #851 integrated as `b3eb063a`. Independent runtime ledger reconciliation is #848; no candidate or external acceptance claim. |


N11's independent runtime reconciliation is implemented by [#848](https://github.com/AllureCurtain/oxsum/issues/848).
It replaces cloned projection totals with verified original ledger comparisons,
retains immutable attempts and reports unsupported source boundaries explicitly.
Development validation passed 2,098 workspace tests plus focused core/HTTP gates
and independent review. Protected integration and browser/candidate acceptance
remain; #737 stays open. [Evidence](evidence/independent-reconciliation.md).

- #853 implements the owner application and credential portal on #846 integrated as `42b80a24`.
  Explicit grant/expiry/scopes, frozen retry identity and one-time secret recovery
  replace the incomplete credential form. Three behavioral checks, four contract
  checks, production build, formatting and source review passed; PR #857 integrated
  as `8f92546d`; browser acceptance remains. [Evidence](evidence/application-grants.md).
  No J18 completion follows.


- #858 repairs the Bills page's HTTP-only consistency verdict, retains identified
  customer trust and exports original key/origin/head plus checked proof. Five
  behavior tests and four actual-WASM groups pass; frontend build passes.
  [Evidence](evidence/retained-head-verification.md). Period evidence delivery and
  final-candidate offline rejection matrix remain separate N12 work.


- #862 repairs the pool-saturation timer race observed in CI 42518492586 on
  `42b80a24`. The fixture now requires PoolBusy before a distinct watchdog and
  exact balance recovery after release. All 17 PostgreSQL fault checks and strict
  Clippy passed; [evidence](evidence/pool-exhaustion-deadline.md). PR #864 integrated
  as `e53e303a`. A frontend-only green run did not erase the earlier Rust failure.
- #858 integrated in PR #861 (`b67a2d3b`); #856 shared transaction ledger reads
  integrated in PR #860 (`4fc5581a`) with 2,012 full workspace passes and independent
  source review. Their browser/candidate and parent finance gates remain distinct.
- #863 exposes explicit owner/admin period/statement evidence mint, retained
  manifest inputs, byte-preserving downloads and local WASM verification. Five
  behavior and three actual-WASM groups passed, plus frontend build. [Evidence](evidence/customer-evidence-portal.md).
  Source review/normal PR integration and candidate offline/browser acceptance remain.

- #841 retains complete non-plan refund Cash, original-source Wallet/suspense,
  terminal late effects, provider/grant fences and exact historical preview/apply.
  It also awaits fulfillment source release before success, repairing immediate
  refund failures in main CI 42525666821 and 42526621594. The controlled regression
  fails before the fix and passes afterward; 69 focused core, 40 HTTP and eight
  executable CLI scenarios passed. [Evidence](evidence/nonplan-refunds.md).
  The complete run passed 2,035/2,037: a missing expected table name is corrected
  with 11 identity passes; the existing gateway DDL/append deadlock is #867.
  Strict Clippy, final frontend/contract checks and independent source review
  passed. Normal PR integration remains; #842/#829, #777 and browser/candidate
  commercial acceptance are still open.

- #863 customer Evidence portal integrated in PR #865 (`cbabfafd`): ten combined
  behavioral and seven actual-WASM groups, contract/frontend/format checks and
  final independent review passed. Browser/final-candidate offline acceptance
  remains separate.
- #866 adds application-only bounded customer key lifecycle after #846/#853.
  Contract, source and prepared core/HTTP regressions live in
  `.worktrees/application-customer-keys`; migration 0118 is deliberately
  unregistered until the pending 0117 reconciliation migration integrates.
  The prerequisite 0115 refund and 0116 admission migrations are on main.
  Frontend contract/build and four grant checks pass; Rust compilation/runtime,
  upgrade and real example execution remain pending. Independent source review
  passed; expiry uses the database clock, and the prepared consumer regression
  checks the actual Wallet budget/concurrency/model boundaries.

### 2026-11-10 — Statement repayment software and retained recovery (#777)

`feat/statement-repayment` adds quote/create/reserve/apply/return, source-owned
void payable, customer recovery and personal finance evidence on PR #918.
Workspace coverage reached 2,170 ordinary cases with resumed unchanged evidence;
focused money/authority/source tests and frontend checks follow each final edit.
[Detailed evidence](evidence/statement-repayment.md) records implemented limits.
Mixed-source financial void recovery, browser, independent review and protected
integration remain; #777 is not closed. Real-provider budget remains 0/5 and CNY0.
### Verified application account consent (#920)

Implementation is based on PR #910 and uses migration 0123 after reserved
0120/0121/0122. Scoped creation/revocation, verified personal preview/acceptance,
immutable terminal consent and English/Chinese UI are implemented. Development
validation and remaining gates are recorded in [the consent evidence](evidence/application-consent.md).
This does not complete N21 checkout/evidence, notifications or the external app.

### Application frozen evidence reads (#924)

Based on PR #922, explicit `evidenceRead` lists retained descriptors and downloads
original customer-safe version-2 bytes with bounded size and live namespace
authority. [Evidence and pending gates](evidence/application-evidence-reads.md).
No evidence minting, share tokens, external calls or payment/model spend.
### Mixed-source void follow-up (#927)

The #919 repayment stack now has a focused follow-up for journal-specific
correction of mixed customer documents. Local source/ledger, return-ownership,
reservation, fault rollback and export-retention checks passed. Full/focused
evidence covers 2,174 ordinary cases; 67 final financial and 34 final core/HTTP
cases, strict core Clippy and contract/build/format checks passed. See
[evidence/statement-source-void.md](evidence/statement-source-void.md). This does
not close #777's separate replacement-invoice/browser/integration acceptance.

### Application checkout slice (#930)

Wallet/bundle application checkout is implemented on the #928 stack, with
transaction-owned authority, retained quote/destinations and ordinary provider
recovery. Six local core/HTTP boundary checks passed before full regression;
full/strict and final evidence are in progress. No genuine PSP operation ran.
Plan/statement checkout, evidence publication, lifecycle notifications and the
complete external application remain required N21 follow-ups.

#930 development validation passed 2,175 full workspace checks (six existing
opt-ins skipped), 22 affected regressions and six final application core/HTTP
checks. The latter recover lost provider responses from both machine and verified
linked-customer portal routes while retaining original identity/destinations.
Strict core/server Clippy, pinned format, four contract and eight frontend checks
and production build passed. [Evidence](evidence/application-checkout.md).
Plan-period checkout follows as #931; independent review/integration and
browser/candidate/external gates remain pending.

## Assigned application plan checkout (#931)

Implemented on `feat/application-plan-checkout`, stacked on #932. Explicit
application checkout reuses sold-plan quote/activation, exact fiat rounding and
one intent per period. No new grant, assignment authority or wallet credit.
16 core/HTTP checks, strict core/server all-target Clippy, pinned formatting,
four contract checks, generated types and frontend build passed; unchanged #930
workspace evidence is reused. [Evidence](evidence/application-plan-checkout.md).
Independent review/integration and browser/candidate gates remain. Named statement repayment,
notifications, evidence publication and full external app acceptance remain.

## Scoped application evidence publication (#934)

Implementation in `feat/application-evidence-publish`, based on #933; migration
0127. Explicit evidenceWrite durably authorizes exact active-customer scope and
reuses original input/marker/descriptor recovery without supplier costs. Eleven
focused core/HTTP checks passed; shared evidence regression and full workspace/
strict Clippy validation are in progress. Browser, review, protected integration
and candidate acceptance remain; named statement checkout, signed notifications
and the complete external app remain N21 follow-ups.
- #935 scoped application named-statement checkout joins prerequisites #929 and
  #933. Exact source quotes, application-owned order provenance and original
  statement payment/return logic are implemented; focused PostgreSQL/HTTP and
  mixed-source cases passed. Joined-stack full regression passed 2,205 tests;
  13 final core cases, strict Clippy, contract/codegen/build and formatting passed.
  Review, protected integration, browser and candidate J18 remain.


## Scoped application statement history (#939)

Based on named-statement application checkout PR #938, this slice adds discoverable
bounded list/detail under explicit billingRead, coherent current authority and
complete customer-visible source links. Open/foreign/oversized documents refuse;
archived history remains. All 37 focused core/HTTP cases have passing evidence;
three final core cases, strict changed-crate Clippy, five contract checks,
codegen/build and formatting passed. [Evidence](evidence/application-statement-reads.md).
Independent review and protected integration remain. The independent
separate-store application, notification-stack integration and candidate J18 remain.
## Bounded provider development exercise (#944)

`test/provider-certification` starts at latest main `5285fc0b` with build-only
prerequisite #926 (`1e3dc087`). Runtime production code is unchanged from main.
Current official DeepSeek pricing was reread on 2026-11-10: deepseek-flash /
DeepSeek-V4.1-Flash-1017, peak cache-miss input CNY2 and output CNY8 per million
tokens. The existing fifteen budget/transport boundary checks pass. The same frozen
binary/SDK passed the local fixture and both real calls. Each used nine input and
one output token, settled ten credit minor, and verified offline after shutdown.
Original shared allowance records 2/5 attempts, CNY0.016896 reserved and CNY0.000052
conservative peak-rate usage cost; completed scenarios must not automatically repeat.
This development artifact cannot certify the unmerged application stack or final
candidate. No PSP, publication, external contact or existing-service upgrade.
- #937 owner-configured application lifecycle notifications implement immutable
  targets, one-time signing material, explicit runtime metadata scope and
  transactional bounded source signals. Four core authority/lifecycle/lease cases,
  HTTP and existing-webhook regression, and independent Python exact-byte/dedup
  checks passed. Full workspace: 2,194 passed (six existing opt-ins); 38 final
  focused checks and strict core/server Clippy, format, contract/codegen/build,
  three Python and ten frontend checks passed. [Evidence](evidence/application-notifications.md).
  Browser, independent review, protected integration and candidate remain.
  No external receiver/provider/payment was contacted.


## Independent-store application walkthrough (#942)

`feat/embedded-application` joins #941 statement history/payment and #940 signed
notifications/evidence publication in merge `407dcf8e`. The separate Python/SQLite
runtime, local checkout page, signed receiver integration and clean packaged
verifier are implemented. Forty-six joined application core/HTTP/migration cases
passed; the actual listener fixture passes local checkout/funding, lost inference
response with one 40-minor charge, real receipt and paid-plan statement exports,
signed notification/current archive and revoked/foreign authority. Clean installed
SDK verifies both actual exports and rejects nine tamper/scope/missing-trust cases.
Seven Python durability/checkout/process-lock tests and six receiver tests pass,
including durable backoff that prevents one unreadable signal from blocking others.
One joined full workspace passed all 2,228 cases (six existing opt-ins skipped);
strict core/server all-target Clippy, pinned formatting and the final packed
listener rerun passed (1 case, 4.172s; both exports and nine negatives). Browser, independent
review/protected integration, actual candidate J18 and external gates remain.
No external provider/PSP/receiver contact or spend occurred.

- #942 submitted as draft PR #943 (`f9ed9593`); fast CI `42730958099` passed.
  Full local evidence is recorded above. Independent approval and candidate
  browser/runtime acceptance remain; no normal merge has occurred.

### Commercial browser checkpoint (#969)

The owner/customer/Finance portal completed local bundle purchase and full return,
paid-plan activation, source-linked paid fee statement, early-renewal refusal,
and continued paid quota after cancellation. [Evidence](evidence/commercial-browser/README.md)
retains original JSON, seven inspected screenshots and byte identities. Local
signed protocol fixtures do not certify an SDK, real PSP or final candidate.
The quota engine correctly consumed 80 minor while the Plans view showed zero;
#973 tracks that read defect. Statement exception/debt and embedded browser
journeys plus the unchanged external/candidate gates remain open.


### Monthly issuance atomicity continuation — #1009

From main `2ee70601`, `fix/monthly-issuance-atomic` repairs the monthly writer's
split anchor/document transaction before ordinary staff issuance under #1006.
Five new regression scenarios fail on the base; repaired monthly core 15/15 and
HTTP/proof/PDF 13/13 pass. Complete core selection: 860 passed, one unchanged
bundle-upgrade fixture failure tracked by PR #975. Strict core Clippy, pinned
format and diff checks pass. [Evidence](evidence/monthly-issuance-atomic.md).
Independent approval/protected integration and staff issuance/repayment remain.
No candidate freeze, real PSP activity or new provider attempts. The shared
provider budget remains 2/5 attempts, CNY0.016896 reserved and CNY0.000052 estimated.

### Browser application consent and notification handoff (#976)

Owner configuration and one-day scoped credential, verified personal consent,
unchanged original account selection, explicit linked-account switch and namespace
isolation passed. The independent Python/SQLite receiver accepted a real signed
archive event, synchronized current state and deduplicated two local replays;
invalid signature refused. The initially wrong receiver path, its three 404s and
reasoned endpoint replacement remain in [evidence](evidence/embedded-browser/README.md).
This development handoff does not close exact-candidate J18 or external gates.

### Reviewed monthly staff issuance — #1011

Draft PR [#1012](https://github.com/AllureCurtain/oxsum/pull/1012),
`feat/monthly-staff-issuance` at `163bd3e9`, joins #1008/#1010 from main `2ee70601`. Owner/finance


### Reviewed monthly staff issuance — #1011

`feat/monthly-staff-issuance` joins #1008/#1010 from main `2ee70601`. Owner/finance
can generate and issue customer-bound monthly statements with a current review
digest, immutable actor receipt and atomic audit. 37 related and 10 final focused
checks pass; the full 2,270-case run initially had 2 failures (migration inventory
fixed and retested; unchanged #975 bundle fixture remains), with 6 opt-ins skipped.
Strict core/server Clippy, contract/codegen/build and pinned formatting pass.
Actual HTTP generation and discarded-response retry retain one anchor/receipt/audit.
[Evidence and artifacts](evidence/monthly-staff-issuance/README.md).

Browser TaskSpace 2 is missing; actual UI acceptance requires restoring or
user-authorizing a replacement space under the installed browser skill. Review,
prerequisite protected integration and monthly repayment remain. Provider budget
unchanged at 2/5 attempts; no candidate frozen or external gate claimed.


### Monthly issuance browser completion — 2026-11-10 UTC / 2026-11-11 CST

User authorized replacement browser TaskSpace 3 for PR #1012. Actual Finance
Chinese desktop and English 390-pixel flows passed generate, stale-review
refusal, refresh, issuance and exact retry after a committed response was lost.
One anchor/mutation/audit was verified; Support cannot see monthly controls.
Repaired and rechecked success-message localization, stale-warning removal after
refresh and visible issuance success. Frontend build and seven contract checks
pass; unchanged backend evidence retained. [Screenshots and evidence](evidence/monthly-staff-issuance/README.md).
TaskSpace 3 and its sole page closed. Independent approval, prerequisite
integration, repayment and candidate/external gates remain; provider budget
unchanged.





### N16 capacity/soak + N17 recovery rehearsals — 2026-11-11

Two acceptance rehearsals executed on the operator host (darwin arm64,
12-core/24-GiB — not the declared 4-vCPU/8-GiB D09 environment). `soak.sh`
was retargeted to the aggregate `server` test binary (capacity test
consolidated under issue #998) before any measurement.

N16: default dev workload passed (100 req, 0 failures, exact conservation,
0 open holds). `--d09` workload (1000 accounts / 10,000 keys / 1000 ledger
schemas / 100 concurrent streams / 20 admissions·s / 300 s) passed on this
host — 5923 requests, 0 failures, admitted 19.74/s, completed 19.42/s,
TTFT p50 22 ms / p95 67 ms / p99 227 ms, overhead-upper-bound p95 90 ms;
conservation exact: 5923 ops all `succeeded`, charged 41461 = expected,
0 open holds / 0 reserved / 0 balance drift. D09 ≥20/s and <100 ms p95
remain uncertified off the declared hardware; the eight-hour soak is out
of scope here.

N17: `rehearse-artifact-recovery.py` with three distinct native binaries —
old `844d3176` schema 0130 (bin `9de572eb…`), current/frozen candidate
`cc16bb8f` schema 0131 (bin `5ab73110…`), compatible rollback `fa9d65fe`
schema 0131 (bin `67cef897…`) — plus the verified candidate SDK tarball
`verify-oxsum-bill-0.1.0.tgz` (`a3ce6672…`). Drain 286 ms → upgrade
0130→0131 migrate 1129 ms (old credential reused, head-signing key
retained) → separate-database backup/restore (signing identity preserved)
→ compatible same-schema rollback (0 reserved minor) all landed; the
three proof bundles (old, restored-old, restored) verified offline via
the candidate SDK with 0 network fetches and tampered inputs rejected.
Native binaries constitute development-artifact evidence, not
final-candidate provenance.

### 2026-12-03 — Deterministic required Compose inputs (#1305)

Full CI 46927201952 on `7a9c524a` stopped in the candidate deployment tests:
the negative fixture omitted both the image reference and runtime login but
assumed Compose would report the image first. Each missing/empty input is now
checked with all other required inputs present, and inherited operator values
are excluded. The complete deployment script suite (16 tests), pinned format
check and whitespace check pass. This repairs the test fixture; it does not
replace an executed full CI run or a new candidate artifact.

### 2026-12-03 — Embedded offline acceptance command restored (#1308)

The documented command still targeted a test binary removed by #998. After
selecting the aggregate server module, the real packed consumer exposed a second
failure: the embedded scope helper expected legacy `entry.id`/`description` and
omitted the independently retained origin for Cala period evidence. Its
standalone helper now uses the maintained explicit protocol dispatch, retained
customer/origin checks and format-aware tamper mutation.

The complete command passed against real PostgreSQL: ten packed-SDK legacy/Cala
trust cases, thirteen Python durability/signature cases and the real-listener
application workflow, including receipt/statement verification and nine negative
trust/scope/tamper checks. The scratch database was removed. Pinned formatting,
shell syntax and whitespace checks passed. This is development evidence, not an
exact candidate-image J18 pass. The earlier frozen `14c3ade2` still contains the
broken example command; a later candidate must include this consumer repair.
