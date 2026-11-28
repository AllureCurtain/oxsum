# Gateway baseline evidence, 2026-11-28

Status: local baseline incomplete; formal matrix stopped on its third point.
Issue #1260 records the database OOM and successful-response settlement mismatch.
This curated subset accompanies the results narrative in
[the benchmark report](../../gateway-baseline-results-2026-11-28.md).

`aggregate-report.md` is generated from the original lanes and lists every
executed point, counters, resource samples and readiness gaps. `lane-inventory.ndjson`
hashes the complete matrix/C1/fault/H0 source files; `curated-inventory.ndjson`
hashes the copied subset (excluding this index). The original files and release
artifacts remain in the task's local `baseline-evidence` directory. Secrets and
synthetic key credential files are intentionally excluded from distributed evidence.
`bundle.json` identifies the 78,677,010-byte portable archive. All 1,004 payload
files were checked against its internal SHA-256 index; the index is its 1,005th
file. The retained database is separate and is not included in that archive.

Raw failures and exploratory runs are preserved separately from formal results.
The selected H0 result is h0-c; h0-b was also contaminated and remains available.
No result from a small probe substitutes for a missing matrix point. `workload.json`
paths identify the original local execution and retained failed database.
