# Post-incident gateway diagnosis, 2026-11-28

Status: bounded continuation complete on 2026-11-29; comparable baseline incomplete.
The new control has 26 completed points, one resource-stopped point and 11 unexecuted
points. The original 3/38 failed control remains preserved separately.

## Independent work scopes

- PR #1263 / issue #1261: reuse the application registry for reported closure.
  The regression rejects new CREATE SCHEMA attempts after warming one wallet;
  whole and SSE still settle once for the exact charge. It failed before the fix.
- PR #1265 / issue #1262: gate successful responses on confirmed financial closure.
  Whole/SSE evidence and closure faults fail on old behavior and pass after the
  fix. Actual lost COMMIT acknowledgements, zero charge, cancellation and replay
  are covered. 816 server cases plus 75 library cases have completed, with one
  intentional old HTTP-status expectation updated and rechecked separately.
- PR #1266 / issue #1264: shared physical-table design candidate. It preserves
  independent logical ledgers, accounts, proofs and locks, inventories core SQL,
  and requires old-process/worker/cache fencing before any layout switch.

The user explicitly selected review by the current agent, declined a sub-agent,
and authorized merging reviewed fixes after required checks. This supersedes the
independent-review prerequisite for this local continuation; no independent
review is claimed. PR #1263 merged as `9abad12e` on 2026-11-28. The response fix merged normally as `59a878ed` after all six required checks
and all three integration shards passed. The extra CI budget fix merged as
`320150e2`. No admin bypass or branch-protection change was used. The frozen
experiment composes both fixes and the harness; full comparable measurements
remain incomplete.

## Method and boundaries

Use `scripts/gateway-diagnostic.py` with frozen release artifacts and fresh
clones of the same closed seeds: 1,000 funded wallets, 10,000 keys, 200 seconds
at 5 offered requests/s initially, followed by one finite 20/s load step. There
is no warm-up; each run rotates round-robin through every customer. Immediate
whole responses report 128 input + 64 output tokens, or 192 minor per request.
Observer/audit pool: four; external safety connection: at most one; normal
server workers enabled. Neither a smaller population nor a weaker oracle is used.

Database settings remain shared_buffers=128 MiB, work_mem=4 MiB,
maintenance_work_mem=64 MiB and max_connections=100; PostgreSQL is 17.12.
The current Docker setting is 8 GiB, with 8,319,238,144 bytes visible to the VM;
the gateway and generator remain on the 24-GiB macOS host. This differs from the
failed original environment and the total 4-vCPU/8-GiB Linux reference. Other
local build/test activity is recorded. These single cold repetitions and the
shared host do not isolate throughput/latency differences statistically.

Every three seconds the external monitor records VM available memory, effective
and raw PostgreSQL cgroup memory, OOM counter, disk, connection states/waits and
competing processes. Limits: 1.5 GiB VM available, 5.8 GiB effective PostgreSQL
usage, 8 GiB disk free, no new OOM, at most one missed observation, 720 seconds
wall time. A stop kills only the owned run's process group and preserves its DB.
The effective-memory figure subtracts inactive file cache; it is a container
sample, not a per-backend peak or a complete allocation attribution.

The first diagnostic source is `f3f2e1704d5d45a62ce97bba540f68ae1b923384`:
unchanged production control plus the baseline observer and wallet-open trace.
Frozen artifact identity: `baseline-evidence/artifacts-diagnostic-original/identity.json`.
Wallet-open counts cover the server process, including its normal workers;
observer/audit wallet opens are outside that trace and remain separately pooled.

## Completed diagnostic observations

| Artifact / profile | Serving pool limit | Rate/s | Completed / offered | Server wallet opens | PG effective peak MiB | p95 completion ms | Oracle |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Original / legacy | 4 | 5 | 1,000 / 1,000 | 1,000 | 1,599.1 | 90.313 | passed |
| Original / reported | 4 | 5 | 1,000 / 1,000 | 2,000 | 1,795.2 | 136.181 | passed |
| Cache fix only / reported | 4 | 5 | 1,000 / 1,000 | 1,000 | 1,815.9 | 105.260 | passed |
| Cache fix only / reported | 30 | 5 | 1,000 / 1,000 | 1,000 | 2,077.3 | 146.206 | passed |
| Cache fix only / reported | 30 | 20 | 4,000 / 4,000 | 1,000 | 3,257.0 | 118.802 | passed |
| Both fixes / reported | 30 | 20 | 4,000 / 4,000 | 1,000 | 3,189.2 | 121.710 | passed |

