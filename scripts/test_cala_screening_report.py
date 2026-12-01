"""A failed financial/window result must not be hidden by measurement noise."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


class ComparisonStatus(unittest.TestCase):
    def report(self, *, noisy=False, candidate_clean=True, candidate_completed=6):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            cases = []
            for engine in ('control', 'candidate'):
                output = root / engine
                output.mkdir()
                candidate = engine == 'candidate'
                clean = candidate_clean if candidate else True
                completed = candidate_completed if candidate else 6
                summary = {
                    'valid_clean_path': clean,
                    'oracle_passed': clean,
                    'load_system_limited': noisy,
                    'per_request_overhead_upper_bound_us': {'p95': 1000},
                    'client': {
                        'offered': 6,
                        'outcomes': {'completed': completed},
                        **{name: {'p95': 1000, 'p99': 2000} for name in (
                            'first_content_us', 'completion_us',
                            'schedule_content_us', 'schedule_completion_us')},
                    },
                }
                (output / 'summary.json').write_text(json.dumps(summary))
                (output / 'case-result.json').write_text(json.dumps({
                    'status': 'completed' if clean else 'failed',
                }))
                cases.append(dict(label=engine, kind='screening', engine=engine,
                                  profile='legacy', surface='sse', hot=True,
                                  output=str(output)))
            (root / 'manifest.json').write_text(json.dumps({
                'identities': {}, 'cases': cases,
            }))
            subprocess.run([sys.executable, str(Path(__file__).with_name('cala-screening-report.py')),
                            str(root), '--output', str(root / 'report.json')],
                           check=True, capture_output=True, text=True)
            comparisons = json.loads((root / 'report.json').read_text())['comparisons']
            return next(row for row in comparisons
                        if row['profile'] == 'legacy' and row['surface'] == 'sse' and row['hot'])

    def test_clean_comparable_window_passes(self):
        self.assertEqual(self.report()['status'], 'within_thresholds')

    def test_noise_makes_a_correct_window_inconclusive(self):
        self.assertEqual(self.report(noisy=True)['status'], 'inconclusive')

    def test_noise_cannot_hide_a_failed_financial_oracle(self):
        row = self.report(noisy=True, candidate_clean=False)
        self.assertEqual(row['status'], 'regression_or_failure')
        self.assertFalse(row['correct'])

    def test_noise_cannot_hide_unequal_successes(self):
        row = self.report(noisy=True, candidate_completed=5)
        self.assertEqual(row['status'], 'regression_or_failure')
        self.assertFalse(row['equal_outcomes'])


if __name__ == '__main__':
    unittest.main()
