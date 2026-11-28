#!/usr/bin/env python3
"""One finite, fail-closed 1,000-wallet diagnostic, never a matrix acceptance."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import time
import uuid

GIB = 1024 ** 3
CONTAINER = "oxsum-postgres-1"
LIMITS = {"vm_available_min_bytes": int(1.5 * GIB),
          "postgres_effective_max_bytes": int(5.8 * GIB),
          "disk_available_min_bytes": 8 * GIB,
          "wall_seconds": 720, "sample_seconds": 3,
          "consecutive_observation_failures": 2}


def run(args, timeout=8):
    return subprocess.run(args, check=True, capture_output=True, text=True, timeout=timeout).stdout


def sql(query, database="postgres"):
    return run(["docker", "exec", "-e", "PGOPTIONS=-c statement_timeout=2000", CONTAINER,
                "psql", "-X", "-U", "postgres", "-d", database, "-Atc", query])


def save(path, value):
    with path.open("x") as output:
        json.dump(value, output, indent=2)
        output.write("\n")


def digest(path):
    with Path(path).open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def resources(root, database):
    raw = run(["docker", "exec", CONTAINER, "cat", "/proc/meminfo",
               "/sys/fs/cgroup/memory.current", "/sys/fs/cgroup/memory.stat",
               "/sys/fs/cgroup/memory.events"])
    values = {}
    for line in raw.splitlines():
        parts = line.split()
        if len(parts) == 1 and parts[0].isdigit():
            values["memory_current"] = int(parts[0])
        elif len(parts) >= 2:
            values[parts[0].rstrip(":")] = int(parts[1]) * (1024 if len(parts) == 3 and parts[2] == "kB" else 1)
    # PostgreSQL sees VM memory in /proc; Docker usage subtracts inactive file cache.
    result = {"vm_available_bytes": values["MemAvailable"], "vm_total_bytes": values["MemTotal"],
              "postgres_current_bytes": values["memory_current"],
              "postgres_effective_bytes": values["memory_current"] - values["inactive_file"],
              "oom_kill": values["oom_kill"], "disk_available_bytes": shutil.disk_usage(root).free,
              "memory_raw": raw}
    # This transient safety connection is in addition to runner observer/audit pool 4.
    result["connections"] = json.loads(sql("SELECT coalesce(json_agg(t),'[]') FROM (SELECT datname,state,wait_event_type,wait_event,count(*) FROM pg_stat_activity WHERE backend_type='client backend' GROUP BY datname,state,wait_event_type,wait_event) t"))
    result["competing"] = run(["ps", "-Ao", "pid=,pcpu=,rss=,comm="])
    return result


def unsafe(sample, initial_oom):
    if sample["oom_kill"] != initial_oom:
        return "new OOM event"
    if sample["vm_available_bytes"] < LIMITS["vm_available_min_bytes"]:
        return "VM available memory floor"
    if sample["postgres_effective_bytes"] > LIMITS["postgres_effective_max_bytes"]:
        return "PostgreSQL effective memory ceiling"
    if sample["disk_available_bytes"] < LIMITS["disk_available_min_bytes"]:
        return "host disk floor"
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-workload", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--runner", type=Path, required=True)
    parser.add_argument("--pool", type=int, choices=(4, 8, 30), required=True)
    parser.add_argument("--rate", type=int, choices=(5, 20), default=5)
    args = parser.parse_args()
    cfg = json.loads(args.source_workload.read_text())
    assert cfg["customers"] == 1000 and cfg["keys_each"] == 10
    assert Path(cfg["credentials"]).is_file()
    assert cfg["template"].startswith("oxsum_baseline_")
    assert "4e51a5831d_3" not in cfg["template"], "incident DB cannot be a template"
    root = args.output.resolve()
    root.mkdir(parents=True, exist_ok=False)
    (root / "resources").mkdir()
    identity = uuid.uuid4()
    cfg.update(output=str(root), binary=str(args.binary.resolve()), run_id=str(identity),
               database=f"oxsum_baseline_diag_{identity.hex[:12]}", duration_secs=200,
               warmup_secs=0, rate=args.rate, pool=args.pool, stream=False, direct=False, hot=False,
               lane="P0", pause_stage=None)
    # Reuse only the closed seed, never a failed/measured database.
    population = json.loads(sql("SELECT json_build_object('customers',(SELECT count(*) FROM oxsum.organizations),'keys',(SELECT count(*) FROM oxsum.api_keys),'wallet_schemas',(SELECT count(*) FROM pg_namespace WHERE nspname LIKE 'ledger_%'))", cfg["template"]))
    assert population == {"customers": 1000, "keys": 10000, "wallet_schemas": 1000}, population
    save(root / "workload.json", cfg)
    first = resources(root, cfg["database"])
    save(root / "preflight.json", {"limits": LIMITS, "resources": first, "population": population,
        "identity": "new local Docker 8-GiB setting; no Linux reference claim",
        "gateway_sha256": digest(args.binary), "runner_sha256": digest(args.runner),
        "serving_connections_max": args.pool, "observer_and_audit_pool_max": 4,
        "safety_connections_max": 1, "coverage": f"200 seconds at {args.rate}/s; deterministic round robin touches all 1000 wallets",
        "source_workload": str(args.source_workload.resolve()),
        "gateway_build_identity": json.loads((args.binary.parent / "identity.json").read_text()) if (args.binary.parent / "identity.json").exists() else None,
        "driver_sha256": digest(__file__),
        "host_hardware": run(["sysctl", "hw.ncpu", "hw.memsize", "machdep.cpu.brand_string"]),
        "database_version": sql("SELECT version()"),
        "database_settings": json.loads(sql("SELECT json_object_agg(name,setting) FROM pg_settings WHERE name IN ('shared_buffers','work_mem','max_connections','maintenance_work_mem')")),
        "database_image": run(["docker", "inspect", CONTAINER, "--format", "{{.Image}} {{.Config.Image}}"]),
        "driver_revision": run(["git", "rev-parse", "HEAD"]).strip()})
    reason = unsafe(first, first["oom_kill"])
    if reason:
        save(root / "safety-stop.json", {"reason": reason, "phase": "preflight"})
        raise SystemExit(reason)
    start = time.monotonic()
    with (root / "runner.log").open("x") as log, (root / "safety.ndjson").open("x") as trace:
        process = subprocess.Popen([str(args.runner.resolve()), "run", str(root / "workload.json")],
                                   stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
        failures = 0
        try:
            while process.poll() is None:
                elapsed = time.monotonic() - start
                try:
                    sample = resources(root, cfg["database"])
                    failures = 0
                    reason = unsafe(sample, first["oom_kill"])
                except Exception as error:
                    failures += 1
                    sample = {"observation_error": str(error)}
                    reason = "resource safety observation unavailable" if failures >= LIMITS["consecutive_observation_failures"] else None
                sample["elapsed_seconds"] = elapsed
                trace.write(json.dumps(sample) + "\n")
                trace.flush()
                if elapsed > LIMITS["wall_seconds"]:
                    reason = "finite wall-clock budget"
                if reason:
                    save(root / "safety-stop.json", {"reason": reason, "elapsed_seconds": elapsed})
                    break
                time.sleep(LIMITS["sample_seconds"])
        finally:
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGTERM)
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.wait(timeout=10)
    result = {"returncode": process.returncode, "elapsed_seconds": time.monotonic()-start,
              "safety_stop": reason, "database_retained": cfg["database"], "matrix_acceptance": False}
    server_log = root / "server.log"
    result["wallet_open_attempts"] = server_log.read_text().count("baseline wallet open attempt") if server_log.exists() else None
    result["wallet_open_count_available"] = bool(result["wallet_open_attempts"])
    for name in ("financial-oracle.json", "summary.json"):
        if (root / name).exists():
            result[name] = json.loads((root / name).read_text())
    plan = root / "measured-schedule.ndjson"
    if plan.exists():
        result["distinct_scheduled_customers"] = len({json.loads(line)["customer"] for line in plan.read_text().splitlines()})
    requests = root / "measured-requests.ndjson"
    if requests.exists():
        actual = [json.loads(line) for line in requests.read_text().splitlines()]
        result["distinct_completed_customers"] = len({row["customer"] for row in actual if row["outcome"] == "completed"})
    save(root / "diagnostic-result.json", result)
    print(json.dumps({k: v for k, v in result.items() if k not in {"financial-oracle.json", "summary.json"}}, indent=2))
    if reason or process.returncode:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
