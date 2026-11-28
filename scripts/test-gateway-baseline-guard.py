#!/usr/bin/env python3
"""Check resource-stop behavior with owned child processes and synthetic samples."""
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock


def module(name, file):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(file))
    value = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(value)
    return value


guard = module('guard', 'gateway-baseline-guard.py')
monitor = module('monitor', 'gateway-diagnostic.py')


class GuardTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.safe = {'oom_kill': 0, 'vm_available_bytes': 5 * monitor.GIB,
                     'postgres_effective_bytes': 2 * monitor.GIB,
                     'disk_available_bytes': 16 * monitor.GIB}
        self.observer = SimpleNamespace(
            resources=Mock(return_value=self.safe.copy()), unsafe=monitor.unsafe,
            save=monitor.save, LIMITS={**monitor.LIMITS, 'sample_seconds': 0.01})

    def process(self, script='import time; time.sleep(60)'):
        child = subprocess.Popen([sys.executable, '-c', script], start_new_session=True)
        def cleanup():
            if child.poll() is None:
                guard.signal_group(child.pid, guard.signal.SIGKILL)
            child.wait(timeout=5)
        self.addCleanup(cleanup)
        return child

    def supervise(self, child, limit=5):
        return guard.supervise(child, self.root, self.observer, self.safe, limit, 1)

    def test_unsafe_sample_stops_only_owned_process(self):
        unrelated = self.process()
        child = self.process()
        self.observer.resources.return_value = {**self.safe, 'oom_kill': 1}
        reason, _, _ = self.supervise(child)
        self.assertEqual(reason, 'new OOM event')
        self.assertLess(child.returncode, 0)
        self.assertIsNone(unrelated.poll())
        self.assertEqual(json.loads((self.root / 'guard-stop.json').read_text())['reason'], reason)

    def test_repeated_missing_observations_fail_closed(self):
        child = self.process()
        self.observer.resources.side_effect = RuntimeError('database unavailable')
        reason, _, _ = self.supervise(child)
        self.assertEqual(reason, 'resource safety observation unavailable')
        self.assertEqual(self.observer.resources.call_count, 2)
        self.assertLess(child.returncode, 0)

    def test_one_missing_observation_recovers(self):
        child = self.process('import time; time.sleep(0.15)')
        self.observer.resources.side_effect = [RuntimeError('transient')] + [self.safe.copy() for _ in range(100)]
        reason, _, _ = self.supervise(child)
        self.assertIsNone(reason)
        self.assertEqual(child.returncode, 0)
        self.assertFalse((self.root / 'guard-stop.json').exists())

    def test_finite_budget_stops_stalled_run(self):
        reason, _, _ = self.supervise(self.process(), 0.03)
        self.assertEqual(reason, 'finite wall-clock budget')

    def test_child_failure_is_preserved(self):
        child = self.process('raise SystemExit(7)')
        reason, _, _ = self.supervise(child)
        self.assertIsNone(reason)
        self.assertEqual(child.returncode, 7)

    def test_each_resource_limit_is_enforced(self):
        cases = [('vm_available_bytes', 0, 'VM available memory floor'),
                 ('disk_available_bytes', 0, 'host disk floor'),
                 ('postgres_effective_bytes', 7 * monitor.GIB, 'PostgreSQL effective memory ceiling')]
        for key, value, expected in cases:
            with self.subTest(key=key):
                self.assertEqual(monitor.unsafe({**self.safe, key: value}, 0), expected)


if __name__ == '__main__':
    unittest.main()
