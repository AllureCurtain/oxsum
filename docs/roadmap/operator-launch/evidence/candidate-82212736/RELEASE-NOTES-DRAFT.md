# Release candidate 822127369a5cf019317b8e4315bc3678824b828a

Contract version: 0.131.0
Gated by workflow run https://github.com/AllureCurtain/oxsum/actions/runs/47026649386

## Changelog for 0.131.0

    0.131.0 makes the solana defer signal noise-robust (issue #1212):
    `meta.deferCount` now counts distinct 5-minute windows a `pending` row
    was seen deferring — not every deferred verdict — so the 15 s poll and
    repeated confirms during a short outage no longer inflate it; the bump
    stamps `meta.deferCountedAt` and a row without that stamp restarts at 1.
    `solana_deposits_long_deferred` now reports `pending` rows with
    `deferCount` ≥ 12 windows or a first defer over 6 h (was ≥ 20 verdicts
    or 24 h). Still no status change; no request or response shape changes.
