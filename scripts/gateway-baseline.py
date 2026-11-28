#!/usr/bin/env python3
"""Execute isolated gateway baseline lanes and preserve immutable evidence (#1258)."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import re
import statistics
import shutil
import subprocess
import sys
import time
import uuid

ROOT = Path(__file__).resolve().parents[1]
SEED = 20261128
CONTROL = "ee1750d58adfdd41a6ed03afc268fa460d6dfb69"
SERVER_FILTER = "test(/^(gateway|operations|faults|cache|serving|tasks|heads|entitlement)::/)"
CORE_FILTER = "test(/^(usage_recovery|billing_policies|operations|settlement_tx)::/)"


def capture(*args):
    result = subprocess.run(args, cwd=ROOT, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    return {"exit_code": result.returncode, "output": result.stdout.strip()}


def save(path, value):
    with path.open("x") as out:
        json.dump(value, out, indent=2)
        out.write("\n")


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def competing_work():
    snapshot = capture("ps", "-Ao", "pid=,ppid=,comm=")
    processes = {}
    for line in snapshot["output"].splitlines():
        parts = line.strip().split(None, 2)
        if len(parts) == 3 and parts[0].isdigit() and parts[1].isdigit():
            processes[int(parts[0])] = (int(parts[1]), parts[2])
    busy = []
    for pid, (_, executable) in processes.items():
        if Path(executable).name not in {"cargo", "rustc", "cargo-nextest"}:
            continue
        ancestor = pid
        visited = set()
        while ancestor in processes and ancestor not in visited and ancestor != os.getpid():
            visited.add(ancestor)
            ancestor = processes[ancestor][0]
        if ancestor != os.getpid():
            busy.append({"pid": pid, "executable": executable})
    return busy


def command(args, log, extra_env=None, monitor=False):
    env = os.environ.copy()
    env.update(extra_env or {})
    start = time.monotonic()
    print(f"Running {log.name}", flush=True)
    with log.open("x") as out:
        if monitor:
            result = subprocess.Popen([str(a) for a in args], cwd=ROOT, stdout=out, stderr=subprocess.STDOUT, env=env)
            with (log.parent / "h0-host-load.ndjson").open("x") as trace:
                while result.poll() is None:
                    trace.write(json.dumps({"elapsed_seconds": time.monotonic()-start, "competing": competing_work()})+"\n")
                    trace.flush()
                    time.sleep(5)
        else:
            result = subprocess.run([str(a) for a in args], cwd=ROOT, stdout=out, stderr=subprocess.STDOUT, env=env)
    save(log.with_suffix(".execution.json"), {"command": [str(a) for a in args], "returncode": result.returncode,
                                           "duration_seconds": time.monotonic()-start})
    if result.returncode:
        raise RuntimeError(f"command failed ({result.returncode}); evidence retained at {log}")


def matrix():
    primary = [(profile, lane, 20, False, repeat) for profile in ("legacy", "reported")
               for lane in ("P0", "P1") for repeat in range(1, 6)]
    random.Random(SEED).shuffle(primary)
    calibration = [("legacy", "C0-whole", 20, False, 1), ("legacy", "C0-sse", 20, False, 1)]
    capacity = [(profile, "P2", rate, False, 1) for profile in ("legacy", "reported") for rate in (5, 10, 20, 40, 80, 160)]
    fairness = [(profile, "P3", 20, hot, 1) for profile in ("legacy", "reported") for hot in (False, True)]
    return calibration+primary+capacity+fairness


def configuration(root, binary, profile, lane, rate, hot, repeat, probe, ordinal):
    label = f"{ordinal:02}-{profile}-{lane.lower()}-{rate}-{'hot' if hot else 'uniform'}-{repeat}"
    path = root / label
    path.mkdir()
    (path / "resources").mkdir()
    identity = uuid.uuid5(uuid.UUID(root.name) if len(root.name) == 36 else uuid.NAMESPACE_URL, str(root / label))
    token = hashlib.sha256(str(root).encode()).hexdigest()[:10]
    return dict(output=str(path), binary=str(binary), credentials=str(root / f".{profile}-credentials.json"),
                database=f"oxsum_baseline_{token}_{ordinal}", template=f"oxsum_baseline_{token}_{profile}", run_id=str(identity),
                profile=profile, lane=lane, customers=10 if probe else 1000, keys_each=2 if probe else 10,
                duration_secs=4 if probe else 300, warmup_secs=2 if probe else 120, rate=rate,
                ceiling=1024, pool=30, stream=lane not in ("P0", "C0-whole"), direct=lane.startswith("C0"), hot=hot,
                mock_port=41181, server_port=41182)


def manifest(binary, runner, mode, allow_competing_work=False):
    return {"schema": 1, "created_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            "control_source": CONTROL, "runner_commit": capture("git", "rev-parse", "HEAD"),
            "competing_work_policy": "record and continue; interference still limits attribution" if allow_competing_work else "refuse at preflight; record during measurement",
            "working_tree": capture("git", "status", "--porcelain"), "executable_sha256": digest(binary),
            "runner_sha256": digest(runner),
            "artifact_build_identity": json.loads((binary.parent / "identity.json").read_text()) if (binary.parent / "identity.json").exists() else None, "cargo_lock_sha256": digest(ROOT / "Cargo.lock"),
            "embedded_assets": {str(p.relative_to(ROOT)): digest(p) for directory in (ROOT/"web/dist", ROOT/"crates/web/verify-wasm") for p in sorted(directory.rglob("*")) if p.is_file()},
            "rust": capture("rustc", "-Vv"), "cargo": capture("cargo", "-V"),
            "mode": mode, "build_profile": "historical debug test harness" if mode in ("h0", "c1") else "release",
            "release_artifact_role": "identity only; this lane executes the test harness" if mode in ("h0", "c1") else "executed gateway and runner", "features": "default (otlp)", "environment_class": "local rehearsal",
            "host": {"hostname": platform.node(), "system": platform.platform(), "machine": platform.machine(),
                     "cpu": capture("sysctl", "-n", "hw.ncpu", "hw.memsize", "machdep.cpu.brand_string"),
                     "storage": capture("df", "-h", str(ROOT)), "storage_device": capture("diskutil", "info", "/"),
                     "kernel": capture("uname", "-a")},
            "docker": capture("docker", "info", "--format", "{{json .NCPU}} {{json .MemTotal}} {{json .OperatingSystem}} {{json .KernelVersion}} {{json .Driver}}"),
            "database_image": capture("docker", "inspect", "oxsum-postgres-1", "--format", "{{.Image}} {{.Config.Image}}"),
            "database_version": capture("docker", "exec", "oxsum-postgres-1", "psql", "-U", "postgres", "-d", "postgres", "-Atc", "SELECT version()"),
            "resource_boundary": "macOS gateway and runner; PostgreSQL inside the existing Docker VM; not the 4-vCPU/8-GiB Linux reference",
            "competing_processes": capture("ps", "-Ao", "pid,pcpu,pmem,comm"),
            "placement": {"gateway": "separate production process with normal jobs", "generator_mock": "shared runner process",
                          "database": "loopback PostgreSQL Docker volume", "observer_database_pool": 4},
            "transport": {"http": "HTTP/1.1 loopback, no TLS or proxy", "deadline_seconds": 30,
                          "connection_reuse": "reqwest pooled; maximum 1024 idle connections", "client_retries": 0,
                          "legacy_upstream_retry": "no disable switch; fixture success and one-attempt oracle constrain execution"},
            "instrumentation": "opt-in synchronous NDJSON phase sink, five-second resource/metrics samples, every mock emission recorded",
            "seed": SEED, "funding_minor": 1_000_000_000, "prices_minor_per_token": {"input": 1, "output": 1},
            "admission": {"request_input_bound_bytes_at_least": 549, "max_output_tokens": 64,
                          "tier_rpm": 100_000, "key_rpm": 100_000, "key_concurrent_holds": 2048,
                          "key_spend_cap": 1_000_000_000, "key_tpm": 100_000_000},
            "cache": "disabled; no cache configured", "external_integrations": "none; synthetic provider only"}


def performance(root, binary, runner, probe, allow_competing_work=False):
    points = [(p, lane, 5, False, 1) for p in ("legacy", "reported") for lane in ("P0", "P1")] if probe else matrix()
    save(root / "matrix.json", {"seed": SEED, "points": points, "exploratory": probe})
    seeded = set()
    summaries = []
    for ordinal, (profile, lane, rate, hot, repeat) in enumerate(points, 1):
        print(f"Point {ordinal}/{len(points)}: {profile} {lane} {rate}/s {'hot' if hot else 'uniform'} repetition {repeat}", flush=True)
        cfg = configuration(root, binary, profile, lane, rate, hot, repeat, probe, ordinal)
        out = Path(cfg["output"])
        save(out / "workload.json", cfg)
        if profile not in seeded:
            command([runner, "seed", out / "workload.json"], out / "seed.log")
            database_url = os.environ.get("BASELINE_DATABASE_URL", "postgres://postgres:postgres@127.0.0.1:5432/postgres")
            # Inspect the isolated template using the existing local PostgreSQL client.
            if database_url == "postgres://postgres:postgres@127.0.0.1:5432/postgres":
                population = capture("docker", "exec", "oxsum-postgres-1", "psql", "-U", "postgres", "-d", cfg["template"], "-Atc",
                                     "SELECT json_build_object('customers',(SELECT count(*) FROM oxsum.organizations),'keys',(SELECT count(*) FROM oxsum.api_keys))")
                if population["exit_code"]:
                    raise RuntimeError("template population inspection failed")
                counts = json.loads(population["output"])
                save(out / "population.json", counts)
                if counts != {"customers": cfg["customers"], "keys": cfg["customers"]*cfg["keys_each"]}:
                    raise RuntimeError("template population differs from declared workload")
            seeded.add(profile)
        shutil.copyfile(root / "manifest.json", out / "manifest.json")
        # Do not call a point reproducible while another build/test is in flight.
        busy = competing_work()
        if busy:
            save(out / "competing-work.json", {"processes": busy})
            if not allow_competing_work:
                raise RuntimeError(f"competing build/test before measurement; resume with a fresh point after it exits: {out}")
            print("Competing work recorded; continuing under the explicit local environment policy", flush=True)
        with (out / "resources/docker-stats.raw").open("x") as resource_log:
            observer = subprocess.Popen(["docker", "stats", "oxsum-postgres-1", "--format", "{{json .}}"], stdout=resource_log, stderr=subprocess.STDOUT)
            try:
                command([runner, "run", out / "workload.json"], out / "runner.log")
            finally:
                observer.terminate()
                observer.wait(timeout=10)
                # Docker's streaming CLI emits terminal controls even into a file.
                raw = (out / "resources/docker-stats.raw").read_text()
                clean = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", raw)
                with (out / "resources/docker-stats.ndjson").open("x") as parsed:
                    for line in clean.splitlines():
                        if line.strip():
                            parsed.write(json.dumps(json.loads(line))+"\n")
                # A failed execution is still a result; preserve its review entry.
                summary_file = out / "summary.json"
                status = json.loads(summary_file.read_text()).get("valid_clean_path") if summary_file.exists() else None
                (out / "report.md").write_text(f"# {profile} {lane} local baseline\n\n"
                    f"{'Exploratory probe; not a readiness result.' if probe else 'One declared matrix repetition.'}\n\n"
                    f"Clean-path status: {status}. False or absent status cannot pass readiness.\n\n"
                    "Read manifest.json for artifact and host identity, workload.json and *-schedule.ndjson for the exact schedule, "
                    "summary.json for outcomes and latency, and financial-oracle.json for every account/operation. "
                    "Failed runs preserve their database and evidence. Synthetic credentials remain outside the bundle. "
                    "Choose new run IDs/databases for reproduction. No Linux certification or endurance claim.\n")
        summary = json.loads((out / "summary.json").read_text())
        summaries.append({"path": out.name, "summary": summary})
        if not summary["valid_clean_path"]:
            raise RuntimeError(f"clean-path defect: {out}; evidence and database preserved")
        command([runner, "drop", out / "workload.json"], out / "database-cleanup.log")
    variations = {}
    for profile in ("legacy", "reported"):
        for lane in ("P0", "P1"):
            group = [r["summary"] for r in summaries if r["summary"]["profile"] == profile and r["summary"]["lane"] == lane]
            variation = {"repetitions": len(group)}
            for metric in ("first_content_us", "completion_us"):
                for quantile in ("p50", "p95", "p99"):
                    values = [r["client"][metric][quantile] for r in group if r["client"][metric][quantile] is not None]
                    if values:
                        variation[f"{metric}_{quantile}"] = {"each": values, "median": statistics.median(values),
                            "minimum": min(values), "maximum": max(values), "sample_stdev": statistics.stdev(values) if len(values)>1 else None}
            variations[f"{profile}/{lane}"] = variation
    save(root / "aggregate.json", {"variation": variations, "runs": summaries, "readiness": "exploratory" if probe else "performance matrix executed; C1/H0 and coverage review still required"})


def contract_coverage(root):
    required = json.loads((ROOT / "scripts/gateway-baseline-cases.json").read_text())
    passed = set()
    for log in root.glob("*.log"):
        passed.update(re.findall(r"test ([\w:]+) \.\.\. ok", log.read_text()))
    groups = {name: {"required": names, "missing": [n for n in names if n not in passed]}
              for name, names in required.items()}
    return {"passed": all(not group["missing"] for group in groups.values()), "groups": groups,
            "process_loss": "six real SIGKILL boundaries audited separately",
            "proof_scope": "exported inclusion/content and integer arithmetic; price binding separately in performance proof"}


def correctness(root):
    database = os.environ.get("BASELINE_DATABASE_URL", "postgres://postgres:postgres@127.0.0.1:5432/postgres")
    proofs = root / "proofs"
    proofs.mkdir()
    groups = [("server", SERVER_FILTER), ("core", CORE_FILTER)]
    results = []
    for crate, selection in groups:
        args = ["cargo", "nextest", "run", "--locked", "-p", f"oxsum-{crate}", "--test", crate,
                "-E", selection, "--no-capture", "--test-threads", "4"]
        command(args, root / f"c1-{crate}.log", {"DATABASE_URL": database, "OXSUM_BASELINE_PROOFS": str(proofs)})
        results.append({"crate": crate, "filter": selection, "passed": True})
    save(root / "coverage.json", contract_coverage(root))
    save(root / "c1.json", {"groups": results, "coverage": "repository contract/fault fixtures; process-loss and representative proof coverage require explicit review"})


def faults(root, binary, runner):
    stages = ["received", "admitted", "dispatched", "upstream_headers", "usage_checkpoint", "settled"]
    results = []
    for ordinal, stage in enumerate(stages, 1):
        cfg = configuration(root, binary, "reported", "C1-process", 1, False, ordinal, True, ordinal)
        cfg["pause_stage"] = stage
        cfg["warmup_secs"] = 0
        cfg["duration_secs"] = 1
        out = Path(cfg["output"])
        save(out / "workload.json", cfg)
        if ordinal == 1:
            command([runner, "seed", out / "workload.json"], out / "seed.log")
        command([runner, "fault", out / "workload.json"], out / "fault.log")
        result = json.loads((out / "summary.json").read_text())
        results.append(result)
        command([runner, "drop", out / "workload.json"], out / "database-cleanup.log")
    save(root / "faults.json", {"passed": all(r["passed"] for r in results), "cases": results})


def historical(root, allow_competing_work=False):
    env = {"DATABASE_URL": os.environ.get("BASELINE_DATABASE_URL", "postgres://postgres:postgres@127.0.0.1:5432/postgres"),
           "SOAK_REPORT": str(root / "h0-raw.json")}
    for key in list(os.environ):
        if key.startswith("SOAK_"):
            raise ValueError(f"remove {key}: H0 must use its original defaults")
    busy = competing_work()
    if busy:
        save(root / "competing-work.json", {"processes": busy})
        if not allow_competing_work:
            raise RuntimeError("competing build/test before historical measurement")
    command(["bash", ROOT / "scripts/soak.sh", "--d09"], root / "h0.log", env, monitor=True)
    competing = [json.loads(line) for line in (root / "h0-host-load.ndjson").read_text().splitlines() if json.loads(line)["competing"]]
    raw = json.loads((root / "h0-raw.json").read_text())
    save(root / "h0.json", {"raw": raw, "load_system_limited": bool(competing), "competing_samples": len(competing), "admitted_per_second_semantics": "submitted count divided by scheduling time; not authoritative admissions",
                            "targets": {"submitted_per_second_at_least_20": raw["admitted_per_second"] >= 20,
                                        "overhead_p95_below_100ms": raw["latency_us"]["overhead_upper_bound_p95"] < 100_000},
                            "profile": "historical debug harness; workers disabled; original funding and 90-second timeout preserved"})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--mode", choices=("probe", "matrix", "c1", "h0", "faults"), required=True)
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--runner", type=Path)
    parser.add_argument("--allow-competing-work", action="store_true",
                        help="record concurrent local builds/tests and continue; retain all attribution/readiness limits")
    args = parser.parse_args()
    target = Path(json.loads(subprocess.check_output(["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=ROOT))["target_directory"])
    binary = (args.binary or target / "release/oxsum").resolve()
    runner = (args.runner or target / "release/examples/gateway_baseline").resolve()
    root = args.output.resolve()
    root.mkdir(parents=True, exist_ok=False)
    save(root / "manifest.json", manifest(binary, runner, args.mode, args.allow_competing_work))
    try:
        if args.mode == "c1": correctness(root)
        elif args.mode == "h0": historical(root, args.allow_competing_work)
        elif args.mode == "faults": faults(root, binary, runner)
        else: performance(root, binary, runner, args.mode == "probe", args.allow_competing_work)
    except (RuntimeError, ValueError, OSError, subprocess.SubprocessError) as error:
        save(root / "failure.json", {"error": str(error), "evidence_preserved": True})
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
