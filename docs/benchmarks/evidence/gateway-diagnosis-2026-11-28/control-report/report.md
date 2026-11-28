# Gateway baseline v1 — local rehearsal

Status: **local baseline incomplete**.

This is macOS/local Docker evidence. Reference 4-vCPU/8-GiB Linux certification and S0 endurance were not executed.

Measured points: 26 / 38. Completed summaries are shown below; interrupted points are listed separately.

## Primary repetitions

| Profile | Lane | Runs | Completion p95 median (ms) | p95 range (ms) | Completed / offered |
| --- | --- | ---: | ---: | ---: | ---: |
| legacy | P0 | 5 | 44.72 | 41.97–50.11 | 30000 / 30000 |
| legacy | P1 | 5 | 5050.46 | 5047.15–5056.86 | 30000 / 30000 |
| reported | P0 | 5 | 66.28 | 51.48–99.48 | 30000 / 30000 |
| reported | P1 | 5 | 5086.68 | 5073.09–5686.13 | 30000 / 30000 |

## Calibration and every primary repetition

| Point | Completed / offered | First content p95 / p99 (ms) | Completion p95 / p99 (ms) | Goodput/s | Load limited |
| --- | ---: | ---: | ---: | ---: | --- |
| 01-legacy-c0-whole-20-uniform-1 | 6000 / 6000 | 1.10 / 1.50 | 1.11 / 1.51 | n/a | False |
| 02-legacy-c0-sse-20-uniform-1 | 6000 / 6000 | 203.80 / 209.29 | 5003.81 / 5009.76 | n/a | True |
| 03-reported-p0-20-uniform-1 | 6000 / 6000 | 99.48 / 226.54 | 99.48 / 226.54 | 19.92 | True |
| 04-legacy-p0-20-uniform-3 | 6000 / 6000 | 41.97 / 68.63 | 41.97 / 68.63 | 20.00 | False |
| 05-legacy-p0-20-uniform-5 | 6000 / 6000 | 44.67 / 73.11 | 44.68 / 73.12 | 20.00 | False |
| 06-reported-p1-20-uniform-5 | 6000 / 6000 | 243.47 / 270.87 | 5073.09 / 5110.21 | 19.67 | True |
| 07-legacy-p1-20-uniform-3 | 6000 / 6000 | 231.19 / 256.89 | 5048.65 / 5083.11 | 19.89 | False |
| 08-legacy-p1-20-uniform-5 | 6000 / 6000 | 232.22 / 266.51 | 5053.33 / 5098.43 | 19.80 | True |
| 09-reported-p1-20-uniform-1 | 6000 / 6000 | 456.09 / 2570.21 | 5686.13 / 7467.78 | 16.19 | True |
| 10-legacy-p0-20-uniform-2 | 6000 / 6000 | 46.34 / 81.24 | 46.35 / 81.24 | 20.00 | True |
| 11-reported-p0-20-uniform-4 | 6000 / 6000 | 71.34 / 109.48 | 71.34 / 109.48 | 19.98 | False |
| 12-reported-p1-20-uniform-3 | 6000 / 6000 | 250.86 / 300.89 | 5086.68 / 5204.75 | 19.35 | False |
| 13-reported-p1-20-uniform-2 | 6000 / 6000 | 257.36 / 308.62 | 5098.13 / 5163.00 | 19.04 | False |
| 14-reported-p0-20-uniform-2 | 6000 / 6000 | 66.28 / 97.64 | 66.28 / 97.64 | 20.00 | False |
| 15-legacy-p1-20-uniform-4 | 6000 / 6000 | 235.32 / 281.18 | 5056.86 / 5152.36 | 19.67 | False |
| 16-legacy-p1-20-uniform-1 | 6000 / 6000 | 229.73 / 254.99 | 5047.15 / 5073.37 | 19.93 | True |
| 17-legacy-p1-20-uniform-2 | 6000 / 6000 | 232.03 / 266.03 | 5050.46 / 5097.29 | 19.78 | False |
| 18-reported-p0-20-uniform-3 | 6000 / 6000 | 56.98 / 86.42 | 56.98 / 86.43 | 20.00 | False |
| 19-legacy-p0-20-uniform-1 | 6000 / 6000 | 44.72 / 77.87 | 44.72 / 77.87 | 20.00 | False |
| 20-reported-p1-20-uniform-4 | 6000 / 6000 | 245.38 / 272.39 | 5076.97 / 5114.89 | 19.65 | True |
| 21-legacy-p0-20-uniform-4 | 6000 / 6000 | 50.10 / 90.72 | 50.11 / 90.73 | 19.91 | False |
| 22-reported-p0-20-uniform-5 | 6000 / 6000 | 51.48 / 74.61 | 51.48 / 74.61 | 20.00 | False |

