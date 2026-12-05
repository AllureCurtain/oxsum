"""Quickstart secret persistence and input-boundary tests."""

import base64
import importlib.util
from pathlib import Path
import stat
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location("quickstart_env", Path(__file__).with_name("quickstart-env.py"))
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class QuickstartEnvironment(unittest.TestCase):
    def fixture(self, directory):
        root = Path(directory)
        (root / "operator.env.example").write_text("POSTGRES_PASSWORD=placeholder\n# OXSUM_SECRET_KEY=\n")
        return root

    def test_private_random_secrets_are_reused_without_rotation(self):
        with tempfile.TemporaryDirectory() as directory:
            root = self.fixture(directory)
            MODULE.initialize(root, "https://wallet.example.com", "owner@example.com")
            path = root / ".env"
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
            original = path.read_bytes()
            values = dict(line.split("=", 1) for line in original.decode().splitlines() if line and not line.startswith("#"))
            self.assertEqual(len(base64.b64decode(values["OXSUM_SECRET_KEY"])), 32)
            self.assertEqual(len(base64.b64decode(values["OXSUM_HEAD_SIGNING_KEY"])), 32)
            self.assertEqual(len(values["OXSUM_ADMIN_TOKEN"]), 64)
            self.assertEqual(values["OXSUM_SESSION_COOKIE_SECURE"], "true")
            self.assertNotEqual(values["POSTGRES_PASSWORD"], values["OXSUM_RUNTIME_DB_PASSWORD"])
            MODULE.initialize(root, "https://wallet.example.com", "owner@example.com")
            self.assertEqual(path.read_bytes(), original)
            with self.assertRaises(ValueError):
                MODULE.initialize(root, "https://other.example.com", "")
            self.assertEqual(path.read_bytes(), original)

    def test_rejects_env_injection_insecure_remote_url_and_symlink(self):
        for public_url, email in [
            ("https://wallet.example.com", "owner@example.com\nOXSUM_DEMO_SEED=true"),
            ("https://wallet.example.com/$SECRET", "owner@example.com"),
            ("https://$HOST.example.com", "owner@example.com"),
            ("http://wallet.example.com", "owner@example.com"),
            ("https://owner:password@wallet.example.com", "owner@example.com"),
        ]:
            with tempfile.TemporaryDirectory() as directory:
                root = self.fixture(directory)
                with self.assertRaises(ValueError):
                    MODULE.initialize(root, public_url, email)
                self.assertFalse((root / ".env").exists())
        with tempfile.TemporaryDirectory() as directory:
            root = self.fixture(directory)
            (root / ".env").symlink_to(root / "operator.env.example")
            with self.assertRaises(ValueError):
                MODULE.initialize(root, "", "owner@example.com")


if __name__ == "__main__":
    unittest.main()
