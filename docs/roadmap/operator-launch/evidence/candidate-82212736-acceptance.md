# Relay candidate acceptance — `82212736` (2026-12-03)

Refs #744, #742 and #725. This record covers the frozen candidate with local
provider/payment fixtures. Journey verdicts name the executed scope; November
results do not certify this Cala generation. This documentation does not change
the binary under test or close #744.

## Frozen source and gates

- Source: `822127369a5cf019317b8e4315bc3678824b828a`, the normal merge of #1309.
  It includes the relay comparison (#1301), shared Chat alias and translation
  (#1303), deterministic Compose-input checks (#1306), durable endurance
  measurements (#1307), and repaired embedded consumer acceptance (#1309).
- [Full CI 47023517483](https://github.com/AllureCurtain/oxsum/actions/runs/47023517483)
  passed on that exact SHA, including all four integration shards, process-shared
  suites, engine conformance and actual frontend/WASM stages.
  `scripts/check-candidate-ci.py` accepted it.
- [Candidate workflow 47026649386](https://github.com/AllureCurtain/oxsum/actions/runs/47026649386)
  passed all nine gates. The downloaded complete bundle passed validation both
  offline and with `--online`. The image archive was loaded locally; its source
  label, platform and config ID matched the manifest. Nothing was published.
- Runtime `/api/v1/version` reported that same SHA, version `0.1.0`, schema
  `0151_channel_model_aliases`, both before and after the isolated restore.
- Image config ID:
  `sha256:f264c1cd8bd2626fbace85a9a37dc23564f1c6de1643fb54f9cfb0d0d472bd9a`.
  This is the loaded image identity, not a registry manifest digest. Local tag:
  `ghcr.io/allurecurtain/oxsum:sha-822127369a5cf019317b8e4315bc3678824b828a`;
  platform `linux/amd64`.
- The candidate `verify-oxsum-bill@0.1.0` tarball was installed in a separate
  consumer directory. Integrity:
  `sha512-/0YLMzCUl3ZosqGF3Be2/hblWiXJFjr45rJc58UE9oXU4jEINwKEu37UpGPwI85Pje/axD5ivSZiMyVArjlVDA==`.
  Ten legacy/Cala trust cases passed against the packed package.

The preliminary source `14c3ade2` passed full CI 47019188776 and candidate
workflow 47021864109. It is superseded: running the separate embedded acceptance
command exposed its stale integration-test target and legacy-only scope helper.
#1309 repaired both. Its complete development command passed ten SDK trust cases,
thirteen Python checks and the PostgreSQL listener workflow, including real
receipt/statement verification and nine negative cases. Those development checks
are distinct from the candidate-image results below.

## Environment and method

The host is macOS arm64 (Apple M6, twelve logical CPUs, 24 GiB RAM). Docker uses
a Linux aarch64 VM with twelve CPUs and 4,093,521,920 bytes of RAM. The candidate
runs under amd64 emulation. This is not the native 4-vCPU/8-GiB D09 reference host.

The rehearsal owned one Compose project and PostgreSQL volume. Migration used
the owner role; serving used a separate restricted runtime login with the
supplied grants script. Supplier and merchant calls targeted an explicitly
approved internal loopback fixture. A local SMTP stub supported the required
SMTP/from/public-URL configuration; mail delivery was not verified. All accounts
were fictional `.test` identities. No real model provider or payment rail was
contacted, and the DeepSeek allowance was not used.

Owner registration and consent used the actual `/app/setup` frontend after
minting its setup token through the documented deployment API. Customer,
channel, sale and merchant setup then used APIs. This is a browser owner-setup
check plus API fixture setup, not the complete fresh-install UI journey.

## Executed candidate-image results

| Scope | Observed result |
| --- | --- |
| Owner frontend | Setup, consent, sign-in and business-context selection succeeded. Channel list/detail rendered in English and Chinese. Keyboard Enter opened a channel; reload retained the channel section and returned to its list. |
| Mobile frontend | At 390px, document width equalled viewport width in both locales. Tables and navigation retained their own horizontal scrolling. Screenshots were visually inspected. |
| Funding and customer consent | Invitation redemption succeeded; spent invitation replay was refused. A synthetic manual receipt and its retry funded exactly 100,000 minor units once. |
| Shared alias | `relay-public` selected OpenAI and Anthropic channels with distinct supplier model names. Whole responses and SSE passed for each; Anthropic tool SSE passed. |
| Settlement and retry | Five original calls settled 14 minor each: 70 total, available 99,930, reserved zero. Exact retries returned the retained result without another charge. Whole responses replay their stored response; streamed calls replay a JSON `oxsum.receipt`, not SSE. |
| Unsupported input | Image input was refused with HTTP 400 and unchanged balance. |
| Receipt boundary | Five customer receipts showed settled charges without `supplierAttempts`; owner receipts recorded the selected protocol and actual supplier model. The configured signing seed matched the exported public key. |
| External application | The separate Python consumer provisioned a customer and bounded key, retried signup/checkout, refused inference before payment, accepted a signed local merchant event once, retried inference without another answer/charge, rejected changed operation content, retained a receipt and refused reads after credential revocation. The candidate SDK verified its receipt offline. |
| Current Cala recovery | Backup manifest v3 restored into a new database. Reusing the target was refused. Recorded counts, accounting hashes and evidence roots matched; backup had zero open holds. The retained key and session worked. The original whole request replayed without charge, then a new request charged 14 minor: available 99,916, reserved zero. |
| Restored original proofs | All five original entry IDs, hashes and serialized entries were preserved after restore. All five request retries returned their stored whole response or stream receipt with zero additional charge. |
| Tool-fragment follow-up | One fresh restored Anthropic SSE assembled `weather({"city":"Paris"})`, ended with `tool_calls` and `[DONE]`, and charged 14 minor once. Its retry returned the receipt. Final relay-customer balance: available 99,902, reserved zero, spent 98. |
| Offline SDK | Ten original/restored proofs passed 100 checks with fetch disabled: genuine evidence, wrong entry/customer/origin/hash, changed description/amount, unknown protocol, missing sale and missing key. |
| Customer browser verification | Restored login, original tool-call receipt lookup and readable export succeeded. With the page's WASM already loaded and CDP network offline, the genuine proof verified and a changed expected hash failed. This checks inclusion/arithmetic/bound terms; the separate SDK checks also enforce retained identity and signed origin. |

The external-consumer candidate run covers a wallet top-up and one paid call.
It does not cover a plan/statement cycle or refunds. The broader development
command exercises additional cases, but cannot stand in for those candidate
journeys. The charge receipt component remains English in the Chinese locale;
the observed channel screens do not establish complete bilingual coverage.

### Rehearsal corrections

The first migration attempt refused a partial mail configuration before DDL:
`OXSUM_PUBLIC_URL` requires SMTP and sender configuration alongside it. Adding
the isolated local SMTP configuration resolved this harness error.

The first Python restore replay serialized JSON with extra whitespace and was
refused with 422. Retrying the original compact request bytes succeeded without
a charge. A later harness assertion incorrectly expected SSE deltas on replay;
it was corrected to the documented stored-receipt behavior. No product source
change was needed for these corrections.

### Evidence and retention

[Sanitized evidence](candidate-82212736/) includes the candidate manifest,
workflow evidence, runtime identity, reports, screenshots, release-notes draft
and `SHA256SUMS`. The candidate manifest describes the complete workflow bundle;
its image/SDK archives remain in that bundle, not in this documentation folder.

Raw proofs, private fixture scripts, local application store, credentials and
backup remain under the ignored
`local-notes/operator-launch/candidate-relay-20261203/` directory. They are not
committed. The browser space and isolated Compose services/volume were removed
after evidence collection. The archived exact-source tree and candidate bundle
remain available for a later rehearsal.

## Remaining scope and next action

- #744: full J01–J18 coverage is not claimed. Complete the remaining portal setup,
  commercial-cycle, refund, team and localization journeys on the frozen image,
  and distinguish each executed tier. Current recovery is a fresh Cala backup
  and restore with identical signing/sealing keys; it is not legacy conversion
  or an old-binary upgrade/rollback.
- #742: provision the declared Linux host, execute the actual eight-hour run and
  mixed/hot-account fairness checks, and meet the literal D09 throughput target.
  The separate local D09 run offered 6,000 calls, completed 5,875, skipped 118
  for capacity and seven for scheduler delay, and had zero request failures or
  final financial drift. Its 19.262/s completion rate misses 20/s. See
  [endurance evidence](endurance/README.md). #1307 completes the tooling only.
- #740: real-provider certification for the selected matrix remains absent.
  DeepSeek's shared allowance remains exhausted at five of five attempts, last
  used 2026-11-20 07:47 CST. Do not make another attempt under that allowance.
- #741: obtain and run the selected real PSP/refund certification. Local signed
  fixture events are not external certification.
- #745: two independent operator participants are still absent.
- #746: publication and deployment remain unselected and unauthorized.

No launch-complete claim follows from this record.
