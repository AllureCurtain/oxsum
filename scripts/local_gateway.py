"""Pinned loopback Agentgateway lifecycle for isolated examples and the demo."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import time
import urllib.request

import agentgateway


def configure(work: Path, repository: Path) -> dict[str, str]:
    """Create private processor settings; never inherit a deployment gateway."""
    common = Path(subprocess.check_output(
        ["git", "rev-parse", "--path-format=absolute", "--git-common-dir"],
        cwd=repository, text=True).strip()).parent
    binary = agentgateway.binary_path(common / ".worktrees/agentgateway-tools/agentgateway")
    directory = work / "gateway"
    directory.mkdir(mode=0o700)
    sockets = []
    try:
        for _ in range(4):
            sock = socket.socket()
            sock.bind(("127.0.0.1", 0))
            sockets.append(sock)
        addresses = [f"127.0.0.1:{sock.getsockname()[1]}" for sock in sockets]
    finally:
        for sock in sockets:
            sock.close()
    return {
        "OXSUM_GATEWAY_CONFIG_BIN": str(binary),
        "OXSUM_GATEWAY_CONFIG_FILE": str(directory / "config.json"),
        "OXSUM_GATEWAY_CONFIG_LISTENER": addresses[0],
        "OXSUM_GATEWAY_CONFIG_INTERNAL_ADDR": addresses[1],
        "OXSUM_GATEWAY_CONFIG_PROCESSOR_ADDR": addresses[2],
        "OXSUM_GATEWAY_STATS_ADDR": addresses[3],
        "OXSUM_GATEWAY_CONFIG_PROCESSOR_TOKEN": secrets.token_hex(32),
        "OXSUM_GATEWAY_PUBLIC_URL": "http://" + addresses[0],
    }


@contextmanager
def serving(env: dict[str, str], work: Path, log: Path):
    """Run the real proxy after oxsum publishes config; always drain our child."""
    config = Path(env["OXSUM_GATEWAY_CONFIG_FILE"])
    deadline = time.monotonic() + 30
    while not config.is_file():
        if time.monotonic() >= deadline:
            raise RuntimeError("Private gateway configuration was not published")
        time.sleep(.1)
    process = None
    try:
        with log.open("a") as output:
            os.chmod(log, 0o600)
            process = subprocess.Popen([env["OXSUM_GATEWAY_CONFIG_BIN"], "-f", str(config)],
                cwd=work, env=env, stdout=output, stderr=output)
        host, port = env["OXSUM_GATEWAY_CONFIG_LISTENER"].rsplit(":", 1)
        deadline = time.monotonic() + 30
        while True:
            if process.poll() is not None:
                raise RuntimeError("Local gateway exited; inspect private gateway log")
            try:
                with socket.create_connection((host, int(port)), timeout=.2):
                    break
            except OSError:
                if time.monotonic() >= deadline:
                    raise RuntimeError("Local gateway listener did not become ready")
                time.sleep(.1)
        yield env["OXSUM_GATEWAY_PUBLIC_URL"]
    finally:
        if process is not None and process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=15)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)


def wait_for_model(env: dict[str, str], model: str) -> None:
    """Wait for the proxy model catalog without sending a billable request."""
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    url = "http://" + env["OXSUM_GATEWAY_CONFIG_INTERNAL_ADDR"] + "/v1/models"
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        try:
            with opener.open(url, timeout=2) as response:
                loaded = json.load(response)
            if any(row.get("id") == model for row in loaded.get("data", [])):
                return
        except (OSError, ValueError):
            pass
        time.sleep(.1)
    raise RuntimeError("Local gateway did not load the published model")
