"""The resource supervisor must refuse unhealthy or unobservable PostgreSQL."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('guard', Path(__file__).with_name('cala-guard.py'))
guard = importlib.util.module_from_spec(spec)
spec.loader.exec_module(guard)


class Readiness(unittest.TestCase):
    def test_unhealthy_container_refuses_before_database_query(self):
        for state in ({'Running': False}, {'Running': True, 'Health': {'Status': 'unhealthy'}}):
            with patch.object(guard, 'capture', return_value=json.dumps(state)) as capture:
                with self.assertRaisesRegex(RuntimeError, 'not healthy'):
                    guard.readiness('fixture')
                self.assertEqual(capture.call_count, 1)

    def test_health_alone_does_not_replace_database_readiness(self):
        healthy = json.dumps({'Running': True, 'Health': {'Status': 'healthy'}})
        with patch.object(guard, 'capture', side_effect=[healthy, '0']):
            with self.assertRaisesRegex(RuntimeError, 'TCP readiness'):
                guard.readiness('fixture')
        with patch.object(guard, 'capture', side_effect=[healthy, '1\n']):
            self.assertEqual(guard.readiness('fixture')['result'], '1')

    def test_unavailable_preflight_records_stop_without_spawning_work(self):
        with tempfile.TemporaryDirectory() as folder:
            args = ['guard', '--output', folder, '--container', 'fixture', '--wall-seconds', '30', '--', 'never-run']
            with patch('sys.argv', args), patch.object(guard, 'readiness', side_effect=RuntimeError('offline')), patch.object(guard.subprocess, 'Popen') as spawn:
                with self.assertRaises(SystemExit) as result:
                    guard.main()
                self.assertEqual(result.exception.code, 75)
                spawn.assert_not_called()
                record = json.loads((Path(folder) / 'guard-result.json').read_text())
                self.assertTrue(record['stopped'])
                self.assertIsNone(record['exit'])


    def test_unobservable_resources_refuse_even_after_database_readiness(self):
        with tempfile.TemporaryDirectory() as folder:
            args = ['guard', '--output', folder, '--container', 'fixture', '--wall-seconds', '30', '--', 'never-run']
            with patch('sys.argv', args), patch.object(guard, 'readiness', return_value={'container_health': 'healthy'}), patch.object(guard, 'resources', side_effect=KeyError('MemAvailable')), patch.object(guard.subprocess, 'Popen') as spawn:
                with self.assertRaises(SystemExit) as result:
                    guard.main()
                self.assertEqual(result.exception.code, 75)
                spawn.assert_not_called()
                record = json.loads((Path(folder) / 'safety-stop.json').read_text())
                self.assertEqual(record['phase'], 'preflight')
                self.assertIn('MemAvailable', record['reason'])


if __name__ == '__main__':
    unittest.main()