Goodput requires correct durable settlement, first content <=300 ms and completion <=5,100 ms. C0 bypasses billing and has no financial goodput.

## Capacity and fairness

| Profile | Lane | Offered/s | Distribution | Completed | Completion p95 (ms) | Quiet p95 (ms) | Load system limited |
| --- | --- | ---: | --- | ---: | ---: | ---: | --- |
| legacy | P2 | 5 | uniform | 1500 | 5079.57 | 5079.57 | False |
| legacy | P2 | 10 | uniform | 3000 | 5048.59 | 5048.59 | False |
| legacy | P2 | 20 | uniform | 6000 | 5038.09 | 5038.09 | False |
| legacy | P2 | 40 | uniform | 12000 | 5068.27 | 5068.27 | False |

## Interrupted points

- 27-legacy-p2-80-uniform-1: PostgreSQL effective memory ceiling; 14025 recorded outcome rows of 24000 planned arrivals. Outcomes: `{"completed": 13957, "generator_capacity_drop": 61, "protocol_error": 7}`.

Missing outcome rows include in-flight/unrecorded and not-yet-offered work; they are not all failures. These points have no complete oracle, full-interval throughput or clean-path pass. A later recovery audit cannot change the interrupted measurement's status.

## Counters, outcomes and drain

| Point | Submitted / received / admitted / dispatched / settled | Outcomes | Client drain (s) | Additional settlement drain (s) | Recovery repairs |
| --- | --- | --- | ---: | ---: | ---: |
| 01-legacy-c0-whole-20-uniform-1 | 6000 / 0 / 0 / 0 / 0 | {"completed": 6000} | 0.002 | 0.005 | 0 |
| 02-legacy-c0-sse-20-uniform-1 | 6000 / 0 / 0 / 0 / 0 | {"completed": 6000} | 4.956 | 0.004 | 0 |
| 03-reported-p0-20-uniform-1 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 0.002 | 0.003 | 0 |
| 04-legacy-p0-20-uniform-3 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 0.002 | 0.003 | 0 |
| 05-legacy-p0-20-uniform-5 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 0.001 | 0.003 | 0 |
| 06-reported-p1-20-uniform-5 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 4.997 | 0.004 | 0 |
| 07-legacy-p1-20-uniform-3 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 4.989 | 0.004 | 0 |
| 08-legacy-p1-20-uniform-5 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 4.994 | 0.004 | 0 |
| 09-reported-p1-20-uniform-1 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 5.013 | 0.006 | 0 |
| 10-legacy-p0-20-uniform-2 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 0.002 | 0.004 | 0 |
| 11-reported-p0-20-uniform-4 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 0.002 | 0.003 | 0 |
| 12-reported-p1-20-uniform-3 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 5.006 | 0.003 | 0 |
| 13-reported-p1-20-uniform-2 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 5.093 | 0.004 | 0 |
| 14-reported-p0-20-uniform-2 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 0.002 | 0.003 | 0 |
| 15-legacy-p1-20-uniform-4 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 4.997 | 0.006 | 0 |
| 16-legacy-p1-20-uniform-1 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 4.997 | 0.004 | 0 |
| 17-legacy-p1-20-uniform-2 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 4.986 | 0.005 | 0 |
| 18-reported-p0-20-uniform-3 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 0.003 | 0.003 | 0 |
| 19-legacy-p0-20-uniform-1 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 0.002 | 0.003 | 0 |
| 20-reported-p1-20-uniform-4 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 5.005 | 0.003 | 0 |
| 21-legacy-p0-20-uniform-4 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 0.001 | 0.003 | 0 |
| 22-reported-p0-20-uniform-5 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 0.002 | 0.003 | 0 |
| 23-legacy-p2-5-uniform-1 | 1500 / 1500 / 1500 / 1500 / 1500 | {"completed": 1500} | 4.897 | 0.003 | 0 |
| 24-legacy-p2-10-uniform-1 | 3000 / 3000 / 3000 / 3000 / 3000 | {"completed": 3000} | 4.947 | 0.002 | 0 |
| 25-legacy-p2-20-uniform-1 | 6000 / 6000 / 6000 / 6000 / 6000 | {"completed": 6000} | 4.993 | 0.003 | 0 |
| 26-legacy-p2-40-uniform-1 | 12000 / 12000 / 12000 / 12000 / 12000 | {"completed": 12000} | 5.030 | 0.005 | 0 |

