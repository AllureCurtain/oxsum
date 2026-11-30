#!/usr/bin/env python3
"""Guard one explicitly configured local Cala rehearsal; retain every artifact."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import time

GIB = 1024 ** 3
LIMITS = {"sample_seconds": 3, "vm_available_min_bytes": int(1.5 * GIB),
          "postgres_effective_max_bytes": int(5.8 * GIB),
          "disk_available_min_bytes": 8 * GIB, "missed_samples_max": 1}


def capture(command):
    return subprocess.run(command, check=True, capture_output=True, text=True,
                          timeout=2.5).stdout


def save(path, value):
    with path.open("x") as target:
        json.dump(value, target, indent=2)
        target.write("\n")


def resources(root, container):
    raw = capture(["docker", "exec", container, "cat", "/proc/meminfo",
                   "/sys/fs/cgroup/memory.current", "/sys/fs/cgroup/memory.stat",
                   "/sys/fs/cgroup/memory.events"])
    values = {}
    for line in raw.splitlines():
        parts = line.split()
        if len(parts) == 1 and parts[0].isdigit():
            values["memory_current"] = int(parts[0])
        elif len(parts) >= 2:
            values[parts[0].rstrip(":")] = int(parts[1]) * (
                1024 if len(parts) == 3 and parts[2] == "kB" else 1)
    return {"vm_available_bytes": values["MemAvailable"],
            "vm_total_bytes": values["MemTotal"],
            "postgres_current_bytes": values["memory_current"],
            "postgres_effective_bytes": values["memory_current"] - values["inactive_file"],
            "oom": values["oom"], "oom_kill": values["oom_kill"],
            "disk_available_bytes": shutil.disk_usage(root).free, "memory_raw": raw}


def readiness(container):
    """Require Docker's health gate and a real TCP database session before writes."""
    state = json.loads(capture(["docker", "inspect", container, "--format", "{{json .State}} "]))
    if not state.get("Running") or state.get("Health", {}).get("Status") != "healthy":
        raise RuntimeError("existing PostgreSQL container is not healthy")
    answer = capture(["docker", "exec", container, "psql", "-X", "-h", "127.0.0.1",
                      "-U", "postgres", "-d", "postgres", "-At", "-v", "ON_ERROR_STOP=1",
                      "-c", "SELECT 1"]).strip()
    if answer != "1":
        raise RuntimeError("PostgreSQL TCP readiness query failed")
    return {"container_health": "healthy", "tcp_query": "SELECT 1", "result": answer}


def unsafe(sample, initial):
    if any(sample[key] != initial[key] for key in ("oom", "oom_kill")):
        return "new OOM event"
    if sample["vm_available_bytes"] < LIMITS["vm_available_min_bytes"]:
        return "VM available memory floor"
    if sample["postgres_effective_bytes"] >= LIMITS["postgres_effective_max_bytes"]:
        return "PostgreSQL effective memory ceiling"
    if sample["disk_available_bytes"] < LIMITS["disk_available_min_bytes"]:
        return "host disk floor"
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--container", required=True)
    parser.add_argument("--wall-seconds", type=int, required=True)
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    if not command or args.wall_seconds <= 0:
        parser.error("a finite wall bound and command are required")
    root = args.output.resolve()
    root.mkdir(parents=True, exist_ok=True)
    try:
        ready = readiness(args.container)
        initial = resources(root, args.container)
    except Exception as error:
        # Keep a machine-readable stopped result even when Docker/PG is absent.
        reason = f"preflight readiness/resource observation failed: {type(error).__name__}: {error}"
        save(root / "guard-preflight.json", {"limits": LIMITS, "container": args.container,
             "command": command, "wall_seconds": args.wall_seconds, "error": reason})
        save(root / "safety-stop.json", {"reason": reason, "phase": "preflight"})
        save(root / "guard-result.json", {"exit": None, "stopped": True,
             "reason": reason, "missed_samples": 0, "elapsed_seconds": 0})
        raise SystemExit(75)
    save(root / "guard-preflight.json", {"limits": LIMITS, "resources": initial,
         "container": args.container, "readiness": ready, "command": command, "wall_seconds": args.wall_seconds,
         "supervisor_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
         "placement": "macOS gateway/generator; PostgreSQL in local Docker VM"})
    reason = unsafe(initial, initial)
    if reason:
        save(root / "safety-stop.json", {"reason": reason, "phase": "preflight"})
        raise SystemExit(75)
    start = time.monotonic()
    missed = 0
    with (root / "guard-command.log").open("x") as log, (root / "guard-samples.ndjson").open("x") as trace:
        process = subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT,
                                   start_new_session=True)
        try:
            next_sample = start
            while process.poll() is None:
                sampled_at = time.monotonic()
                try:
                    sample = resources(root, args.container)
                    reason = unsafe(sample, initial)
                except Exception as error:
                    missed += 1
                    sample = {"observation_error": str(error)}
                elapsed = time.monotonic() - start
                if sampled_at - next_sample > LIMITS["sample_seconds"]:
                    missed += 1
                if missed > LIMITS["missed_samples_max"]:
                    reason = "resource observation unavailable or late more than once"
                if elapsed > args.wall_seconds:
                    reason = "finite wall-clock budget"
                sample.update(elapsed_seconds=elapsed, missed_samples=missed)
                trace.write(json.dumps(sample) + "\n")
                trace.flush()
                if reason:
                    save(root / "safety-stop.json", {"reason": reason, "elapsed_seconds": elapsed})
                    break
                next_sample += LIMITS["sample_seconds"]
                time.sleep(max(0, next_sample - time.monotonic()))
        finally:
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGTERM)
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.wait()
        save(root / "guard-result.json", {"exit": process.returncode,
             "stopped": bool(reason), "reason": reason, "missed_samples": missed,
             "elapsed_seconds": time.monotonic() - start})
    raise SystemExit(75 if reason else process.returncode)


if __name__ == "__main__":
    main()