All six completed runs served requests for every one of the 1,000 customers,
ended with zero open holds/pending recovery, had no new OOM or safety stop,
and retained their databases. The original legacy, original reported,
cache/pool-4 and cache/pool-30 runs recorded 23, 0, 3 and 47 competing-work
samples respectively; all except original reported were load-system-limited.
These are whole-run memory samples including audit, not isolated serving RSS.
Do not attribute latency or memory differences entirely to a single mechanism.

The exact repeated-open count corroborates the separately reproduced registry
bug: the cache-only fix removes the second open per request. It does not remove
the physical schema/index families or establish lower memory use: the observed
pool-4 peak remained about 1.8 GiB. Source for the cache-only executable is
`f8f431073b6f8cfa6313b04efee896cc164a59ce`, with artifact identity in
`baseline-evidence/artifacts-diagnostic-cache/identity.json`. The response
contract fix is deliberately absent from this one-variable comparison.

The 20/s step completed all 4,000 requests with exact per-operation/per-customer
charges, no recovery intervention, zero leaked holds and verified representative
proofs. It retained at least 4.60 GiB VM available memory and observed at most
16 client backends in its database, including audit. It recorded two competing
work samples and remains load-system-limited. This establishes a finite
whole-response result in this environment, not a steady-state capacity claim.

Pool size is a ceiling, not an actual connection count. The first three runs
observed at most eight client backends in the run database, including the audit
pool. The pool-30 run observed at most nine. A low-rate pass therefore does not
establish the memory cost or safety of 30 simultaneously active serving
connections. Even the finite 20/s step cannot substitute for five formal
repetitions, paced SSE, fairness, saturation or endurance.

## Combined-fix checks and review

Experimental source `9945e434fda4fa42699de379749dc2c8384ee2f9` includes the
harness, cache reuse and durable-success fix. Its gateway SHA-256 is
`c3d24749ecbc7f78cd3a5d0384b7b9fedbde39d6cc782212067098c0bcf1d345`;
the runner remains `25541296138c4a0725bb444dbe829609a94130a70a84906c46ce140b59775454`.
All checks completed: 172 focused cases, 2,646 workspace nextest cases,
29 process-shared cases, pinned formatting and strict core/server Clippy.
The 35 nextest exclusions include the separately executed process-shared
modules and opt-in cases. The generative suite passed but reported that its
scratch database could not be dropped; it is retained under the existing
scratch cleanup policy. The frozen release build succeeded.

Self-review checked both Turn constructors, cached/cancelled closure paths,
transaction rollback after ownership loss, durable-zero classification,
ambiguous COMMIT confirmation, terminal suffix bounds, protocol completion
markers, partial-charge and same-key replay semantics. A stale transaction
comment was corrected. During the production branch rebase, a baseline-only
proof export fixture was accidentally retained; it was removed, restoring
production tests to the original fix plus the cache regression. The final
rebased branch's strict server Clippy passes. Production behavior matches the
fully tested experimental composition, with baseline observations excluded.

The first frozen combined diagnostic stopped before requests at 24.8 seconds
when host free disk fell below the declared 8-GiB floor after compilation.
No oracle or customer-coverage pass exists for that stopped run. Its database,
preflight and trace remain retained. After confirming no build was active,
only reproducible debug incremental artifacts were removed; available host
disk rose to about 17 GiB. The retry used a new output/database and passed:
4,000/4,000 completions across all 1,000 customers, exact charges, no recovery,
zero open holds, no pending recovery and verified proof. It observed at most
15 client backends in the run DB, 3,189.2 MiB effective PostgreSQL memory,
at least 4.73 GiB available VM memory and 15.08 GiB free host disk. All 108
safety observations succeeded. Its 44 competing-work samples retain the
load-system-limited label; it is still a bounded cold diagnostic.

