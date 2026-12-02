#!/usr/bin/env python3
"""Validate matched admission/log observations against the streaming soak's financial oracle."""
import argparse
from collections import defaultdict
import json
import math
from pathlib import Path
import re
from uuid import UUID


PHASES = {
    "admission": {
        "key_queue_us", "customer_queue_us", "pool_begin_setup_us",
        "guards_and_ownership_us", "reserve_us", "watch_us",
        "bind_reload_us", "commit_us", "admission_us",
    },
    "request_log": {"log_write_us"},
}


def summarize(logs):
    samples = defaultdict(list)
    runs = []
    for path in logs:
        report = json.loads(path.with_suffix(".json").read_text())
        count = report["requests"]
        accounting = report["accounting"]
        if (count < 1 or report["failures"] or
                any(accounting[k] for k in ("open_holds", "absolute_balance_drift_minor", "reserved_minor")) or
                any(accounting[k] != count for k in ("correct_operations", "operations", "usage_rows")) or
                accounting["expected_minor"] != accounting["charged_minor"] or
                accounting["expected_minor"] != accounting["usage_charged_minor"]):
            raise ValueError(f"{path}: incomplete financial closure")
        seen = {"admission": set(), "request_log": set()}
        for line in path.read_text().splitlines():
            match = re.search(r"DEBUG oxsum_gateway_timing: (admission|request_log) request=([\w-]+) (.*)", line)
            if not match:
                continue
            stage, identity, fields = match.groups()
            identity = UUID(identity)
            if identity in seen[stage]:
                raise ValueError(f"{path}: duplicate {stage} for {identity}")
            seen[stage].add(identity)
            if stage == "request_log" and "written=true" not in fields:
                raise ValueError(f"{path}: operational log write failed")
            observed = dict(re.findall(r"(\w+_us)=(\d+)", fields))
            if set(observed) != PHASES[stage]:
                raise ValueError(f"{path}: unexpected fields for {stage}")
            for key, value in observed.items():
                samples[key].append(int(value))
        if len(seen["admission"]) != count or seen["admission"] != seen["request_log"]:
            raise ValueError(f"{path}: missing matched observations")
        runs.append(report)
    total = sum(run["requests"] for run in runs)
    timings = {}
    for key, values in sorted(samples.items()):
        if len(values) != total:
            raise ValueError(f"incomplete {key} observations")
        values.sort()
        timings[key] = {f"p{p}": values[math.ceil(total * p / 100) - 1] for p in (50, 95, 99)}
    return {"requests": total, "timings_us": timings, "runs": runs}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", type=Path, nargs="+", help="one log per run with a sibling .json soak report")
    print(json.dumps(summarize(parser.parse_args().logs), indent=2))

