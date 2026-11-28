# Gateway baseline v1 — local rehearsal

Status: **local baseline incomplete**.

This is macOS/local Docker evidence. Reference 4-vCPU/8-GiB Linux certification and S0 endurance were not executed.

Measured points: 3 / 38. All supplied points, including constrained and failed results, are retained below.

## Primary repetitions

| Profile | Lane | Runs | Completion p95 median (ms) | p95 range (ms) | Completed / offered |
| --- | --- | ---: | ---: | ---: | ---: |
| legacy | P0 | 0 | — | — | 0 / 0 |
| legacy | P1 | 0 | — | — | 0 / 0 |
| reported | P0 | 1 | 878.33 | 878.33–878.33 | 5769 / 6000 |
| reported | P1 | 0 | — | — | 0 / 0 |

## Calibration and every primary repetition

| Point | Completed / offered | First content p95 / p99 (ms) | Completion p95 / p99 (ms) | Goodput/s | Load limited |
| --- | ---: | ---: | ---: | ---: | --- |
| 01-legacy-c0-whole-20-uniform-1 | 6000 / 6000 | 0.91 / 1.33 | 0.92 / 1.33 | n/a | True |
| 02-legacy-c0-sse-20-uniform-1 | 6000 / 6000 | 203.93 / 217.44 | 5003.88 / 5018.31 | n/a | True |
| 03-reported-p0-20-uniform-1 | 5769 / 6000 | 878.33 / 5032.31 | 878.33 / 5032.31 | 0.00 | True |

Goodput requires correct durable settlement, first content <=300 ms and completion <=5,100 ms. C0 bypasses billing and has no financial goodput.

## Capacity and fairness

| Profile | Lane | Offered/s | Distribution | Completed | Completion p95 (ms) | Quiet p95 (ms) | Load system limited |
| --- | --- | ---: | --- | ---: | ---: | ---: | --- |

## Counters, outcomes and drain

| Point | Submitted / received / admitted / dispatched / settled | Outcomes | Client drain (s) | Additional settlement drain (s) | Recovery repairs |
| --- | --- | --- | ---: | ---: | ---: |
| 01-legacy-c0-whole-20-uniform-1 | 6000 / 0 / 0 / 0 / 0 | {"completed": 6000} | 0.002 | 0.004 | 0 |
| 02-legacy-c0-sse-20-uniform-1 | 6000 / 0 / 0 / 0 / 0 | {"completed": 6000} | 4.956 | 0.015 | 0 |
| 03-reported-p0-20-uniform-1 | 6000 / 6000 / 5807 / 5769 / 5764 | {"completed": 5769, "http_error": 231} | 0.029 | 95.657 | 43 |

C0 has zero gateway counters. Latency percentiles describe completed requests; the outcome denominator includes errors, timeouts and unsent arrivals.

## Observed resources

| Point | Gateway CPU / RSS (MiB) | Generator/mock CPU / RSS (MiB) | PostgreSQL CPU / memory (MiB) | Database size (MiB) | Competing samples |
| --- | ---: | ---: | ---: | ---: | ---: |
| 01-legacy-c0-whole-20-uniform-1 | 38.3% / 26.8 | 15.9% / 29.2 | 84.99% / 1285.12 | 613.9 | 56 |
| 02-legacy-c0-sse-20-uniform-1 | 21.3% / 25.4 | 40.3% / 26.3 | 83.26% / 1239.04 | 613.9 | 23 |
| 03-reported-p0-20-uniform-1 | 42.7% / 733.2 | 99.2% / 132.1 | 410.6% / 3453.952 | 717.6 | 12 |

These are sampled maxima across warm-up, measurement and audit, not continuous peaks. CPU 100% represents one logical CPU. PostgreSQL container memory excludes Docker VM overhead; processes must not be added as if they were simultaneous peaks. Raw traces retain database waits, transaction counters/ages, WAL position and job timing.

## Financial and clean-path exceptions

### 03-reported-p0-20-uniform-1

Oracle status: `failed`. Open holds: 0; pending recovery: 0. Background repairs: 43; missing success phase sets: 19; resource sample errors: 1.