CI shard 1 of response-fix run 46140934930 hit its 15-minute job cap twice,
without an assertion failure; attempt 2 had completed 844/886 selected cases.
Issue #1267 / PR #1268 changed only that job budget to 20 minutes, retained the
three partitions and all tests, and still fails on timeout. Its three shards
passed (15m03s, 11m09s, 14m44s), along with all required checks; it merged
normally as `320150e2`. The non-required Entire check reported no approved
reviewer, with CI/findings/up-to-date gates passed. The user-authorized
current-agent review does not claim an independent approval. Branch protection
was unchanged. The response fix is now based on that main at `1425b9e1`;
its production diff is identical to the earlier reviewed `afb9f24f`.

The first exact-source C1 run with proof export failed after 171 passes at the
warmed-wallet regression. The production whole request and charge had passed;
the optional test-only proof exporter then created a fresh `Tenants` registry,
triggering the regression's deliberate `CREATE SCHEMA` rejection. The exporter
now uses `Wallet::open_existing` so proof inspection cannot bootstrap storage.
Experiment `f98e2170` differs only in this helper; its artifact freeze records
new build metadata. The failed C1 output/proofs and 35 unexecuted server cases
are retained. The fresh C1 run passed 207 server and 39 core tests, with all
required named fixtures executed. Its 96 independently verified proofs cover
10 outcome/arithmetic classes (capped, client_cancelled, estimated, hold,
released, swept, unpriced, upstream_error, upstream_unreachable and usage),
with no arithmetic mismatch. The new gateway hash is
`6c9459d13cb897889fe5f6ed2bb9120fa241fb9347a09333628bc6e72570ed18`;
the runner hash is unchanged. H0, process-loss and the formal matrix must use
this new freeze; earlier diagnostic artifacts remain unchanged.

## Guarded continuation

`scripts/gateway-baseline-guard.py` requires a clean experiment checkout at the
frozen artifact source and verifies both executable hashes before any workload.
It runs the existing C1, H0, process-loss or 38-point matrix with the same
financial oracle and original workload. Every three seconds an external parent
checks the diagnostic resource limits; two consecutive missing observations
also stop the run. The parent terminates only its own child process group and
preserves the output and failed database. Six subprocess-based guard tests
cover resource limits, missing observations, finite budgets, normal/failing
child exits and isolation from an unrelated process.

Wall limits are explicit: 900 seconds per matrix point, 1,200 seconds for C1 or
H0, and 1,500 seconds per process-loss case (including the unchanged 900-second
strict evidence window). C1 must show all named required tests, and process-loss
must report all cases passed. Passing the guard is an execution/safety result;
proof coverage, complete measurement coverage and validity still govern
baseline readiness. C1/H0 use the experiment's debug test harness; release
artifacts execute only the process-loss and performance lanes. Other local
work is recorded under the user's accepted shared-environment policy.

## New-control historical result

H0 completed on `f98e2170` with all 1,000 funded wallets / 10,000 keys and a
peak of 100 upstream streams. All 5,935 requests had exact financial outcomes:
41,545 minor expected and charged, zero balance drift, zero open holds and no
failures. The p95 overhead upper bound was 64.604 ms (the <100-ms target passes).
Its historical submitted-count/scheduling-time rate was 19.7832/s, so the >=20/s
target remains unmet. The complete historical lane took 414.6 seconds including
build, provisioning, measurement and checks; no safety stop or competing-work
sample was recorded. This legacy debug-harness result cannot stand in for the
new release reported-usage matrix or its workers-enabled behavior.

All six new-control SIGKILL/restart cases passed on the frozen release:
received, admitted, dispatched, upstream_headers, usage_checkpoint and settled.
The first four closed at zero as independently expected; checkpoint and settled
loss preserved exactly 192 minor. All holds/recovery records closed, and replay
never increased provider receipts. Recovery took 1.42, 61.51, 62.57, 62.59,
56.64 and 0.42 seconds respectively. Ordinary workers and original lease/evidence
windows were retained; no recovery row was backdated. The guarded 38-point
matrix then began from fresh seeds and output, without reusing original points.

