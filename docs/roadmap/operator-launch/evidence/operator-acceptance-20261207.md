# Current operator acceptance — 2026-12-07

Refs #1329, #744 and #725. This record reconciles the current implementation
with an executed acceptance attempt. It does not close the candidate or external
certification gates. Dates use Asia/Shanghai.

## Source and candidate boundary

| Identity | Observed value |
| --- | --- |
| Merged source | `0bbf2f056eca67256e9553b0bc6fff1884ebcd77` (#1324) |
| Full CI | [47647146488](https://github.com/AllureCurtain/oxsum/actions/runs/47647146488), passed on the exact source, including all four shards, process-shared suites and engine conformance |
| Candidate attempt | [47779706574](https://github.com/AllureCurtain/oxsum/actions/runs/47779706574), **failed** fresh-install developer examples; manifest/release-notes job skipped |
| Loaded image config ID | `sha256:60952b9be214a7c8047cb299aaabbdf4e7a963657d558eaca880b72bc592fdf8` |
| Image runtime | Exact source above, version `0.1.0`, schema `0157_evm_crypto_rail`, `linux/amd64` under macOS emulation |
| Packed SDK | `verify-oxsum-bill@0.1.0`, SHA-256 `2cce51d827c928115030c32d1046c57e598b45d3aa9e80b8472c5f4b0a2e2fb2` |
| Local example/demo binary | SHA-256 `06c6288d9116dbd37800e7723799b78260a04a05ff3eae814d99a7ee3b1df6dd`; reused local build, not independently tied to the merged SHA |

The candidate passed fmt, strict Clippy, lib/doc, frontend, WASM, packed SDK and
image smoke stages. Its image and SDK artifacts were downloaded for diagnosis;
there is no complete manifest bundle to validate or promote. The image identity
above is a config digest, not a registry manifest digest. The December 3 bundle
remains historical evidence for its own source only.

The acceptance work runs on `test/operator-acceptance` in a separate worktree.
Backend browser/recovery checks used the original image bytes. The repaired
frontend ran from branch source with its API pointed at that isolated backend;
those UI checks do not certify the frontend embedded in the old image.

## Reproducible defects and repairs

- **Developer examples and demo:** inference still targeted the management
  listener. The maintained runner now starts the checksum-pinned Agentgateway
  on private loopback ports, supplies separate management/inference URLs and
  terminates its child on success or failure. Published configuration alone was
  insufficient during reload: a read-only query of the actual proxy model
  catalog now gates the first billable call. The demo also runs explicit fresh
  migration, validates Cala customer origins and accepts existing binary/SDK
  artifacts with recorded hashes.
- **Stripe configuration:** the portal sent its display presets (`card`,
  `alipay`, `wechat_pay`, `card_and_cn`) as backend enum values. Serialization
  now uses `cardOnly` or `explicit` with `paymentMethodTypes`, restores those
  presets when editing, and preserves custom explicit lists.
- **Pricing:** `min=0.01` plus `step=0.05` made the displayed default `1.2`
  invalid to the browser. Both supplier synchronization and bulk derivation
  now accept the existing parser's four-decimal multiplier precision.
- **Request drawer:** named z-index classes had no generated CSS, leaving the
  drawer under the topbar. Explicit utilities implement the existing DESIGN.md
  layers; sheets use the modal, scrim and shadow tokens. Desktop and 390px
  hit-testing confirmed the title/close control is unobstructed.

## Executed local portal and recovery journey

The rehearsal owned a separate Compose project, network and PostgreSQL volume.
All identities were fictional `.test` accounts. A local supplier fixture
reported 100 input and 50 output tokens per call; a local SMTP stub satisfied
deployment configuration. No real supplier, PSP or chain transaction occurred.
The Stripe merchant had synthetic credentials and stayed disabled.

| Scope and tier | Actual result |
| --- | --- |
| Original image owner portal | Owner setup-token acceptance, registration, sign-in and Business context succeeded. Supplier channel and model were configured through the UI. |
| Source frontend pricing | The image's invalid 1.2 input was initially worked around with 1.21. After repair, the actual 1.2 bulk preview/application published default sale version 2, with input/output rates 600,000/1,200,000 minor units per million tokens. |
| Source frontend merchant | The combined card/Alipay/WeChat selection saved successfully and rehydrated on edit. No checkout or provider delivery was attempted. |
| Customer and funding | UI invitation acceptance produced the first key. The owner minted one 1-credit redemption code, which the customer redeemed through the portal. Available balance became exactly 1,000,000 minor units. |
| Original backend + real gateway + local supplier | Whole and SSE calls each charged 120 minor units. Available balance became 999,760, reserved zero, with two matching usage records. |
| Source frontend receipt | Customer request details and the durable financial receipt loaded. English/Chinese desktop/mobile drawer states were inspected; the 390px document did not overflow and the close control received its hit-test. |
| Original image browser verifier | The actual `/verify` page loaded its WASM assets, accepted a genuine proof and rejected a changed expected hash without falling back to a server form navigation. This check did not disable browser networking. |
| Packed SDK | Two exported proofs passed 16 positive/negative checks with network fetch disabled. The signing key was retained from the isolated operator configuration; independent operator identity was not attested. |
| Original image fresh Cala restore | Maintained backup manifest v3 restored into a new database; a second restore to the existing target was refused. Runtime grants were reapplied. The original balance and both complete proof objects matched. |
| Restored settlement | After proxy readiness, one new supplier call charged 120 once. Final available balance was 999,640, reserved zero, with exactly three usage records. |

The first post-restore call disconnected before Agentgateway finished starting.
Before retrying, the retained balance and two original billing records were
unchanged and the restarted supplier's request list was empty. The read-only
gateway catalog then showed the model; the subsequent call succeeded. This was
a rehearsal startup race, with no duplicated supplier call or financial effect.

## Maintained validation

- `scripts/verify-examples.py` with supplied artifacts: **58 passed** (10
  consumption, 1 setup, 11 management, 8 signed events, 5 deduplication, 6 retry
  storm, 17 offline). Two explicitly permitted optional fixture checks lacked
  the corresponding witness/data. The listener and owned database were removed.
- `demo/demo.py` with the same artifacts: streamed SDK response reported 23
  input/11 output tokens, charged exactly 34, available 99,999,966, reserved zero.
  The packed verifier and tamper checks passed after server/database removal.
- Example isolation/lifecycle: **11 passed**; demo isolation: **3 passed**;
  quickstart environment checks: **2 passed**; merchant draft: **4 passed**;
  OpenAPI/security/locale contract: **17 passed**; Solana browser: **8 passed**.
- Frontend TypeScript/Vite build, pinned formatting and diff whitespace checks
  passed. No production Rust, API schema or database migration changed. Existing
  exact-main full CI is retained as baseline evidence; it does not certify the
  changed branch or substitute for the future merged candidate's full CI.

## Evidence retention and remaining work

[Sanitized evidence](operator-acceptance-20261207/) retains machine-readable
identity/results and inspected drawer screenshots with checksums. Raw proofs,
fixture code, credentials, backup and command transcripts stay in ignored
`local-notes/operator-acceptance/`. The browser TaskSpace, owned Compose stack
and volumes, and private frontend listener were closed after collection.

The desktop screenshot's connection-loss indicator came from the private Vite
WebSocket proxy still pointing at port 3000 while its API used 3928. Live socket
acceptance is therefore not established by these screenshots. Chinese exception
policy fields and some server-provided receipt policy/execution/scope prose
remain English; the Chinese proof heading also needs copy review. The observed
screens do not establish complete bilingual acceptance.

1. Keep #1329/#744 open through independent review and protected integration.
   On the merged SHA, obtain executed green full CI (including conformance),
   rerun the candidate workflow, validate its original complete bundle offline
   and online, then repeat the repaired UI paths on its original image.
2. Complete the remaining current-image J01–J18 journeys, including the broader
   plan/refund/team, embedded and localization coverage. Neither this partial
   journey nor historical November/December evidence closes them.
3. Retain #740/#741 real provider/payment/chain certification. DeepSeek's shared
   allowance remains **5/5 used**, last used 2026-11-20 07:47 CST; it was not
   consumed again. PSP credentials and actual external certification are absent.
4. Retain #742: native Linux with the declared 4 vCPUs/8 GiB and the actual
   eight-hour endurance/fairness run. This emulated local stack does not qualify.
5. Retain #745's two independent operator pilots and #746's separate publication
   and deployment decision. No Release, registry publication or live deployment
   was created. Fresh Cala restore does not convert legacy financial history.
