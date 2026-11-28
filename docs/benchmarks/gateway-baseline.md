# Reproducible gateway baseline v1

Issue #1258 implements the [adopted specification](gateway-baseline-v1.md),
under #742. This is a local rehearsal tool. Reference Linux certification,
S0 endurance, and integrations are separate gates. A successful command is
not by itself the `local baseline ready` decision: inspect all required lanes,
correctness coverage, five repetitions and artifact manifests.

The [2026-11-28 local execution](gateway-baseline-results-2026-11-28.md) stopped
after 3 of 38 matrix points on a PostgreSQL OOM and six successful-response
settlement mismatches. Its evidence is preserved; local readiness is blocked
by #1260 and the unexecuted comparison points.

The control production source is `ee1750d58adfdd41a6ed03afc268fa460d6dfb69`.
The only serving changes are optional phase/pool observation and fault suspension.
With `OXSUM_BASELINE_EVENTS` unset, no file or ingress middleware is installed.
The `OXSUM_BASELINE_PAUSE_STAGE` switch applies only when an event sink exists;
it deliberately suspends a dedicated fault process. Never enable it in a
serving deployment. Performance runs leave this switch unset.

## Build and run

Use the shared worktree Cargo target, serialize heavy Cargo commands, and
finish builds before measuring. PostgreSQL must be local and available. No
provider, mail, payment or cloud credentials are loaded by the child server:
it gets a clean environment and an empty local `.env`.

```sh
docker compose -p oxsum up -d postgres
npm --prefix web ci --ignore-scripts
npm --prefix web run build
bash scripts/build-verify-wasm.sh
cargo build --locked --release -p oxsum-server --bin oxsum --example gateway_baseline
python3 scripts/gateway-baseline.py --mode probe --output /absolute/new/probe
python3 scripts/gateway-baseline.py --mode c1 --output /absolute/new/contracts
python3 scripts/gateway-baseline.py --mode faults --output /absolute/new/process-loss
python3 scripts/gateway-baseline.py --mode h0 --output /absolute/new/historical
python3 scripts/gateway-baseline.py --mode matrix --output /absolute/new/matrix
```

Use `scripts/gateway-baseline-report.py --matrix MATRIX --contracts C1
--faults FAULTS --historical H0 --output NEW_REPORT` to audit completed lane
coverage and write the report, readiness status and SHA-256 evidence inventory.
`scripts/gateway-baseline-cases.json` maps the required C1 cases to named tests;
the report requires their executed pass evidence.
It exits nonzero for missing, exploratory or invalid points, or load-system-limited
primary/calibration/fairness points. Constrained P2 sweep points remain valid
overload observations with explicit attribution limits;
it never fills missing measurements from a successful probe.

`--binary` and `--runner` accept exact existing executables. The wrapper uses
Cargo metadata to find the shared target when they are omitted. It never
builds during a performance point. `BASELINE_DATABASE_URL` overrides the
loopback development PostgreSQL endpoint (default local postgres credentials).
The H0/C1 lanes use the existing test harness and keep its debug build profile.
Build those before running any new performance lane.

When explicitly measuring an occupied local environment, add
`--allow-competing-work`. This records the policy in the manifest and permits
preflight to continue while other builds/tests exist. Runtime interference,
load-system limitations, financial checks and readiness gates remain unchanged.
Such results describe the observed environment; they do not establish isolated
gateway capacity. Docker resource output retains the original CLI trace beside
parsed NDJSON records.

Every output directory must be new. Failed runs preserve their database and
all partial evidence. Successful points are audited before their own cloned
database is removed. Template databases are retained so evidence can be
investigated; their names and all configured identities are in workload.json.
Only the `oxsum_baseline_` namespace is accepted by the runner's create/drop
commands, and dropping refuses active connections. Synthetic credential files
are mode 0600 and live outside individual result bundles; do not distribute
these files. They are not needed to inspect the recorded proof or oracle.

Each new point starts a production release `oxsum` child with its real workers,
a four-connection observer, a 30-connection serving pool, and a local provider.
The seed uses domain APIs for owner setup, customers, exact key population,
funding, limits, and explicit v2 policy publication/acceptance. A closed seed
database is cloned for every repetition. Wallet funding is 1,000,000,000 minor
units per customer. There are no subscription/promo pools in performance
fixtures; their recovery behavior belongs to the C1 contract suites.