## Final local-control result

The same frozen experiment completed 26 of 38 planned points over about four
hours before the external guard stopped legacy P2 at 80/s. All 20 primary
P0/P1 repetitions completed their 120,000 measured requests with exact financial
outcomes and no recovery intervention. Four completed legacy capacity points
added 22,500 correctly settled requests. Two direct calibrations completed
12,000 requests and bypassed billing. All completed billing points ended with
zero open holds or pending recovery and passed the original oracle.

| Profile / lane | Repetitions | Completion p95 median, ms | Range of run p95, ms | Limited runs |
| --- | ---: | ---: | ---: | ---: |
| Legacy P0 | 5 | 44.720 | 41.973–50.108 | 1 |
| Legacy P1 | 5 | 5,050.460 | 5,047.150–5,056.865 | 2 |
| Reported P0 | 5 | 66.285 | 51.476–99.482 | 1 |
| Reported P1 | 5 | 5,086.680 | 5,073.086–5,686.128 | 3 |

The limited label records competing work or a generator/mock constraint; it is
not a financial failure. Point 09 also had higher pool/transaction tails; this
shared-host run does not isolate a single cause for its slower stream result.
C0 SSE's limited label came from 18 competing-work samples, not a failed jitter
threshold (mock p99 4.274 ms; dispatch p99 6.880 ms). Docker CLI CPU observations
include an implausible 6,854.68% sample on the 12-CPU host; raw values remain
retained, but that sample is not accepted as actual utilization or bottleneck
attribution. Memory guard values come from separate cgroup/VM observations.

| Legacy P2 offered/s | Completed / planned | Completion p95, ms | Outcome |
| ---: | ---: | ---: | --- |
| 5 | 1,500 / 1,500 | 5,079.567 | Complete, oracle passed |
| 10 | 3,000 / 3,000 | 5,048.593 | Complete, oracle passed |
| 20 | 6,000 / 6,000 | 5,038.091 | Complete, oracle passed |
| 40 | 12,000 / 12,000 | 5,068.275 | Complete, oracle passed |
| 80 | 13,957 recorded completions / 24,000 planned | Incomplete interval | Stopped at memory ceiling |
| 160 | Unexecuted | — | Guard stopped the sequence |

At point 27, PostgreSQL effective cgroup memory reached 5,974.5 MiB, exceeding
the predeclared 5.8-GiB ceiling; VM available memory was about 1.65 GiB. Up to
34 client backends were observed in that database, including the four-connection
observer pool. The configured serving pool was 30. No new OOM occurred and the
shared PostgreSQL service was never restarted. Effective memory fell after the
owned workload stopped. This is a measured resource boundary, not evidence
that increasing shared_buffers or work_mem would solve the physical-layout cost.

The 80/s output contains 14,025 measured outcome rows: 13,957 completed, seven
protocol errors and 61 generator-capacity drops. The last recorded completion
was 180.381 seconds after the first measured scheduled arrival; the planned
interval was 300 seconds. The 9,975 missing outcome rows include in-flight or
unrecorded work and arrivals whose deadlines had not yet arrived. They are not
all request failures. No full-interval throughput, complete financial oracle,
or clean-path pass is assigned to this point.

### Recovery audit of the stopped point

The original stopped DB `oxsum_baseline_238d1864e2_27` remains unchanged. Normal
workers ran without new provider/client traffic on a clone,
`oxsum_baseline_recovery_238d1864e2_27`, with a separately declared pool of four,
the unchanged 30-minute hold timeout and a 2,100-second safety bound. The 406
active operations/open holds closed in 379.223 seconds as zero-charge swept
operations. Final active operations, open holds and pending recovery were all
zero. Previously succeeded operations were unchanged.

