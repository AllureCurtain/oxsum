#!/usr/bin/env python3
"""Create a private quickstart environment without evaluating shell input."""

import base64
import os
from pathlib import Path
import re
import secrets
import stat
import sys
from urllib.parse import urlsplit


def initialize(directory, public_url, owner_email):
    destination = directory / ".env"
    if destination.is_symlink():
        raise ValueError("deploy/.env must not be a symlink")
    if destination.exists():
        if stat.S_IMODE(destination.stat().st_mode) != 0o600:
            raise ValueError("existing deploy/.env must have mode 0600")
        existing = dict(line.split("=", 1) for line in destination.read_text().splitlines()
                        if line and not line.startswith("#") and "=" in line)
        for key, requested in [("OXSUM_PUBLIC_URL", public_url.rstrip("/")),
                               ("OXSUM_OWNER_EMAIL", owner_email)]:
            if requested and existing.get(key) != requested:
                raise ValueError(f"deploy/.env already exists; edit {key} explicitly")
        return
    public_url = public_url or "http://localhost:3000"
    url = urlsplit(public_url)
    if url.port == 0:
        raise ValueError("--public-url must use a nonzero port")
    if (url.scheme not in ("http", "https") or not url.hostname or url.username
            or url.password or url.path not in ("", "/") or url.query or url.fragment
            or any(c.isspace() or c in "\"'$\\" for c in public_url)):
        raise ValueError("--public-url must be an http(s) origin")
    if url.scheme != "https" and url.hostname not in ("localhost", "127.0.0.1", "::1"):
        raise ValueError("a public deployment requires an https:// public URL")
    if not re.fullmatch(r"[A-Za-z0-9.!%+_@-]+", owner_email) or owner_email.count("@") != 1:
        raise ValueError("--owner-email must contain an email address without env metacharacters")
    values = {
        "POSTGRES_PASSWORD": secrets.token_hex(32),
        "OXSUM_RUNTIME_DB_PASSWORD": secrets.token_hex(32),
        "OXSUM_RUNTIME_DB_USER": "oxsum_runtime",
        "OXSUM_SECRET_KEY": base64.b64encode(secrets.token_bytes(32)).decode(),
        "OXSUM_HEAD_SIGNING_KEY": base64.b64encode(secrets.token_bytes(32)).decode(),
        "OXSUM_ADMIN_TOKEN": secrets.token_hex(32),
        "OXSUM_GATEWAY_CONFIG_PROCESSOR_TOKEN": secrets.token_hex(32),
        "OXSUM_PUBLIC_URL": public_url.rstrip("/"),
        "OXSUM_OWNER_EMAIL": owner_email,
        "OXSUM_SESSION_COOKIE_SECURE": str(url.scheme == "https").lower(),
        "OXSUM_AUTO_SETUP_LINK": "true",
    }
    values["OXSUM_RUNTIME_DATABASE_URL"] = (
        f"postgres://oxsum_runtime:{values['OXSUM_RUNTIME_DB_PASSWORD']}@postgres:5432/oxsum")
    text = (directory / "operator.env.example").read_text()
    for key, value in values.items():
        text = re.sub(rf"^(?:#\s*)?{re.escape(key)}=.*\n?", "", text, flags=re.MULTILINE)
        text += f"\n{key}={value}\n"
    fd = os.open(destination, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
    with os.fdopen(fd, "w") as output:
        output.write(text)


if __name__ == "__main__":
    try:
        initialize(Path(sys.argv[1]), sys.argv[2], sys.argv[3])
    except (ValueError, OSError) as error:
        sys.exit(str(error))
