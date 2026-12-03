# Auditable endurance harness — December 3, 2026

Issue #1304 implements tooling for #742; it does not close the reference-host
or eight-hour acceptance gates. Source: `a44df866` (population rehearsal), then
`8663f9f5` (customer/key identity check and ceiling-rounded scheduler; combined
and D09 rehearsals). The final change moves orchestration into a leaf module
without changing behavior; focused tests and strict Clippy were repeated.

## Environment and method

Local macOS arm64, Apple M6, 12 logical cores, 24 GiB host memory; PostgreSQL
17.12 in Docker Desktop aarch64 with 12 CPUs and 4,093,521,920 bytes of memory.
Rust debug integration-test binary, deterministic local provider only. No real
provider, payment, production deployment or independent participant is involved.
This is not the declared 4-vCPU/8-GiB Linux reference environment.

Each run creates its own scratch DB, serves production gateway handlers and
executes the normal jobs worker. It measures direct scripted-upstream calls first,
then gateway load. Open-loop offered slots, submissions, completions, failures
and skipped slots are separate. Progress is sampled asynchronously; final counts
follow all joins. Durable JSONL checkpoints include a repeatable-read snapshot of
each customer's Cala wallet, operation, usage and hold data, plus job failures,
RSS, pool/database size/connections/locks. The final report also checks each
customer's independently scheduled charge and zero open holds/reservations.

## Executed checks

- Six focused tests passed, including real PostgreSQL detection of an unwatched
  hold, an unrecorded settled spend and a failed job; saturation scheduling and
  checkpoint durability/no-overwrite were exercised.
- Strict Clippy for `oxsum-server --all-targets`, pinned formatting, shell syntax
  and whitespace checks passed. The user selected author review for this run.
- Initial native small smoke: 150/150 successful requests, exact 1,050 minor
  charge, zero balance drift/holds/reserved funds/job failures.
- Full population short rehearsal: 1,000 customers, 10,000 keys, 100 slots,
  five-second streams, 10 offered/s for 60 seconds. All 600 offered requests
  submitted and completed; no skips/failures; exact 4,200 minor charge. Six
  periodic checkpoints passed, and final balance drift/holds/reservations/job
  failures were zero. Peak upstream streams 51; completion rate including drain
  9.234/s; first-chunk p95 44.799 ms; overhead upper bound p95 76.718 ms.
- Combined Agentgateway/Rig short rehearsal: 10 customers, 20 keys, five slots,
  100-ms streams, 10/s for 15 seconds. 150/150 succeeded with no skips/failures,
  exact 1,050 minor and zero final drift/holds/reservations/job failures.

- Full D09 local rehearsal: 1,000 customers / 10,000 keys / 100 slots / five-second
  streams, 20 offered/s for 300 seconds. Of 6,000 offered slots, 5,875 submitted
  and all succeeded; 118 skipped at capacity and seven skipped by scheduling.
  Exact charge 41,125 minor, zero final drift/holds/reservations/job failures.
  Submission rate 19.583/s, completion rate including drain 19.262/s: **the 20/s
  throughput target is not met**. First-chunk p95 43.731 ms; overhead upper bound
  p95 78.195 ms. Every periodic conservation checkpoint passed.

Reports: [population](population-short.json),
[population checkpoints](population-short-checkpoints.json),
[combined](combined-short.json), [combined checkpoints](combined-short-checkpoints.json).
[D09 report](d09-local.json) and [D09 checkpoints](d09-local-checkpoints.json).
The checkpoint summaries retain the full JSONL SHA-256; raw per-customer JSONL
is retained locally. Individual final customer balances remain in the reports.
The production jobs completed, including hold sweep, financial reconciliation
and payment fulfillment; queues without external fixtures had no external work.

## Reproduction and limits

Use `scripts/soak.sh --endurance` for the full eight-hour profile. The population
rehearsal used `SOAK_SECONDS=60 SOAK_BASELINE_SECONDS=5 SOAK_CHECKPOINT_SECONDS=10`.
The combined short rehearsal used `OXSUM_COMPARISON_CASE=combined`, the verified
Agentgateway binary, `SOAK_SECONDS=15 SOAK_BASELINE_SECONDS=2` and
`SOAK_CHECKPOINT_SECONDS=2`. DATABASE_URL pointed to the isolated local cluster.
All other knobs used their documented profile defaults.

The harness now permits eight hours; no eight-hour run is claimed here. Native
protocol scripted load does not certify real-provider or translated Chat capacity.
Mixed-duration fairness, reference hardware, external provider/PSP evidence and
exact candidate journey acceptance remain under their parent issues. The old
pre-Cala candidate's upgrade results do not cover the current shared Cala layout.
