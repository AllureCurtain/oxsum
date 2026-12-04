#!/usr/bin/env python3
"""Install the pinned relay or run its real-process billing conformance suite."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import stat
import subprocess
import tempfile
import urllib.request

ROOT = Path(__file__).resolve().parent.parent
PIN = json.loads((ROOT / "examples/agentgateway/version.json").read_text())
FILTER = "(test(/^operations::agentgateway::/) or test(=chat_relay::combined_operator_to_bill_cross_protocol_conformance))"
RIG_TEST = "test(=operations::agentgateway::processor::rig_client_through_external_processor)"


def platform_key():
    machine = {"aarch64": "arm64", "arm64": "arm64", "x86_64": "amd64"}.get(platform.machine())
    key = f"{platform.system().lower()}-{machine}"
    if key not in PIN["sha256"]:
        raise SystemExit(f"Unsupported Agentgateway platform: {key}")
    return key


def verify(path, key):
    with path.open("rb") as source:
        digest = hashlib.file_digest(source, "sha256").hexdigest()
    if digest != PIN["sha256"][key]:
        raise SystemExit(f"Agentgateway SHA256 mismatch: {path}")


def binary_path(destination, key=None):
    key = key or platform_key()
    destination = destination.expanduser().resolve()
    if not destination.exists():
        destination.parent.mkdir(parents=True, exist_ok=True)
        url = (f"https://github.com/{PIN['repository']}/releases/download/"
               f"{PIN['version']}/agentgateway-{key}")
        # Download to a private file and verify before publishing or executing it.
        with tempfile.TemporaryDirectory(dir=destination.parent) as scratch:
            downloaded = Path(scratch) / "agentgateway"
            with urllib.request.urlopen(url, timeout=60) as response, downloaded.open("wb") as output:
                shutil.copyfileobj(response, output)
            verify(downloaded, key)
            downloaded.chmod(0o755)
            downloaded.replace(destination)
    verify(destination, key)
    destination.chmod(destination.stat().st_mode | stat.S_IXUSR)
    return destination


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["install", "test", "test-config"])
    parser.add_argument("--binary", type=Path, help="existing pinned binary or installation path")
    parser.add_argument("--archive", type=Path, help="prebuilt nextest archive for CI")
    parser.add_argument("--rig-binary", type=Path, help="also exercise the built Rig client through the proxy")
    parser.add_argument("--platform", choices=sorted(PIN["sha256"]), help="install for a container or another supported platform")
    args = parser.parse_args()
    if args.platform and args.command != "install":
        parser.error("--platform is only supported for install")
    # Git's common directory points to the main repository even from a worktree.
    common = Path(subprocess.check_output(
        ["git", "rev-parse", "--path-format=absolute", "--git-common-dir"],
        cwd=ROOT, text=True).strip()).parent
    filename = f"agentgateway-{args.platform}" if args.platform else "agentgateway"
    destination = args.binary or common / ".worktrees" / "agentgateway-tools" / filename
    if args.command in ("test", "test-config") and not os.environ.get("DATABASE_URL"):
        parser.error("test requires an explicit DATABASE_URL for the scratch database cluster")
    binary = binary_path(destination, args.platform)
    print(f"Verified Agentgateway {PIN['version']}: {binary}", flush=True)
    if args.command == "install":
        return
    env = os.environ.copy()
    env["OXSUM_AGENTGATEWAY_BIN"] = str(binary)
    selection = "test(/^gateway_config::/)" if args.command == "test-config" else FILTER
    if args.rig_binary:
        rig = args.rig_binary.resolve()
        if not rig.is_file() or not os.access(rig, os.X_OK):
            parser.error("--rig-binary requires an executable Rig example")
        env["OXSUM_RIG_BIN"] = str(rig)
    else:
        selection += f" and not {RIG_TEST}"
    command = ["cargo", "nextest", "run"]
    if args.archive:
        command += ["--archive-file", str(args.archive.resolve())]
    else:
        command += ["--locked", "-p", "oxsum-server"]
        if args.command != "test-config":
            command += ["--test", "server"]
    command += ["--run-ignored", "all" if args.command == "test-config" else "only", "--test-threads", "1", "-E", selection]
    if args.command == "test-config":
        command += ["--success-output", "immediate"]
    subprocess.run(command, cwd=ROOT, env=env, check=True)


if __name__ == "__main__":
    main()
