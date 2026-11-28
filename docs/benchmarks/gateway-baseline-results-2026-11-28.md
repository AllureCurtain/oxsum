# Gateway baseline v1: local execution on 2026-11-28

**Local baseline incomplete.** The full-population matrix stopped after its
third point because PostgreSQL suffered an OOM kill and six completed responses
failed the independent settlement expectation. The remaining 35 points were not
executed. Issue [#1260](https://github.com/AllureCurtain/oxsum/issues/1260) tracks
the investigation. The runner and evidence are reviewable in
[PR #1259](https://github.com/AllureCurtain/oxsum/pull/1259), under #1258 / #742.
No integration or production billing fix was made, and nothing was merged.

## Environment and identity

The user explicitly selected the currently occupied local environment. The
run used `--allow-competing-work`, retaining interference and attribution limits.
This does not meet the isolated 4-vCPU/8-GiB Linux profile. S0 endurance was not run.

| Item | Recorded value |
| --- | --- |
| Host | macOS arm64, Apple M6, 12 logical CPUs, 24 GiB RAM |
| Docker VM | 12 logical CPUs, 4,093,521,920 bytes total RAM (about 3.81 GiB) |
| Database | PostgreSQL 17.12, existing loopback Docker volume |
| Database image | `sha256:f9cf3e1f0066f0eb0c48707d864f0ac5941e9ff454a072077d97a4d278d07d73` |
| Production control | `ee1750d58adfdd41a6ed03afc268fa460d6dfb69` |
| Instrumented executable source | `00a0b6681f5c90a9536c3fe4c374e3801f555c84` |
| Matrix driver commit | `14734843227a3d7f4fa1348b55cc9373b94367d2` |
| Gateway SHA-256 | `9149015c4db12c1bbb3e3dea97674b66a665cd53e5b9ea8ec9e483e17f4a85b3` |
| Runner SHA-256 | `fcd2e9ded79219a002867c125502134b7501b4675cffbe6929c0cc584c7c5794` |
| Rust | 1.99.1; release gateway and runner, historical debug H0/C1 harness |
| Connections | 30 serving, 4 observer |

The seed was checked against the actual template database: 1,000 customer
accounts and 10,000 keys. Each performance point cloned the closed template,
retained 120 seconds of 10/s warm-up history, and scheduled a 300-second offered
interval independently of completion. Main fixture usage was 128 input + 64
output tokens, one minor unit per token, with 1,000,000,000 minor units funding
per account. Strict policy acceptance used the supported publication/consent flow.

## Executed matrix points

| Point | Completed / offered | Completion p50 / p95 / p99 (ms) | Financial/clean result |
| --- | ---: | ---: | --- |
| C0 whole, direct 20/s | 6,000 / 6,000 | 0.378 / 0.916 / 1.334 | Passed; no gateway billing |
| C0 five-second SSE, direct 20/s | 6,000 / 6,000 | 5,001.939 / 5,003.878 / 5,018.308 | Passed; no gateway billing |
| Reported P0, immediate 20/s, repeat 1 | 5,769 / 6,000 | 101.553 / 878.331 / 5,032.315 | Failed; database OOM and six settlement mismatches |

All three points carry load-system limitation flags. Their resource samples
observed competing builds/tests 56, 23 and 12 times respectively across warm-up,
measurement and audit. These flags must accompany any comparison; the values are
not isolated gateway capacity. The third point also had one unavailable database
resource sample and 11 unavailable Docker samples during recovery. Its completion
percentiles describe successful protocol responses only; 203 HTTP 429
`POOL_BUSY` and 28 HTTP 500 responses remain in the 6,000-request denominator.

The third point offered and submitted all intended requests, with no generator
drops. The fixed interval completed before its financial audit stopped the
matrix. No subsequent repetition, P1 gateway point, P2 sweep or P3 fairness point
was run. Small exploratory probes remain available but cannot fill those gaps.

## Database failure and settlement evidence

At **2026-11-28 18:09:14 Asia/Shanghai** (10:09:14 UTC), Docker emitted an OOM
event. The cgroup recorded `oom_kill 1`; PostgreSQL logged backend PID 40949
terminated by SIGKILL while waiting for an advisory transaction lock, then
terminated its remaining backends and reinitialized. It accepted connections
again at 10:09:21.711 UTC. These facts establish a database process loss during
the measurement. They do not identify the complete VM-wide memory cause.

Sampled PostgreSQL container memory peaked at 3,453.952 MiB; gateway RSS at
733.203 MiB; generator/mock RSS at 132.125 MiB. Samples include warm-up and audit
and are not simultaneous continuous peaks. PostgreSQL CPU reached 410.6% in a
sample, where 100% represents one logical CPU. Full traces include database
waits, transaction ages, WAL position, job timing and process observations.

The ordinary workers repaired 43 operations. Client drain was followed by
95.657 seconds of additional financial closure. Final open holds and pending
recovery were both zero. The full point, including warm-up, had 6,963 succeeded
and 44 failed durable operations; pre-admission refusals need no operation.

Six clients received complete HTTP 200 responses with the fixture's identity,
model, terminal reason and reported usage. Their corresponding operations
ultimately became `failed` / `released`, charging zero. Recovery recorded
`lookup_unavailable_unresolved_waived`, `worker_lost` and no durable observed
usage. Each customer's final available balance was 192 minor units above the
successful-response fixture expectation:

| Accounting total, including warm-up | Minor units |
| --- | ---: |
| Independent successful-response expectation | 1,338,048 |
| Actual recorded charges | 1,336,896 |
| Difference across six customers | 1,152 |

This is a failed clean-fixture expectation and a client/settlement state mismatch,
not evidence of double-entry imbalance, duplicate charging or customer loss.
Unknown evidence was waived under the existing policy. The relevant serving
path logs settlement persistence failure and returns no charge; it can still
complete the whole response. Changing that behavior or recovering missing
usage requires an explicit policy/implementation review in #1260. No late debit,
forced settlement, replay, quota change or silent oracle relaxation was performed.

The failed database `oxsum_baseline_4e51a5831d_3` remains intact. The stopping rule
was enforced; continued pressure or a lower-load substitute would not establish
the required baseline.

## Historical and correctness lanes

Historical H0/D09 (`crates/server/tests/server/capacity.rs:147`) already
opened and funded every one of its 1,000 customer wallets and asserted the
ledger-schema count. The separate `business.rs:279` identity/lazy-migration
smoke retained one ledger. The initial memory assessment conflated these
scopes; table count alone does not explain the difference between H0 and the
reported P0 incident. Billing/recovery paths, normal workers, stream timing
and process topology also differ. The retained assessment has an appended
correction; its original text and read-only probe remain available.

H0-c retained the original debug harness, disabled workers, funding, timeout,
100 slots and skip-tick semantics. It completed 5,912 requests with zero failures,
41,384 minor units charged exactly, zero drift, zero holds and zero reserved.
Its submitted/scheduling-time rate was **19.7065/s**, so the **>=20/s target is
unmet**. P95 overhead upper bound was **71.050 ms**, below 100 ms. Five samples
observed competing work; no isolated-performance claim follows. H0-b and earlier
failed setup attempts remain preserved; no best-run selection fills a gate.

C1's explicit required-test mapping passed: 198 distinct server tests and 39
core tests across the main and supplemental runs. Eighty-two exported proofs
passed the independent verifier across nine top-level outcome/arithmetic classes.
Cache attribution is also represented inside usage proofs. Content/inclusion,
integer arithmetic and price binding have their documented scopes; they do not
certify provider truth or external witnessing.

All six dedicated SIGKILL/restart boundaries passed on the frozen release
artifacts. Expected charges were zero before durable usage and 192 afterward.
Recovery took 1.406 s at receipt, about 62.6 s after admission/dispatch/headers,
56.649 s after usage checkpoint, and 0.415 s after settlement. There were no
additional paid provider receipts on replay and no final reservation leaks.
These small deterministic faults do not override the full-population failure.

Validation also includes 2,662 passing workspace tests with six opt-ins skipped,
four runner unit checks, strict core/server Clippy, pinned formatting, frontend
and verifier WASM builds, and completed core/server doctest runs (zero discovered).
Later Python/report-only changes reuse those checks; syntax and actual failed
bundle handling were checked separately. PR CI status is authoritative for the
current branch, not a release or baseline-readiness certificate.

## Reproduction and evidence

The [runbook](gateway-baseline.md) describes the build and lane commands. The
formal command was:

```sh
python3 scripts/gateway-baseline.py --mode matrix --allow-competing-work \
  --output /absolute/new/matrix \
  --binary /absolute/frozen/artifacts-b/oxsum \
  --runner /absolute/frozen/artifacts-b/gateway_baseline
```

Use the recorded artifacts and manifests, a fresh run ID/output/database, the
same population, worker configuration, instrumentation and declared environment.
Do not repeat pressure against the retained failed database. First resolve or
explicitly revise the blocked environment/behavior contract in #1260; any new
production behavior needs a new common control before integration comparisons.

The [curated evidence index](evidence/gateway-baseline-2026-11-28/README.md)
contains generated per-point tables, exact summaries, coverage, six anomalous
client/operation/usage/recovery records, OOM evidence and digest inventories.
Complete raw evidence, exploratory/failed attempts and frozen executables remain
at `/Users/yao/dev/projects/oxsum/.worktrees/baseline-evidence`. Synthetic credential
files stay outside the distributed bundle. The local result does not authorize
Linux certification, endurance completion or integration acceptance.


## Authorized continuation after review

The original control remains failed at 3/38. Its raw evidence, database and
frozen artifacts remain intact. New deterministic fixtures reproduced both
whole-response success after a failed evidence/closure write and premature SSE
finish/DONE markers. These are isolated scratch-database failures, not another
shared-cluster outage; desired invariants fail on unchanged main, rather than
being marked expected-pass acceptance.

Production prerequisites are separated: #1261 / PR #1263 reuses the application
wallet registry; #1262 gates protocol success on confirmed financial closure.
The baseline PR contains diagnosis and evidence only. A shared-table backend
with independent logical ledgers remains a design candidate; narrow fixes and
bounded measurements must first establish whether it is required for the
stated target. Any new control is composed and frozen on an experiment branch.

Docker now has an 8-GiB setting (7.75 GiB visible in the VM); this is a new local
environment identity. Finite diagnostic runs use fresh databases, all 1,000
funded wallets, explicit resource stops and recorded observer/audit connections.
Neither additional memory nor smaller serving pools convert the old run into a
pass or establish the isolated Linux reference. Original points are comparison
evidence only, not passed points in the future matrix.

## Post-incident continuation

The original outcome and artifacts above are preserved. Follow-up bounded
diagnostics, deterministic regressions and separate prerequisite PRs are
reported in [the post-incident diagnosis](gateway-diagnosis-2026-11-28.md).
Those new-environment runs do not count toward this failed 3/38 matrix.