There is one synthetic model/channel and credential. Prices are one minor unit
per input/output token, and usage is 128 + 64 = 192. The request contains a UUID
plus 512 ASCII bytes and max_tokens=64; the actual byte-based admission bound
covers the scripted usage. Supplier rates are absent, so cost stays unknown.
Automatic client retries and caching are off. Legacy has an unconditional
bounded 429 retry with no public disable switch: the success-only mock does
not trigger it, and the oracle requires exactly one provider receipt/attempt.
This limitation must accompany comparisons; changing retry behavior is not
part of the control.

## Evidence and metric interpretation

The schedule is materialized before the clock starts. Absolute arrival times
are independent of completions, with a 1,024-request ceiling and explicit drops.
Every scheduled arrival has a result, including capacity and scheduler drops.
Warm-up rotates the same population at 10/s for 120 seconds; its requests are
fully audited separately. A measurement-start snapshot checks subsequent
balance deltas, retaining warm-up ledger history. A short probe uses 10 accounts,
20 keys, two seconds of warm-up and four seconds at 5/s and is exploratory.

SSE metadata is immediate, first content at 200 ms, 100 content events at 40 ms
spacing, and usage/finish/DONE at 5,000 ms. Each actual emission is recorded.
First byte, first decoded visible content and protocol completion are separate.
Both submission-relative and schedule-relative percentiles use nearest rank,
with counts. Content gaps are event gaps, not tokenizer measurements. The
load-system diagnostic threshold is declared as p99 scheduling/emission delay
above 20 ms; such a point is labeled limited, rather than attributed to oxsum.

The opt-in event sink correlates ingress, identified operation, admission
commit, dispatch send boundary, upstream headers, usage checkpoints, durable
settlement and background recovery. A due-queue poll is recorded separately
from a worker that actually closes an operation, so a losing claim does not
masquerade as a repair. Dispatch is a local send boundary and
needs the independent mock receipt for delivery evidence. The sink writes
synchronously; equivalent instrumentation is required for future candidates.
Phase durations within a process use a monotonic clock. Cross-process settlement
latency/lag uses an explicit startup wall-clock mapping and retains negative
values. This is an approximation with clock-alignment limitations, not a
pure database commit timestamp. Database timestamps are diagnostic only.

Goodput uses successful, correctly settled operations with first content <=300
ms and completion <=5,100 ms. These are declared initial SLOs, not an assertion
that they were achieved. The per-request latency minus scripted wait is an
overhead upper bound. C0 has no financial admission/settlement or billing goodput.
Throughput over the offered interval and including client drain remain separate.
`settlement-drain.json` records the additional wait for financial closure.

Resource evidence includes gateway/runner process CPU/RSS, Docker database
CPU/memory, competing build/test processes, PostgreSQL activity/wait categories, transaction counters,
database size/WAL position, jobs and `/metrics` snapshots every five seconds.
Active transaction ages are sampled, and admission/settlement transaction phases
are timed separately. Safety stops are declared at 4 GiB RSS per owned process,
20 GiB database size or less than 2 GiB free output disk; stop evidence and the
database remain. SQLx pool acquisition durations are recorded in server.log when the sink is
enabled. Snapshots are not a full trace of every PostgreSQL lock or transaction. The
manifest records the host and Docker envelope; generator and mock share the
local host, so this is not the reference profile. `load_system_limited`, missing
phase events, resource sampling errors and recovery interventions are visible
and must not be turned into a clean readiness pass.

The oracle calculates 192 from fixture values, checks each operation's tenant,
key, attempt count, raw usage, immutable settlement and terminal state, then
each customer's opening balance, measured delta and final reservation. Unknown
supplier cost must remain null. An interrupted call with a provider receipt but
without independently matched raw usage is inconclusive, not automatically a
192-minor charge or money drift. The runner preserves that point for policy
review and cannot grant readiness; known observations remain checked. Representative serialized proof bundles are
checked by the pure verifier; price binding and arithmetic status are recorded
separately. An inclusion proof does not certify upstream truth or customer
receipt. C1 exports additional proof classes with the same independent checker.

