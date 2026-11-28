#!/usr/bin/env python3
"""Audit baseline lane coverage and produce a portable local evidence report."""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import re
import statistics
import sys


def read(path):
    return json.loads(path.read_text())


def milliseconds(value):
    return "—" if value is None else f"{value/1000:.2f}"


def resource_summary(path):
    """Summarize observed samples without treating snapshots as hard peaks."""
    clock = read(path / "clock.json")
    result = {"sampling": "five-second process/database snapshots; Docker CLI interval",
              "cpu_percent_semantics": "100% is one logical CPU, not the whole host",
              "processes": {}, "database_bytes_first": None, "database_bytes_last": None,
              "database_bytes_max": 0, "database_cpu_percent_max": None,
              "database_memory_mib_max": None, "competing_samples": 0,
              "unavailable_docker_samples": 0, "resource_sample_errors": 0}
    for row in map(json.loads, (path / "resources/samples.ndjson").read_text().splitlines()):
        size = row.get("bytes")
        if size is not None:
            if result["database_bytes_first"] is None:
                result["database_bytes_first"] = size
            result["database_bytes_last"] = size
            result["database_bytes_max"] = max(result["database_bytes_max"], size)
        result["competing_samples"] += bool(row.get("competing_builds_or_tests"))
        result["resource_sample_errors"] += "sample_error" in row
        for line in row.get("processes", "").splitlines():
            pid, cpu, rss, *_ = line.split()
            role = "gateway" if int(pid) == clock["server_pid"] else "generator_and_mock"
            item = result["processes"].setdefault(role, {"cpu_percent_max": 0, "rss_mib_max": 0, "samples": 0})
            item["cpu_percent_max"] = max(item["cpu_percent_max"], float(cpu))
            item["rss_mib_max"] = max(item["rss_mib_max"], int(rss)/1024)
            item["samples"] += 1
    docker = path / "resources/docker-stats.ndjson"
    if docker.exists():
        raw = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", docker.read_text())
        for line in raw.splitlines():
            if not line.strip():
                continue
            row = json.loads(line)
            try:
                cpu = float(row["CPUPerc"].rstrip("%"))
            except ValueError:
                result["unavailable_docker_samples"] += 1
                continue
            result["database_cpu_percent_max"] = max(result["database_cpu_percent_max"] or 0, cpu)
            memory = re.fullmatch(r"([0-9.]+)([KMGT]?i?B)", row["MemUsage"].split(" / ")[0])
            if memory:
                scale = {"B": 1/2**20, "KiB": 1/1024, "MiB": 1, "GiB": 1024,
                         "TiB": 1024**2, "kB": 1000/2**20, "MB": 1e6/2**20, "GB": 1e9/2**20}
                value = float(memory[1])*scale[memory[2]]
                result["database_memory_mib_max"] = max(result["database_memory_mib_max"] or 0, value)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--matrix", type=Path, required=True)
    parser.add_argument("--contracts", type=Path, required=True)
    parser.add_argument("--faults", type=Path, required=True)
    parser.add_argument("--historical", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    roots = {name: getattr(args, name).resolve() for name in ("matrix", "contracts", "faults", "historical")}
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    gaps = []
    limitations = []
    runs = []
    for path in sorted(roots["matrix"].glob("*/summary.json")):
        summary = read(path)
        cfg = read(path.parent / "workload.json")
        runs.append((path.parent, cfg, summary))
        for name in ("manifest.json", "requests.ndjson", "operations.ndjson", "attempts.ndjson", "financial-oracle.json", "report.md"):
            if not (path.parent / name).exists():
                gaps.append(f"{path.parent.name}: missing {name}")
        if summary.get("exploratory") or not summary.get("valid_clean_path"):
            gaps.append(f"{path.parent.name}: exploratory or invalid clean path")
        if summary.get("load_system_limited"):
            message = f"{path.parent.name}: load system limited; capacity cannot be attributed solely to the gateway"
            if cfg["lane"] == "P2":
                limitations.append(message)
            else:
                gaps.append(message)
        rows = sum(1 for _ in (path.parent / "measured-requests.ndjson").open())
        if rows != cfg["duration_secs"] * cfg["rate"]:
            gaps.append(f"{path.parent.name}: intended arrivals missing")
    interrupted = []
    guard = read(roots["matrix"] / "guard-result.json") if (roots["matrix"] / "guard-result.json").exists() else {}
    for path in sorted(roots["matrix"].glob("*/workload.json")):
        if (path.parent / "summary.json").exists():
            continue
        cfg = read(path)
        request_path = path.parent / "measured-requests.ndjson"
        requests = [json.loads(line) for line in request_path.read_text().splitlines()] if request_path.exists() else []
        interrupted.append({"point": path.parent.name, "profile": cfg["profile"], "lane": cfg["lane"], "rate": cfg["rate"],
                            "planned_arrivals": cfg["duration_secs"] * cfg["rate"], "recorded_outcomes": dict(Counter(r["outcome"] for r in requests)),
                            "recorded_rows": len(requests), "reason": guard.get("safety_stop") if guard.get("last_point") == path.parent.name else "incomplete output"})
        gaps.append(f"{path.parent.name}: interrupted; no complete financial oracle or measurement summary")
    coverage = Counter((c["profile"], c["lane"], c["rate"], c["hot"]) for _, c, _ in runs)
    for profile in ("legacy", "reported"):
        for lane in ("P0", "P1"):
            if coverage[(profile, lane, 20, False)] != 5:
                gaps.append(f"{profile}/{lane}: requires five primary repetitions")
        for rate in (5, 10, 20, 40, 80, 160):
            if coverage[(profile, "P2", rate, False)] < 1:
                gaps.append(f"{profile}/P2/{rate}: missing capacity point")
        for hot in (False, True):
            if coverage[(profile, "P3", 20, hot)] < 1:
                gaps.append(f"{profile}/P3/hot={hot}: missing fairness point")
    for lane in ("C0-whole", "C0-sse"):
        if coverage[("legacy", lane, 20, False)] < 1:
            gaps.append(f"{lane}: missing direct calibration")
    contracts = read(roots["contracts"] / "c1.json") if (roots["contracts"] / "c1.json").exists() else {}
    coverage_path = roots["contracts"] / "coverage.json"
    contract_coverage = read(coverage_path) if coverage_path.exists() else {}
    if not contract_coverage.get("passed"):
        gaps.append("explicit required C1 fixture coverage missing or incomplete")
    faults = read(roots["faults"] / "faults.json") if (roots["faults"] / "faults.json").exists() else {}
    h0 = read(roots["historical"] / "h0.json") if (roots["historical"] / "h0.json").exists() else {}
    if not contracts.get("groups") or not all(g.get("passed") for g in contracts.get("groups", [])):
        gaps.append("C1 contract execution missing or failed")
    if not faults.get("passed") or len(faults.get("cases", [])) != 6:
        gaps.append("six process-loss boundaries missing or failed")
    if not h0:
        gaps.append("historical D09 execution missing")
    if h0.get("load_system_limited") or (roots["historical"] / "competing-work-observed.json").exists():
        gaps.append("historical D09 overlapped competing build/test work")
    proofs = Counter()
    for path in (roots["contracts"] / "proofs").glob("*.json"):
        proof = read(path)
        description = json.loads(proof["bundle"]["entry"]["description"])
        proofs[(description.get("kind", "unknown"), proof.get("arithmetic", "unknown"))] += 1
        if not proof.get("verified") or proof.get("arithmetic") == "Mismatch":
            gaps.append(f"independent proof failed: {path.name}")
    if not proofs:
        gaps.append("C1 representative proof exports missing")
    status = "local baseline ready" if not gaps else "local baseline incomplete"
    resources = {path.name: resource_summary(path) for path, _, _ in runs}
    (output / "resources.json").write_text(json.dumps(resources, indent=2)+"\n")
    rows = ["# Gateway baseline v1 — local rehearsal", "", f"Status: **{status}**.", "",
            "This is macOS/local Docker evidence. Reference 4-vCPU/8-GiB Linux certification and S0 endurance were not executed.", "",
            f"Measured points: {len(runs)} / 38. Completed summaries are shown below; interrupted points are listed separately.", "",
            "## Primary repetitions", "", "| Profile | Lane | Runs | Completion p95 median (ms) | p95 range (ms) | Completed / offered |", "| --- | --- | ---: | ---: | ---: | ---: |"]
    for profile in ("legacy", "reported"):
        for lane in ("P0", "P1"):
            group = [s for _, c, s in runs if c["profile"] == profile and c["lane"] == lane]
            values = [s["client"]["completion_us"]["p95"]/1000 for s in group if s["client"]["completion_us"]["p95"] is not None]
            median = f"{statistics.median(values):.2f}" if values else "—"
            span = f"{min(values):.2f}–{max(values):.2f}" if values else "—"
            completed = sum(s["client"]["outcomes"].get("completed", 0) for s in group)
            offered = sum(s["client"]["offered"] for s in group)
            rows.append(f"| {profile} | {lane} | {len(group)} | {median} | {span} | {completed} / {offered} |")
    rows += ["", "## Calibration and every primary repetition", "",
             "| Point | Completed / offered | First content p95 / p99 (ms) | Completion p95 / p99 (ms) | Goodput/s | Load limited |",
             "| --- | ---: | ---: | ---: | ---: | --- |"]
    for path, cfg, summary in runs:
        if cfg["lane"] not in ("C0-whole", "C0-sse", "P0", "P1"):
            continue
        client = summary["client"]
        content = client["first_content_us"]
        completion = client["completion_us"]
        goodput = "n/a" if cfg["direct"] else f"{summary['goodput']['per_second']:.2f}"
        rows.append(f"| {path.name} | {client['outcomes'].get('completed', 0)} / {client['offered']} | {milliseconds(content['p95'])} / {milliseconds(content['p99'])} | {milliseconds(completion['p95'])} / {milliseconds(completion['p99'])} | {goodput} | {summary['load_system_limited']} |")
    rows += ["", "Goodput requires correct durable settlement, first content <=300 ms and completion <=5,100 ms. C0 bypasses billing and has no financial goodput."]
    rows += ["", "## Capacity and fairness", "", "| Profile | Lane | Offered/s | Distribution | Completed | Completion p95 (ms) | Quiet p95 (ms) | Load system limited |", "| --- | --- | ---: | --- | ---: | ---: | ---: | --- |"]
    for _, cfg, summary in runs:
        if cfg["lane"] not in ("P2", "P3"):
            continue
        rows.append(f"| {cfg['profile']} | {cfg['lane']} | {cfg['rate']} | {'80% hot' if cfg['hot'] else 'uniform'} | {summary['client']['outcomes'].get('completed', 0)} | {milliseconds(summary['client']['completion_us']['p95'])} | {milliseconds(summary['quiet_cohort']['completion_us']['p95'])} | {summary.get('load_system_limited')} |")
    rows += ["", "## Interrupted points", ""]
    for item in interrupted:
        rows += [f"- {item['point']}: {item['reason']}; {item['recorded_rows']} recorded outcome rows of {item['planned_arrivals']} planned arrivals. Outcomes: `{json.dumps(item['recorded_outcomes'], sort_keys=True)}`."]
    if interrupted:
        rows += ["", "Missing outcome rows include in-flight/unrecorded and not-yet-offered work; they are not all failures. These points have no complete oracle, full-interval throughput or clean-path pass. A later recovery audit cannot change the interrupted measurement's status."]
    else:
        rows += ["No interrupted point directories found."]
    rows += ["", "## Counters, outcomes and drain", "",
             "| Point | Submitted / received / admitted / dispatched / settled | Outcomes | Client drain (s) | Additional settlement drain (s) | Recovery repairs |",
             "| --- | --- | --- | ---: | ---: | ---: |"]
    for path, cfg, summary in runs:
        client = summary["client"]
        counters = " / ".join(str(n) for n in [client["submitted"], summary["received"], summary["admitted"], summary["dispatched"], summary["settled"]])
        rows.append(f"| {path.name} | {counters} | {json.dumps(client['outcomes'], sort_keys=True)} | {summary['timing']['drain_seconds']:.3f} | {summary['settlement_drain']['measured_seconds_after_client_drain']:.3f} | {summary['background_recovery_observations']} |")
    rows += ["", "C0 has zero gateway counters. Latency percentiles describe completed requests; the outcome denominator includes errors, timeouts and unsent arrivals.",
             "", "## Observed resources", "", "| Point | Gateway CPU / RSS (MiB) | Generator/mock CPU / RSS (MiB) | PostgreSQL CPU / memory (MiB) | Database size (MiB) | Competing samples |",
             "| --- | ---: | ---: | ---: | ---: | ---: |"]
    for name, resource in resources.items():
        def process(role):
            value = resource["processes"].get(role, {})
            return f"{value.get('cpu_percent_max', 0):.1f}% / {value.get('rss_mib_max', 0):.1f}"
        rows.append(f"| {name} | {process('gateway')} | {process('generator_and_mock')} | {resource['database_cpu_percent_max']}% / {resource['database_memory_mib_max']} | {resource['database_bytes_max']/2**20:.1f} | {resource['competing_samples']} |")
    rows += ["", "These are sampled maxima across warm-up, measurement and audit, not continuous peaks. CPU 100% represents one logical CPU. PostgreSQL container memory excludes Docker VM overhead; processes must not be added as if they were simultaneous peaks. Raw traces retain database waits, transaction counters/ages, WAL position and job timing. Docker CPU values are unvalidated CLI observations; values above the available CPU envelope must not be interpreted as actual utilization (point 09 includes such an anomalous sample)."]
    rows += ["", "## Financial and clean-path exceptions", ""]
    exceptions = False
    for path, _, summary in runs:
        if summary["valid_clean_path"]:
            continue
        exceptions = True
        audit = read(path / "financial-oracle.json")
        rows += [f"### {path.name}", "",
                 f"Oracle status: `{audit.get('status')}`. Open holds: {audit.get('open_holds')}; pending recovery: {audit.get('pending_recovery')}. "
                 f"Background repairs: {summary['background_recovery_observations']}; missing success phase sets: {summary['missing_success_events']}; resource sample errors: {summary['resource_sample_errors']}.", ""]
        rows += [f"- {message}" for message in audit.get("errors", []) + audit.get("inconclusive", [])]
        rows += [""]
    if not exceptions:
        rows += ["No financial or clean-path exception in the completed summaries. Interrupted points are excluded from this assertion.", ""]
    rows += ["", "## Historical target", "", f"H0 target results: `{json.dumps(h0.get('targets', {}))}`.", "",
             "H0 retains its historical submitted/scheduling-time counter, debug profile, skip ticks and disabled workers. An unmet target remains unmet.", "",
             "## Correctness and proof scope", "", f"C1 exported {sum(proofs.values())} independently checked proofs across {len(proofs)} classes.", "",
             "| Outcome | Arithmetic status | Proofs |", "| --- | --- | ---: |"]
    rows += [f"| {kind} | {arithmetic} | {count} |" for (kind, arithmetic), count in sorted(proofs.items())]
    rows += ["", "## Process-loss outcomes", "", "| SIGKILL boundary | Expected charge (minor) | Recovery (s) | Provider receipts / after replay | Passed |", "| --- | ---: | ---: | ---: | --- |"]
    for case in faults.get("cases", []):
        rows.append(f"| {case['stage']} | {case['expected_charge_minor']} | {case['crash']['recovery_seconds']:.3f} | {case['provider_receipts']} / {case['receipts_after_replay']} | {case['passed']} |")
    rows += ["", "Inclusion/content, arithmetic and signed-price checks are distinct. No provider-truth or external witness certification is implied.", "",
             "## Reproduction", "", "Build the recorded commit with Cargo.lock, the recorded Rust toolchain, frontend assets and verifier WASM. Use `scripts/gateway-baseline.py` with fresh output directories. Read each manifest/workload file before reproduction; preserve resource placement, limits, transport, warm-up and observability. All repetitions and failed points remain in the evidence inventory.", "",
             "## Gaps and limitations", ""]
    rows += [f"- {gap}" for gap in gaps] or ["- No local readiness coverage gap identified by the bundle audit."]
    rows += [f"- {limitation}" for limitation in limitations]
    rows += ["- Whole-stack resources share a local host/VM; these results do not establish Linux release capacity.",
             "- Legacy has no public switch disabling its bounded 429 retry; the success-only fixture and one-attempt oracle constrain the observed path.",
             "- Phase/event instrumentation and SQLx pool timing add overhead and must be matched by later candidates.",
             "- Cross-process settlement lag uses wall-clock alignment; per-process intervals are monotonic.",
             "- Sparse customer samples establish quiet-cohort distributions, not each account's p99.", ""]
    (output / "report.md").write_text("\n".join(rows))
    (output / "readiness.json").write_text(json.dumps({"status": status, "gaps": gaps, "measurement_limitations": limitations, "roots": {k: str(v) for k, v in roots.items()},
                                                     "run_count": len(runs), "interrupted_points": interrupted, "unexecuted_points": 38-len(runs)-len(interrupted), "proof_classes": [dict(kind=k, arithmetic=a, count=n) for (k, a), n in proofs.items()]}, indent=2)+"\n")
    with (output / "inventory.ndjson").open("w") as inventory:
        for kind, root in roots.items():
            for path in sorted(root.rglob("*")):
                if not path.is_file() or path.name.startswith("."):
                    continue
                with path.open("rb") as stream:
                    sha = hashlib.file_digest(stream, "sha256").hexdigest()
                inventory.write(json.dumps({"group": kind, "path": str(path.relative_to(root)), "bytes": path.stat().st_size, "sha256": sha})+"\n")
    print(output / "report.md")
    return 0 if not gaps else 1


if __name__ == "__main__":
    sys.exit(main())