C0 has zero gateway counters. Latency percentiles describe completed requests; the outcome denominator includes errors, timeouts and unsent arrivals.

## Observed resources

| Point | Gateway CPU / RSS (MiB) | Generator/mock CPU / RSS (MiB) | PostgreSQL CPU / memory (MiB) | Database size (MiB) | Competing samples |
| --- | ---: | ---: | ---: | ---: | ---: |
| 01-legacy-c0-whole-20-uniform-1 | 52.1% / 25.7 | 80.8% / 39.2 | 95.62% / 1903.616 | 614.4 | 0 |
| 02-legacy-c0-sse-20-uniform-1 | 49.7% / 25.6 | 83.6% / 54.3 | 70.41% / 1894.4 | 614.4 | 18 |
| 03-reported-p0-20-uniform-1 | 38.1% / 36.5 | 98.4% / 143.9 | 148.97% / 3574.784 | 683.5 | 26 |
| 04-legacy-p0-20-uniform-3 | 36.2% / 37.1 | 98.8% / 124.5 | 173.61% / 3641.344 | 661.7 | 0 |
| 05-legacy-p0-20-uniform-5 | 49.5% / 36.5 | 96.7% / 124.1 | 190.48% / 3683.328 | 662.1 | 0 |
| 06-reported-p1-20-uniform-5 | 48.5% / 204.5 | 97.6% / 144.5 | 112.17% / 3715.072 | 688.6 | 3 |
| 07-legacy-p1-20-uniform-3 | 47.8% / 190.0 | 95.9% / 116.9 | 99.36% / 3302.4 | 660.8 | 0 |
| 08-legacy-p1-20-uniform-5 | 42.1% / 184.5 | 96.2% / 127.1 | 566.15% / 3726.336 | 687.5 | 12 |
| 09-reported-p1-20-uniform-1 | 37.5% / 194.2 | 99.0% / 147.1 | 6854.68% / 4615.168 | 689.0 | 29 |
| 10-legacy-p0-20-uniform-2 | 45.6% / 37.9 | 99.1% / 122.1 | 163.35% / 3670.016 | 662.5 | 4 |
| 11-reported-p0-20-uniform-4 | 44.9% / 45.1 | 96.1% / 130.4 | 259.87% / 3832.832 | 683.6 | 0 |
| 12-reported-p1-20-uniform-3 | 24.5% / 200.4 | 98.4% / 142.0 | 280.18% / 4151.296 | 689.0 | 0 |
| 13-reported-p1-20-uniform-2 | 36.6% / 176.4 | 98.8% / 142.4 | 242.5% / 3895.296 | 688.0 | 0 |
| 14-reported-p0-20-uniform-2 | 42.2% / 39.9 | 99.3% / 137.8 | 243.8% / 3432.448 | 683.8 | 0 |
| 15-legacy-p1-20-uniform-4 | 39.3% / 173.8 | 99.1% / 125.1 | 710.79% / 4238.336 | 663.2 | 0 |
| 16-legacy-p1-20-uniform-1 | 37.5% / 195.2 | 100.0% / 128.0 | 146.0% / 3533.824 | 663.4 | 26 |
| 17-legacy-p1-20-uniform-2 | 45.9% / 201.7 | 95.4% / 126.7 | 116.98% / 3889.152 | 660.5 | 0 |
| 18-reported-p0-20-uniform-3 | 52.5% / 35.0 | 96.9% / 135.4 | 193.81% / 3086.336 | 684.5 | 0 |
| 19-legacy-p0-20-uniform-1 | 38.2% / 35.1 | 97.9% / 119.8 | 177.41% / 3565.568 | 662.1 | 0 |
| 20-reported-p1-20-uniform-4 | 42.0% / 197.6 | 98.4% / 143.3 | 166.14% / 3562.496 | 688.7 | 2 |
| 21-legacy-p0-20-uniform-4 | 47.9% / 64.0 | 87.0% / 129.1 | 543.17% / 4212.736 | 662.6 | 0 |
| 22-reported-p0-20-uniform-5 | 36.8% / 38.3 | 98.1% / 139.9 | 128.84% / 3075.072 | 683.8 | 0 |
| 23-legacy-p2-5-uniform-1 | 47.6% / 188.5 | 95.7% / 72.1 | 60.71% / 2606.08 | 634.4 | 0 |
| 24-legacy-p2-10-uniform-1 | 36.6% / 193.5 | 35.9% / 86.2 | 97.03% / 2683.904 | 642.4 | 0 |
| 25-legacy-p2-20-uniform-1 | 50.0% / 204.6 | 98.0% / 131.1 | 96.81% / 2905.088 | 659.9 | 0 |
| 26-legacy-p2-40-uniform-1 | 58.7% / 525.1 | 97.6% / 220.4 | 1080.29% / 5415.936 | 765.8 | 0 |