H0 is untouched: its submitted/scheduling-time `admitted_per_second` is retained
but labeled accurately. It has 100 slots, skip ticks, five-second streams,
original funding, a 90-second timeout and no job worker. Its original targets
remain explicit and are never replaced by the new runner's results.

## Correctness coverage

C1 runs the gateway, operations, faults, cache, serving, tasks, heads and
entitlement server suites plus usage recovery, billing policy, admission and
operation core suites. Logs identify executed tests; a successful empty
selection is insufficient. Representative gateway settlement and strict stream
proofs are exported by an opt-in test hook, which independently checks their
content/inclusion and rejects arithmetic mismatch.

The process-loss runner separately uses real SIGKILL after observed ingress,
admission commit, durable pre-send attempt, upstream headers, usage checkpoint
and durable settlement. A parked stage is specific fault instrumentation, not
performance behavior. The replacement starts ordinary workers. No lease or
financial row is backdated. The evidence records the 60-second operation lease,
900-second strict window, 60-second sweep interval, five-second worker poll and
300-second job lease. Replays after admission must not issue another paid POST.
Before usage evidence the independent expected charge is zero; after the pinned
128/64 checkpoint it is 192. Post-settlement loss must preserve that one charge.

Review all distinct fixture outcome classes and supported surfaces against the
adopted specification before accepting C1 coverage. The selected existing tests
retain their own synthetic token counts and expected prices; do not relabel
them as the 192-minor performance fixture.


## Bounded post-incident diagnosis

`scripts/gateway-diagnostic.py` runs exactly one fresh clone of a closed
1,000-funded-wallet/10,000-key seed. Specify its source workload, frozen binary,
runner, new output path and pool (4, 8 or 30). It schedules 5/s for 200 seconds by default (`--rate 20` is an explicit
subsequent load-step diagnostic),
without warm-up, touching every customer round-robin. Compare legacy and
reported at the same small pool first; only compare 30 connections if the first
pair stays within the resource envelope. Change one variable at a time.

The external monitor records VM available memory, raw/effective PostgreSQL
cgroup memory, OOM events, all database connections/waits, host disk and competing
processes every three seconds. It stops its own process group at 1.5 GiB VM
available, 5.8 GiB effective PostgreSQL usage, 8 GiB host free disk, a new OOM,
two consecutive unavailable observations, or 720 seconds wall time. The
serving pool is additional to four observer/audit connections and one transient
safety connection. Preflight records actual resources, hardware, database version,
settings/image, executable hashes and driver identity. Pool limits are ceilings;
report observed connections separately from the configured maximum.
Wallet opens are counted by the opt-in baseline trace in newly built diagnostic
artifacts; frozen old artifacts report that count unavailable. All databases
and failed output remain retained; no shared service is restarted.

These are bounded diagnostic runs in the changed Docker 8-GiB environment,
not substitutes for full matrix points or the Linux reference deployment.
Production prerequisites remain separate PRs. See the dated results report
for the preserved original 3/38 outcome and historical H0 attribution correction.


## Guarded reviewed-control continuation

After reviewing prerequisite fixes, freeze an experiment's clean source and
release artifacts. Run a required lane with an external resource guard:

```bash
python3 scripts/gateway-baseline-guard.py \
  --worktree ../gateway-control \
  --artifacts ../baseline-evidence/artifacts-diagnostic-combined \
  --output ../baseline-evidence/control-c1 --mode c1
```

Modes are `c1`, `h0`, `faults` and `matrix`; each output must be fresh. The guard
checks source cleanliness/revision and executable digests before launching the
original lane. It retains the three-second diagnostic safety limits, fails
closed after two unavailable observations and enforces finite per-point wall
times. The experiment still uses the original population, workload, expected
charges and correctness checks. It records shared-host interference, which can
prevent a performance-readiness claim even when execution succeeds. Review
`guard-result.json`, each lane's own outputs and proof coverage together.
Run `python3 scripts/test-gateway-baseline-guard.py` to verify its process and
resource stop behavior without stressing PostgreSQL.
