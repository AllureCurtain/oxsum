#!/usr/bin/env bash
# Isolated streaming gateway load and accounting conservation (#685).
# Default: small development workload. --d09: 1,000 billing accounts,
# 10,000 keys, 100 concurrent streams and 20 admissions/s for five minutes.
# --endurance: the same population, 10 offered calls/s for eight hours.
# Uses a local scripted provider and a per-run scratch database, dropped on exit.
# No real provider, payment credentials or existing deployment is used.
set -euo pipefail
cd "$(dirname "$0")/.."
if [ "$#" -gt 1 ]; then
    echo "usage: scripts/soak.sh [--d09|--endurance]" >&2
    exit 2
fi
if [ "${1:-}" = "--d09" ] || [ "${1:-}" = "--endurance" ]; then
    export SOAK_CUSTOMERS="${SOAK_CUSTOMERS:-1000}"
    export SOAK_KEYS_PER_CUSTOMER="${SOAK_KEYS_PER_CUSTOMER:-10}"
    export SOAK_CONCURRENCY="${SOAK_CONCURRENCY:-100}"
    if [ "$1" = "--endurance" ]; then
        export SOAK_RATE="${SOAK_RATE:-10}"
        export SOAK_SECONDS="${SOAK_SECONDS:-28800}"
    else
        export SOAK_RATE="${SOAK_RATE:-20}"
        export SOAK_SECONDS="${SOAK_SECONDS:-300}"
    fi
    export SOAK_STREAM_MS="${SOAK_STREAM_MS:-5000}"
elif [ "$#" -gt 0 ]; then
    echo "usage: scripts/soak.sh [--d09|--endurance]" >&2
    exit 2
fi
# Retain incremental evidence even when the process is interrupted.
if [ -z "${SOAK_REPORT:-}" ]; then
    mkdir -p local-notes/capacity
    report_dir=$(mktemp -d "$PWD/local-notes/capacity/run-XXXXXXXX")
    export SOAK_REPORT="$report_dir/report.json"
fi
# nextest streams the report with --no-capture; a missing DB fails the test.
# The capacity test lives in the aggregate `server` test binary (issue #998).
cargo nextest run -p oxsum-server --test server --run-ignored only -E 'test(/^capacity::gateway_capacity_and_accounting$/)' --no-capture