These are sampled maxima across warm-up, measurement and audit, not continuous peaks. CPU 100% represents one logical CPU. PostgreSQL container memory excludes Docker VM overhead; processes must not be added as if they were simultaneous peaks. Raw traces retain database waits, transaction counters/ages, WAL position and job timing. Docker CPU values are unvalidated CLI observations; values above the available CPU envelope must not be interpreted as actual utilization (point 09 includes such an anomalous sample).

## Financial and clean-path exceptions

No financial or clean-path exception in the completed summaries. Interrupted points are excluded from this assertion.


## Historical target

H0 target results: `{"submitted_per_second_at_least_20": false, "overhead_p95_below_100ms": true}`.

H0 retains its historical submitted/scheduling-time counter, debug profile, skip ticks and disabled workers. An unmet target remains unmet.

## Correctness and proof scope

C1 exported 96 independently checked proofs across 10 classes.

| Outcome | Arithmetic status | Proofs |
| --- | --- | ---: |
| capped | Recomputed | 1 |
| client_cancelled | Recomputed | 8 |
| estimated | Recomputed | 8 |
| hold | NotASettlement | 6 |
| released | Recomputed | 1 |
| swept | Recomputed | 1 |
| unpriced | Recomputed | 1 |
| upstream_error | Recomputed | 11 |
| upstream_unreachable | Recomputed | 1 |
| usage | Recomputed | 58 |

## Process-loss outcomes

| SIGKILL boundary | Expected charge (minor) | Recovery (s) | Provider receipts / after replay | Passed |
| --- | ---: | ---: | ---: | --- |
| received | 0 | 1.416 | 0 / 0 | True |
| admitted | 0 | 61.506 | 0 / 0 | True |
| dispatched | 0 | 62.571 | 0 / 0 | True |
| upstream_headers | 0 | 62.589 | 1 / 1 | True |
| usage_checkpoint | 192 | 56.642 | 1 / 1 | True |
| settled | 192 | 0.419 | 1 / 1 | True |

Inclusion/content, arithmetic and signed-price checks are distinct. No provider-truth or external witness certification is implied.

## Reproduction

Build the recorded commit with Cargo.lock, the recorded Rust toolchain, frontend assets and verifier WASM. Use `scripts/gateway-baseline.py` with fresh output directories. Read each manifest/workload file before reproduction; preserve resource placement, limits, transport, warm-up and observability. All repetitions and failed points remain in the evidence inventory.

## Gaps and limitations

- 02-legacy-c0-sse-20-uniform-1: load system limited; capacity cannot be attributed solely to the gateway
- 03-reported-p0-20-uniform-1: load system limited; capacity cannot be attributed solely to the gateway
- 06-reported-p1-20-uniform-5: load system limited; capacity cannot be attributed solely to the gateway
- 08-legacy-p1-20-uniform-5: load system limited; capacity cannot be attributed solely to the gateway
- 09-reported-p1-20-uniform-1: load system limited; capacity cannot be attributed solely to the gateway
- 10-legacy-p0-20-uniform-2: load system limited; capacity cannot be attributed solely to the gateway
- 16-legacy-p1-20-uniform-1: load system limited; capacity cannot be attributed solely to the gateway
- 20-reported-p1-20-uniform-4: load system limited; capacity cannot be attributed solely to the gateway
- 27-legacy-p2-80-uniform-1: interrupted; no complete financial oracle or measurement summary
- legacy/P2/80: missing capacity point
- legacy/P2/160: missing capacity point
- legacy/P3/hot=False: missing fairness point
- legacy/P3/hot=True: missing fairness point
- reported/P2/5: missing capacity point
- reported/P2/10: missing capacity point
- reported/P2/20: missing capacity point
- reported/P2/40: missing capacity point
- reported/P2/80: missing capacity point
- reported/P2/160: missing capacity point
- reported/P3/hot=False: missing fairness point
- reported/P3/hot=True: missing fairness point
- Whole-stack resources share a local host/VM; these results do not establish Linux release capacity.
- Legacy has no public switch disabling its bounded 429 retry; the success-only fixture and one-attempt oracle constrain the observed path.
- Phase/event instrumentation and SQLx pool timing add overhead and must be matched by later candidates.
- Cross-process settlement lag uses wall-clock alignment; per-process intervals are monotonic.
- Sparse customer samples establish quiet-cohort distributions, not each account's p99.
