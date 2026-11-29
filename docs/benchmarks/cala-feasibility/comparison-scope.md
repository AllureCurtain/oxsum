# Frozen comparison scope before measurement

2026-11-29. The candidate is a real minimum vertical slice: authenticated
synthetic keys, Cala admission/hold, separately committed simulated supplier
acceptance, durable usage checkpoint, settlement/release, atomic signed customer
evidence, application outbox and normal Cala job polling plus a recovery worker.
It is NOT the production gateway with every policy and existing proof claim
ported. The experiment's performance can establish this slice's resource and
contention behavior, not a full-product speedup. Full oxsum performance parity
therefore remains unverified even when the slice passes. No optimized naked
posting benchmark is substituted for the requested chain.

The existing frozen production control `f98e2170` has the same production
financial fixes as base `59a878ed`, plus baseline-only observation/proof export
and process pause instrumentation (diff inventory retained). Run it again in
fresh cloned seed databases on the current host. Historical runs are context
only. Retained seed DBs are read-only sources; all workloads use fresh clones.

Both populations: 1,000 funded customers, 10 synthetic keys each, 1,000,000,000
minor opening funding, fixed model, no cache/model retries, reported 128+64
usage, 192-minor exact charge. Candidate reserve is explicitly fixed at 1024
minor; production performs its normal token-bound calculation. Candidate uses
an in-process scripted supplier; control uses its separately served HTTP mock.
This missing network hop, authentication/policy differences and proof formats
limit attribution. They cannot be relabeled equivalent oxsum work.

Use the baseline uniform and 80%-single-customer assignments and five-second
SSE schedule (first content 200 ms, 100 contents every 40 ms, usage at 5000 ms).
Connection ceiling 30; generator ceiling 1024; deadline 30 seconds. Seed
20261128; deterministic per-run operation IDs. Independent oracle checks each
customer and every operation, fixed 192 charge, no pending funds, usage/evidence/
outbox identities, no provider repeats, balanced Cala entries and pure proof
verification. Recovery in a clean run is a defect.

Initial bounded exploratory matrix: whole uniform 5/s then 20/s; SSE uniform
5/s then 20/s; SSE hot 20/s. Each has 120-second 10/s warmup and 300-second
measurement. Run one matched control/candidate pair per point. Five repetitions,
80/s boundary, eight-hour endurance and Linux reference remain later gates;
one repetition cannot establish statistical performance superiority. Keep the
predeclared <100 ms p95 overhead target and max(10%,5 ms) p95/p99 comparative
non-regression tolerance. Missing parity prevents a formal adoption pass even
where numerical tolerances pass.

Reuse the 3-second baseline resource guard, 1.5-GiB VM available floor,
5.8-GiB effective PG ceiling, 8-GiB disk floor, no OOM, two consecutive missed
samples stop. 900-second budget per point including audit. Stop sequence on
financial failure or resource guard; no smaller population/relaxed threshold
retry is a pass. No heavy build during measurement. Record interruption and
incomplete intervals verbatim.