A read-only export checked all 1,000 customer ledgers and all 15,570 final
operations against usage rows and individual ledger postings. All 15,157
recorded completed responses (1,200 warm-up plus 13,957 measured) matched the
independent 192-minor expectation. Customer funding minus settled charges
matched final balances, each ledger entry balanced, reserved funds were zero,
and operation/usage/ledger ownership, entry identities and charges agreed.
There were no duplicate settlements. The seven incomplete SSE responses had
already committed exactly 192 minor each; they remain protocol errors. An
error does not imply that provider execution or durable charging did not occur.
The audit does not assert client delivery for unrecorded work, exported-proof
coverage for this stopped point, or recovery-free performance.

The full per-run tables, counter definitions and remaining gaps are in the
[control report](evidence/gateway-diagnosis-2026-11-28/control-report/report.md).
The baseline stays incomplete: reported P2, all fairness cases, legacy 160/s,
S0 and the Linux reference are unexecuted. The historical H0 throughput target
also remains unmet. Retain the fixed oracle and 1,000-wallet population; a
separately reviewed resource/storage candidate is required before claiming the
failed 80/s envelope. Shared-table PR #1266 is design only. No ledger migration
or physical-layout rewrite was performed.

## Conclusions and remaining attribution

1. The shared identity tables already contain all users, organizations, members
   and keys. The multiplicative objects belong to the accounting engine's
   independently initialized customer ledgers: 11 tables, 26 indexes and one
   view each. The cache fix does not change that physical design.
2. Reported closure created a new registry and repeated wallet bootstrap on
   every request. The deterministic warmed-wallet regression and the measured
   open counts establish this defect independently of the OOM attribution.
3. A successful protocol response could precede a confirmed durable financial
   result. Isolated database faults reproduce it without resource pressure.
   This is a correctness defect even when a larger Docker VM avoids OOM.
4. The read-only 1,000-ledger probe demonstrates session metadata amplification
   (about 220.8 MiB allocated in that session, stable on repetition). It is not
   RSS, and multiplying it by the configured pool maximum would not reconstruct
   the incident. Actual session usage, audit work and VM limits matter.
5. Increasing Docker from the old 3.81-GiB visible VM to its new 8-GiB setting
   made these finite diagnostics possible. With cache reuse, the 20/s whole
   diagnostic passed. The new control also completed primary paced SSE and legacy capacity up to
   40/s, but stopped at the 80/s memory ceiling. Neither result establishes
   larger populations, sustained 80/s service or endurance.

The measured result now bounds this experiment: 40/s completed once under the
declared local conditions; 80/s hit the memory guard. The short-term fixes are
merged, but the storage cost remains. The next capacity step needs a separately
reviewed storage/resource change and a fresh matched control. No further pressure
run, larger connection cap, weaker oracle or smaller population is used to turn
this stopped target into a pass.

## Historical correction

H0/D09 already opened and funded all 1,000 wallets. The one-ledger test was the
separate identity/lazy-migration smoke. H0 had legacy billing, disabled workers,
five-second streams and an in-process debug harness. Reported P0 had immediate
whole responses, normal workers and release processes. Schema count alone is
insufficient to explain the OOM; repeated opens and per-session metadata are
separate measured mechanisms.

## Evidence

Retain raw diagnostic output, databases and frozen binaries under
`.worktrees/baseline-evidence/`. Deterministic pre-fix failures and repair checks
are curated in [the diagnosis evidence directory](evidence/gateway-diagnosis-2026-11-28/README.md).
The original incident DB and immutable original bundle are unchanged.

The separately archived reviewed-control bundle is
`.worktrees/gateway-reviewed-control-evidence-20261129.tar.gz` (656,663,838 bytes),
SHA-256 `3c7dadca9d31a22a800a3954e34db212db45699c6ac2fac09ad2e94014202bcb`.
All 1,210 packaged files were read back and verified against their byte digests.
It includes the frozen executables, correctness gates, all 27 started matrix
points and recovery audit. Synthetic credential files and `.env` are excluded;
unrelated host process lists are removed with original hashes retained. This
new bundle does not replace the original pre-fix bundle. Source for reproduction
remains the recorded experiment; newly generated credentials/DBs are required.
