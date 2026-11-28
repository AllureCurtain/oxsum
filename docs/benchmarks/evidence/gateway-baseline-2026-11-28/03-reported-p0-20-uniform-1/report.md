# Reported P0 local baseline — failed measurement

This is the first full-population gateway point, not a successful baseline.
The 300-second interval offered and submitted 6,000 requests: 5,769 protocol
completions, 203 HTTP 429 POOL_BUSY responses and 28 HTTP 500 responses.
PostgreSQL suffered an OOM kill at 2026-11-28 18:09:14 Asia/Shanghai and recovered.
Normal gateway workers repaired 43 operations. Financial closure required an
additional 95.657 seconds after client drain.

Six protocol-completed responses were ultimately released for zero charge after
usage evidence failed to persist; the clean fixture expected 192 minor units each.
The 1,152-minor difference is a failed baseline expectation, not proof of internal
ledger imbalance or customer loss. All reservations and recovery records closed.
The runner exited nonzero; this database and all evidence remain intact. The
remaining 35 matrix points were not run.

Read financial-oracle.json, summary.json, requests.ndjson and database-incident/
for correlated evidence, including the Docker OOM event, PostgreSQL recovery log,
resource samples, and the six client/operation/usage/recovery records. This report
entry was added during post-run analysis; original raw evidence was preserved.
