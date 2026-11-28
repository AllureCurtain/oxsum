**oxsum gateway baseline v1 — adopted execution specification (#1258)**

2026-11-28 · Adopted by the follow-up implementation request. The original discussion text below defines the measurement contract; its document-only restriction describes that earlier turn. Execution and limitations are recorded in gateway-baseline.md.

**Scope and sequence.** Agree this baseline specification first. A measured baseline exists only after its runner, pinned artifacts and result bundle exist. Discuss the Agentgateway and Rig integration designs after the baseline is ready. Implementation belongs to a later user-directed conversation and isolated branch/worktree. Do not push or merge to `main`; creating a new conversation, implementation branch or PR is not part of this document-only turn.

**1. What the baseline establishes.** Measure the current complete oxsum request path, including admission, funding reservation, provider execution, usage processing, settlement and applicable background recovery. Establish independently checked correctness, reproducible performance, and resource/fairness behavior. A missed performance target is a valid baseline result; unexplained accounting discrepancies are a blocking defect, not acceptable behavior for another implementation to copy.

The starting source is `ee1750d58adfdd41a6ed03afc268fa460d6dfb69` in `/Users/yao/dev/projects/oxsum`, verified clean on 2026-11-28. Existing assets are `scripts/soak.sh`, `crates/server/tests/server/capacity.rs`, the gateway/recovery test suites, and the independent bill verifier. The repository's #742 capacity acceptance remains applicable. These assets are inputs to the proposed runner, not a claim that it already exists.

Record the eventual runner commit and exact baseline executable digest. If preparing the runner requires instrumentation, retain the production behavior of the starting engine and describe instrumentation separately. Instrument the later candidates equivalently. If relevant production behavior changes, rerun the control on the same common base before attributing differences to an integration.

**2. Fixed comparison conditions.** The following are proposed defaults to freeze before implementation or measurement.

| Item | Specification |
| --- | --- |
| Commercial population | 1,000 customer accounts, 10 keys each; all accounts provisioned before measurement |
| Primary performance surface | OpenAI-compatible text chat, both nonstreamed and SSE |
| Billing profiles | Legacy and accepted provider-reported text/SSE policies run and reported separately; enable strict behavior only through its actual supported admission/acceptance flow |
| Prices | Synthetic integer prices of one minor unit per reported input token and one per reported output token for the main fixtures |
| Funding | 1,000,000,000 minor units per account for new performance fixtures; retain the historical harness's original funding in its own lane |
| Limits | Explicit funded/allowed configuration with commercial caps high enough for the scheduled performance workload; keep all admission checks enabled. Insufficient-funds and restrictive-cap cases run separately |
| Default route | One declared model/channel and local deterministic provider; identical permitted request, credential policy and provider behavior across candidates |
| Cache/retries | Response caching disabled; automatic model-call retries disabled for performance cases. Cache/retry behavior gets separate correctness fixtures |
| Workers | Normal production background workers enabled for the new full-stack runs; local fixture integrations only. Preserve the old historical harness separately |
| Timing | Monotonic client measurements; identical deadlines, HTTP/TLS settings and connection reuse policy recorded in the manifest |
| Request deadline | 30 seconds for new performance cases; timeout is an outcome, not a removed sample. Historical harness keeps its own original timeout |
| Measured interval | 300 seconds per short performance run, followed by separately reported drain and settlement checks |
| Repetitions | Five short runs per main comparison point; publish each run, variation and aggregate results. Single exploratory runs are labeled exploratory |
| Seed | `20261128`; deterministic request IDs, tenant/key assignment and fixture variants; separate run IDs prevent accidental idempotency collisions |
| Software | New lanes use release binaries, pinned Rust/toolchain, lockfile, image digests and database version/configuration; record observability settings. H0 preserves and records its original harness build profile |

Uniform traffic rotates customers with `customer = arrival_index % 1000` and keys with `key = floor(arrival_index / 1000) % 10`. This defines a population of 10,000 keys; it does not claim every key is exercised in a short run.

For the new steady-state tests, seed outside the measured interval, then warm for 120 seconds at 10 offered requests/s while rotating all customers. The warm-up requests remain fully accounted for but are reported separately. Retain their ledger history, record a financial snapshot at measurement start and compare deltas. Each repetition starts from the same declared initial dataset and warm-up procedure. Cold-start measurements use a separate labeled run without that warm-up.

**3. Environment profiles.** Use two clearly labeled evidence classes, never substitute one for the other.

| Profile | Use and resource boundary |
| --- | --- |
| Local rehearsal | Available local machine; record actual CPU, memory, OS, Docker/VM limits and competing load. Used to validate and discuss relative behavior; not Linux release certification |
| Reference comparison | Proposed fixed interpretation: one 4-vCPU/8-GiB Linux system under test containing oxsum, PostgreSQL and, for future candidates, Agentgateway/connector processes. Generator and provider mock run outside that resource envelope on declared resources |

The reference envelope is a total system budget, not an extra allowance per process. Fix database placement, storage, connection-pool size, network path and worker configuration across candidates. Any per-service quotas must be recorded and reused; separately label tuning experiments. This profile interpretation is proposed here because the earlier hardware target did not fully specify process placement.

Actual host identity, storage type, kernel, CPU model, resource limits, database settings and generator/mock resources must be filled in before an execution is called reproducible. No host is provisioned or certified by this draft. Do not purchase cloud resources as an implicit step. Run builds and unrelated heavy workloads outside measurements.

**4. Workload lanes.** Keep the exact historical test, and add independently scheduled workloads. A complete measurement should not rely on the old self-throttling harness alone.

| Lane | Fixed initial workload | Purpose / requirement |
| --- | --- | --- |
| H0: historical D09 | Existing `scripts/soak.sh --d09`: 1,000 accounts, 10,000 keys, 100 slots, nominal 20/s, 300 s, five-second stub, six input plus one output token | Preserve historical comparability and original >=20/s, <100 ms p95 overhead targets. Report current harness semantics and limitations |
| C0: direct calibration | Generator directly calls the same mock with the same request timing and payloads used below | Establish generator/mock/network behavior; no billing comparison claim |
| P0: immediate response | Whole text response with immediate provider completion; 20 offered/s for 300 s | Measure the complete admission/settlement path with minimal scripted upstream wait |
| P1: paced SSE | 20 offered/s for 300 s; detailed five-second script below; generator ceiling 1,024 outstanding requests | Primary user-visible streaming baseline with capacity headroom |
| P2: capacity curve | P1 script at 5, 10, 20, 40, 80, 160 offered/s, each separately; 1,024 outstanding ceiling | Locate saturation, rejection, queueing and resource bottlenecks. Initial sweep once, then five repetitions at shared comparison points |
| P3: tenant fairness | P1 at 20/s, first uniform, then 80% of arrivals to one hot account and 20% spread across the other 999 | Measure quiet-cohort latency/success and shared-resource contention |
| C1: contract/fault fixtures | Small deterministic cases with an explicit expected financial and protocol outcome | Prove behavior that a happy-path throughput run cannot cover |
| S0: endurance extension | After short gates, eight hours at 10 offered/s, same population, five-second stream and at most 100 outstanding slots | 288,000 scheduled arrivals; hourly conservation, memory/storage and job lag |

P0/P1 should be recorded for both billing profiles. Run the capacity/fairness matrix for legacy first and strict reported-usage behavior before evaluating a candidate for that behavior. Compare like-for-like profiles; a candidate's missing strict path is a coverage gap.

The new five-second SSE mock sends a valid initial metadata event immediately, its first visible text content at 200 ms, then 100 content events total spaced 40 ms apart; the last content is scheduled at 4,160 ms. It sends final usage and the protocol terminal marker at 5,000 ms. It reports 128 input and 64 output tokens, yielding 192 minor units under the main fixture price. The whole-response fixture reports the same usage. Choose a supported request body whose actual admission input bound covers at least 128 tokens and whose output bound covers at least 64; record those bounds so the fixture does not accidentally test charge capping. Synthetic reported token counts, content-event counts and encoded bytes are independently declared; this fixture does not certify tokenizer accuracy.

Every strict fixture must contain the identity, model, usage and terminal fields required by the existing validator. Do not reuse H0's intentionally minimal stream as evidence of strict-protocol support. Record actual mock emission times, attempt receipts and deviations from the schedule. If the mock or generator cannot maintain the declared schedule, label the measurement load-system-limited; do not blame the gateway or silently relax the offered rate.

P3 reports quiet-cohort distributions and sample counts. Sparse per-account samples do not establish an individual account's p99. Rotate keys normally inside the hot account; keep funded budget and concurrency settings appropriate for this performance test.

S0 is a later endurance gate, not a prerequisite for beginning integration-design discussion. The existing script caps duration at one hour, so an eight-hour run requires the new runner; setting a larger environment value alone is insufficient.

**5. Load generation and measurement definitions.** For the new runner, schedule arrival `i` at `start + i / rate` independently of request completion. Do not skip intended arrivals when requests slow down. Record each scheduled arrival and its actual dispatch or drop. On reaching the declared generator outstanding ceiling, record a generator-capacity drop and mark that part of the result constrained; do not create an unbounded hidden client queue. The capacity sweep has deliberately more headroom than H0.

| Metric | Definition |
| --- | --- |
| Scheduled | Every arrival in the fixed workload plan |
| Offered | Planned arrival whose deadline has arrived during the measured interval, including unsent arrivals |
| Submitted | Client HTTP request initiated by the generator; not a claim that the server received it |
| Received | Request observed at gateway ingress; distinguish transport failures from admission refusal |
| Admitted | Server confirms its authoritative business admission committed |
| Dispatched | Upstream HTTP send initiated; correlate its pre-dispatch durable attempt record and the mock's independent receipt. A send attempt alone does not prove provider receipt |
| Client-completed | Client received a valid protocol completion, classified separately from errors/cancellation |
| Settled | Operation reached a durable financial terminal state |
| First byte | First received response-body byte, measured from actual request submission |
| First content | First decoded user-visible text content; metadata/role/heartbeat frames do not count |
| Schedule-relative latency | Time from planned arrival to content/completion; captures generator delay alongside the ordinary request-relative metric |
| Completion latency | Submission to protocol completion; report timeouts/errors separately and in the overall success denominator |
| Settlement latency / lag | Submission to durable settlement, plus settlement time relative to client completion; preserve ordering/sign rather than clipping it |
| Stream gaps | Gaps between decoded content events; not assumed to be model-token generation intervals |
| Goodput | Count of correctly settled successful operations meeting the declared latency SLO, divided by measured time; always publish the SLO used |

Publish p50/p95/p99 with counts, refusals, timeouts, drops and the drain duration. Keep rate during the offered interval and rate including drain separate. H0's old `admitted_per_second` is submitted-count/scheduling-time, so retain the raw field for provenance and label its meaning. Do not equate it with the new admitted count.

Capture correlated spans for admission, upstream dispatch/wait, transformation, durable usage checkpoint and settlement. Include whole-stack CPU/RSS, database pool/lock waits, transaction latency, storage/WAL growth and job lag. A per-request end-to-end latency minus scripted delay is an overhead upper bound. Differences between independent p95 values are not a direct measurement of a pure gateway stage.

For comparisons, interleave or randomize candidate/control order using the same fixture seed and run conditions. Use equivalent instrumentation. Report variation and insufficient sample sizes; do not select only the fastest repetition. A change within measurement noise remains inconclusive.

**6. Correctness fixtures and oracle.** Build the expected outcomes from fixture input and the pinned policy, independently of the implementation being compared. Reuse existing test helpers, but do not derive every expected result by calling the same production calculation being tested.

Mandatory first-round cases:

1. Funded ordinary and SSE calls; exact per-operation charges and final state.
2. Invalid/foreign key, denied model/channel, insufficient funds and reached commercial caps; no unauthorized upstream execution.
3. Concurrent replay of one idempotency key and lost admission/finalization replies; one reservation and idempotent financial effects.
4. Client disconnect, malformed/truncated/split SSE, absent/conflicting usage and a missing terminal event; expected legacy versus strict outcomes remain distinct.
5. Process loss around admission, dispatch, usage checkpoint and settlement; fencing, bounded recovery and no uncertain paid-request replay.
6. Price/configuration change during an admitted operation; original terms remain bound.
7. Explicit cache and retry/fallback cases; correct attempt attribution, price and permitted reuse.
8. Supported-surface smoke coverage for Chat, Responses, Messages, Gemini, embeddings, rerank and async tasks; use the existing supported-shape matrix, not invented universal equivalence.

The oracle checks each customer and each operation, not only a total balance. Include wallet, reservations, relevant subscription/promotion funding, charge, operation terminal state, attempt attribution and supplier-cost coverage. Unknown supplier cost is not zero. Verify representative exported proofs with the independent verifier, including every distinct fixture outcome class.

Clean runs require zero unexplained drift and no leaked reservations after drain. Production workers remain enabled, so also count whether recovery had to repair a nominally clean operation; such intervention is a clean-path defect, not a hidden pass. Fault fixtures explicitly expect recovery and measure it against the configured lease/evidence window plus the declared worker scheduling allowance. Record exact timing in the fixture. Do not require instantaneous closure or apply one arbitrary short timeout to every financial policy.

Stop and preserve evidence for unexplained money drift, duplicate charging, unauthorized execution or uncontrolled resource growth. Performance overload itself is a measured outcome. End a saturated curve point after its fixed interval or a predeclared safety bound; record the achieved interval and all pending/dropped work.

**7. Readiness and pass criteria.** Separate a sound measurement from a fast implementation.

| Status | Completion criteria |
| --- | --- |
| Specification agreed | Population, workloads, semantics, environment boundary, counters and oracle rules agreed; no numerical result implied |
| Local baseline ready | Versioned runner and artifacts; required C1 fixtures pass; H0, C0, P0 and P1 results from the current control; a P2 sweep and P3 fairness result; five repeats of the primary P0/P1 comparisons; complete local manifest and result bundle |
| Reference baseline ready | The same required measurements reproduced on the declared Linux profile, including actual process/resource placement |
| Endurance complete | S0 executed with hourly conservation, bounded resource/job behavior and final recovery evidence |

An unmet historical D09 throughput or latency target remains explicitly unmet. It does not invalidate an otherwise reproducible baseline or prevent integration planning. Failed correctness checks do block candidate acceptance and must be resolved or documented as baseline defects with independent expected behavior.

The current source revision has not been measured in this turn. The November 11 historical run is context only. This document settles proposed measurement rules; it is not the local-baseline-ready or reference-baseline-ready result bundle.

For later candidates, require correctness and supported-contract parity before considering speed. A proposed starting performance non-regression tolerance is the larger of 10% or 5 ms for p95/p99 content/completion latency at matched load and success rate. Finalize it after the control's variability is known and before candidate results are inspected. It cannot override a stricter existing SLO. Document capability/maintenance gains separately from throughput.

**8. Deliverables for the later implementation conversation.** A ready run directory contains:

```text
manifest.json          Source/artifact identity, host/resources, config and toolchain
workload.json          Exact schedule, seed, fixture/profile and expected outcomes
requests.ndjson        Planned/submitted timing and client outcomes, including unsent work
operations.ndjson      Admission and durable settlement identity/state
attempts.ndjson        Actual provider attempts and mock observations
financial-oracle.json  Per-customer/per-operation checks and evidence verification
summary.json           Counts, latency, goodput, resources, validity and failed targets
resources/             Process and database traces with retention bounds
report.md              Reproduction instructions, results and limitations
```

Use synthetic credentials and redact secrets. Preserve failure evidence rather than cleaning it up automatically. A result bundle should make it possible to rerun the same workload against the control, a Rig adapter and an Agentgateway integration without changing the oracle or measurement definitions.

The later conversation's task can be scoped as: implement and execute this agreed baseline only, in a dedicated worktree/branch under the repository's issue-driven process; reuse the shared Cargo target and serialize heavy runs; deliver evidence and a reviewable branch; do not merge to `main`. Integration implementation requires its own later agreed design and isolated branch. This handoff text is prepared for discussion and has not been dispatched.

**Local source references.** Existing workload and limitations: `/Users/yao/dev/projects/oxsum/scripts/soak.sh`, `crates/server/tests/server/capacity.rs:73`, `:217`, `:297`, and `docs/development.md:1419`. Historical results: `docs/roadmap/operator-launch/EXECUTION.md:711`. Strict billing/recovery rules: `docs/decisions.md:5222` through the #1244 decision; `crates/server/src/gateway/relay.rs:559`; `crates/core/src/usage_recovery/`. Full integration discussion remains in the adjacent `oxsum-gateway-evaluation-proposal.md` and follows baseline agreement/readiness.
