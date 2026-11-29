#!/usr/bin/env python3
"""Summarize retained measurements without changing workloads or pass criteria."""
import argparse
from collections import Counter
import json
import math
from pathlib import Path
import re


def read(path):
    return json.loads(path.read_text())


def lines(path):
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text().splitlines() if line]


def distribution(values):
    ordered = sorted(values)
    return {label: ordered[min(len(ordered)-1, math.ceil(p*len(ordered))-1)] if ordered else None
            for label, p in [('p50', .5), ('p95', .95), ('p99', .99), ('max', 1)]}


def summarize(matrix):
    all_observations = lines(matrix / 'matched-observer.ndjson')
    results = []
    for result in read(matrix / 'results.json'):
        name = result['name']
        cfg = read(matrix / (name + '.json'))
        directory = matrix / name
        candidate = 'candidate' in name
        rows = lines(directory / ('requests.ndjson' if candidate else 'measured-requests.ndjson'))
        rows = [r for r in rows if r.get('phase') == 'measured']
        good = [r for r in rows if r.get('outcome') == 'completed']
        def latency(r):
            return r['latency_ms'] if candidate else (r['ended_us'] - r['submitted_us']) / 1000
        def first(r):
            return r['first_content_ms'] if candidate else (r['first_content_us'] - r['submitted_us']) / 1000
        def dispatch(r):
            return (r['submitted']-r['scheduled'])*1000 if candidate else (r['submitted_us']-r['scheduled_us'])/1000
        guard = lines(matrix / (name + '-guard') / 'resources.ndjson')
        observed = [r for r in all_observations if r['point'] == name and 'database' in r]
        waits = Counter()
        connections = []
        app_rss = []
        interference = []
        for row in guard:
            dbrows = [c for c in row.get('connections', []) if c['datname'] == cfg['database']]
            connections.append(sum(c['count'] for c in dbrows))
            for c in dbrows:
                if c.get('wait_event_type') in ['Lock', 'LWLock']:
                    waits[c['wait_event_type'] + '/' + c['wait_event']] += c['count']
            for process in row.get('competing', []):
                match = re.match(r'\s*\d+\s+[\d.]+\s+(\d+)\s+(.*)', process)
                if not match:
                    continue
                rss, command = match.groups()
                if command.endswith('/oxsum-cala-feasibility' if candidate else '/oxsum'):
                    app_rss.append(int(rss)*1024)
                if re.search(r'/(cargo|rustc|cargo-nextest)(?:\s|$)', command):
                    interference.append(row['elapsed_seconds'])
        queue_rows = [r['queues'] for r in observed if 'queues' in r]
        native = read(directory / 'summary.json') if (directory / 'summary.json').exists() else {}
        summary = {
            'name': name, 'status': result['status'], 'database': cfg['database'],
            'offered_rate': cfg['rate'], 'stream': cfg['stream'], 'hot': cfg['hot'],
            'scheduled': cfg['duration_secs'] * cfg['rate'], 'records': len(rows),
            'completed': len(good), 'outcomes': dict(Counter(r['outcome'] for r in rows)),
            'error_rate': 1-len(good)/(cfg['duration_secs']*cfg['rate']) if result['status']=='completed' else None,
            'partial_records_only': result['status']!='completed',
            'throughput_including_drain': native.get('throughput_with_drain', native.get('completed_per_second_including_drain')),
            'latency_ms': distribution([latency(r) for r in good]),
            'overhead_ms': distribution([latency(r)-(5000 if cfg['stream'] else 0) for r in good]),
            'first_content_ms': distribution([first(r) for r in good]),
            'quiet_latency_ms': distribution([latency(r) for r in good if not cfg['hot'] or r['customer'] != 0]),
            'dispatch_delay_ms': distribution([dispatch(r) for r in rows if ('submitted' if candidate else 'submitted_us') in r]),
            'slo_goodput_common': sum(latency(r)<(5100 if cfg['stream'] else 100) and (not cfg['stream'] or first(r)<300) for r in good)/cfg['duration_secs'],
            'oracle_passed': native.get('passed_oracle', native.get('oracle_passed')),
            'guard': read(matrix / (name + '-guard') / 'result.json') if (matrix / (name + '-guard') / 'result.json').exists() else None,
            'resources': {
                'guard_samples': len(guard), 'observation_errors': sum('error' in r for r in guard),
                'pg_effective_peak_bytes': max((r.get('postgres_effective_bytes', 0) for r in guard), default=None),
                'vm_available_min_bytes': min((r['vm_available_bytes'] for r in guard if 'vm_available_bytes' in r), default=None),
                'disk_free_min_bytes': min((r['disk_available_bytes'] for r in guard if 'disk_available_bytes' in r), default=None),
                'app_rss_peak_bytes': max(app_rss, default=None), 'connections_peak_including_observers': max(connections, default=None),
                'sampled_lock_waiters': dict(waits), 'external_build_elapsed_seconds': sorted(set(interference)),
                'observer_samples': len(observed),
                'database_first_observed_bytes': observed[0]['database']['bytes'] if observed else None,
                'database_last_observed_bytes': observed[-1]['database']['bytes'] if observed else None,
                'deadlocks_last_observed': observed[-1]['database']['stats']['deadlocks'] if observed else None,
                'outbox_pending_peak': max((q['outbox_pending'] for q in queue_rows), default=None),
                'nonterminal_peak': max((q['nonterminal'] for q in queue_rows), default=None),
                'last_queues': queue_rows[-1] if queue_rows else None,
                'pool_acquire_latency_us': 'not instrumented' if candidate else native.get('pool_acquire_us_whole_process'),
                'control_load_system_limited': native.get('load_system_limited'),
                'control_competing_work_samples': native.get('competing_work_samples'),
                'control_mock_schedule_deviation_us': native.get('mock_schedule_deviation_us'),
            },
        }
        results.append(summary)
    comparisons = []
    for i in range(1, 6):
        pair = [r for r in results if r['name'].startswith(f'{i:02}-')]
        if len(pair) != 2 or any(r['status'] != 'completed' for r in pair):
            comparisons.append({'point': i, 'status': 'incomplete'})
            continue
        candidate = next(r for r in pair if 'candidate' in r['name'])
        control = next(r for r in pair if 'control' in r['name'])
        gates = {}
        for p in ['p95', 'p99']:
            old, new = control['overhead_ms'][p], candidate['overhead_ms'][p]
            gates[p] = {'control_ms': old, 'candidate_ms': new,
                        'allowed_increase_ms': max(.1*old, 5),
                        'within_numerical_tolerance': new <= old + max(.1*old, 5)}
        comparisons.append({'point': i, 'numerical_checks': gates,
                            'candidate_p95_under_100ms': candidate['overhead_ms']['p95']<100,
                            'formal_adoption_gate': 'unverified: missing product/proof parity; one exploratory repetition'})
    return {'schema_version': 1, 'scope': 'Exploratory minimum vertical slice, not full oxsum performance parity',
            'completed_runs': sum(r['status']=='completed' for r in results),
            'stopped_or_failed_runs': sum(r['status']!='completed' for r in results),
            'unexecuted_runs': 10-len(results), 'expected_runs': 10, 'runs': results, 'comparisons': comparisons}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('matrix', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    with args.output.open('x') as output:
        json.dump(summarize(args.matrix), output, indent=2)
        output.write('\n')


if __name__ == '__main__':
    main()