- request 302284b7-046b-5357-a140-bd48480b696b failed independent outcome check
- request c5b96afe-da4f-5ed5-896a-20b87d50872c failed independent outcome check
- request 25d7577c-a438-5de6-9f22-c19040696a5e failed independent outcome check
- request 213076de-ebc8-55d7-bf4b-ff52203ae057 failed independent outcome check
- request 2e383081-91f9-5c93-828c-89e576f8d373 failed independent outcome check
- request 9a8a69b2-89c3-5766-ba72-2c4b0ca39ad6 failed independent outcome check
- customer 688 balance or reservation drift
- customer 689 balance or reservation drift
- customer 692 balance or reservation drift
- customer 694 balance or reservation drift
- customer 695 balance or reservation drift
- customer 701 balance or reservation drift


## Historical target

H0 target results: `{"submitted_per_second_at_least_20": false, "overhead_p95_below_100ms": true}`.

H0 retains its historical submitted/scheduling-time counter, debug profile, skip ticks and disabled workers. An unmet target remains unmet.

## Correctness and proof scope

C1 exported 82 independently checked proofs across 9 classes.

| Outcome | Arithmetic status | Proofs |
| --- | --- | ---: |
| capped | Recomputed | 1 |
| client_cancelled | Recomputed | 7 |
| estimated | Recomputed | 7 |
| hold | NotASettlement | 6 |
| swept | Recomputed | 1 |
| unpriced | Recomputed | 1 |
| upstream_error | Recomputed | 10 |
| upstream_unreachable | Recomputed | 1 |
| usage | Recomputed | 48 |

## Process-loss outcomes

| SIGKILL boundary | Expected charge (minor) | Recovery (s) | Provider receipts / after replay | Passed |
| --- | ---: | ---: | ---: | --- |
| received | 0 | 1.406 | 0 / 0 | True |
| admitted | 0 | 62.589 | 0 / 0 | True |
| dispatched | 0 | 62.585 | 0 / 0 | True |
| upstream_headers | 0 | 62.575 | 1 / 1 | True |
| usage_checkpoint | 192 | 56.649 | 1 / 1 | True |
| settled | 192 | 0.415 | 1 / 1 | True |

Inclusion/content, arithmetic and signed-price checks are distinct. No provider-truth or external witness certification is implied.

## Reproduction

Build the recorded commit with Cargo.lock, the recorded Rust toolchain, frontend assets and verifier WASM. Use `scripts/gateway-baseline.py` with fresh output directories. Read each manifest/workload file before reproduction; preserve resource placement, limits, transport, warm-up and observability. All repetitions and failed points remain in the evidence inventory.

## Gaps and limitations

- 01-legacy-c0-whole-20-uniform-1: load system limited; capacity cannot be attributed solely to the gateway
- 02-legacy-c0-sse-20-uniform-1: load system limited; capacity cannot be attributed solely to the gateway
- 03-reported-p0-20-uniform-1: exploratory or invalid clean path
- 03-reported-p0-20-uniform-1: load system limited; capacity cannot be attributed solely to the gateway
- legacy/P0: requires five primary repetitions
- legacy/P1: requires five primary repetitions
- legacy/P2/5: missing capacity point
- legacy/P2/10: missing capacity point
- legacy/P2/20: missing capacity point
- legacy/P2/40: missing capacity point
- legacy/P2/80: missing capacity point
- legacy/P2/160: missing capacity point
- legacy/P3/hot=False: missing fairness point
- legacy/P3/hot=True: missing fairness point
- reported/P0: requires five primary repetitions
- reported/P1: requires five primary repetitions
- reported/P2/5: missing capacity point
- reported/P2/10: missing capacity point
- reported/P2/20: missing capacity point
- reported/P2/40: missing capacity point
- reported/P2/80: missing capacity point
- reported/P2/160: missing capacity point
- reported/P3/hot=False: missing fairness point
- reported/P3/hot=True: missing fairness point
- historical D09 overlapped competing build/test work
- Whole-stack resources share a local host/VM; these results do not establish Linux release capacity.
- Legacy has no public switch disabling its bounded 429 retry; the success-only fixture and one-attempt oracle constrain the observed path.
- Phase/event instrumentation and SQLx pool timing add overhead and must be matched by later candidates.
- Cross-process settlement lag uses wall-clock alignment; per-process intervals are monotonic.
- Sparse customer samples establish quiet-cohort distributions, not each account's p99.
