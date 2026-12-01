#!/usr/bin/env python3
"""Summarize retained frozen Cala screening evidence without changing any run."""
import argparse
from collections import defaultdict
import json
from pathlib import Path


def read(path):
    return json.loads(path.read_text())


def lines(path):
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


def family(row):
    name, schema = row['name'], row['schema']
    if schema.startswith('ledger_'):
        return 'control_engine'
    if 'outbox' in name or name.startswith(('job', 'cala_inbox', 'cala_subscription', 'cala_joinable', 'cala_retired')):
        return 'jobs_outbox'
    if 'velocity' in name:
        return 'velocity'
    if 'balance' in name:
        return 'balances'
    if name.startswith('financial_evidence') or name == 'financial_period_seals':
        return 'evidence'
    if name.startswith('cala_'):
        return 'engine_entries_events_accounts'
    if name.startswith('accounting_'):
        return 'effect_bindings'
    return 'application'


def storage(root):
    a, b = root / 'storage-measurement-start.json', root / 'storage-measurement-end.json'
    if not a.exists() or not b.exists():
        return None
    a, b = read(a), read(b)
    accepted = b['state']['accepted_operations'] - a['state']['accepted_operations']
    totals = defaultdict(lambda: dict(total_bytes=0, heap_bytes=0, inserts=0, updates=0, deletes=0))
    for sign, snapshot in [(-1, a), (1, b)]:
        for row in snapshot['relations']:
            for key in totals[family(row)]:
                totals[family(row)][key] += sign * (row.get(key) or 0)
    for values in totals.values():
        values['bytes_per_accepted_operation'] = values['total_bytes'] / accepted if accepted else None
    return dict(accepted_operations=accepted, families=dict(totals),
                database_growth_bytes=b['state']['database_bytes']-a['state']['database_bytes'],
                wal_upper_bound_bytes=b['state']['wal_bytes']-a['state']['wal_bytes'],
                rows_scope='statistics deltas; authoritative rows/history are never truncated')


def resources(root):
    samples = lines(root / 'guard-samples.ndjson')
    good = [s for s in samples if 'vm_available_bytes' in s]
    internal = lines(root / 'resources/samples.ndjson')
    connections = [sum(w['count'] for w in s.get('waits', [])) for s in internal if 'waits' in s]
    return dict(samples=len(samples),
                missed_max=max((s.get('missed_samples', 0) for s in samples), default=0),
                vm_available_min_bytes=min((s['vm_available_bytes'] for s in good), default=None),
                postgres_effective_max_bytes=max((s['postgres_effective_bytes'] for s in good), default=None),
                disk_available_min_bytes=min((s['disk_available_bytes'] for s in good), default=None),
                total_connections_max=max(connections, default=None),
                detailed_process_cpu_rss_locks_jobs='resources/samples.ndjson')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('root', type=Path)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    manifest = read(args.root / 'manifest.json')
    cases, indexed = [], {}
    for cfg in manifest['cases']:
        root = Path(cfg['output'])
        result = read(root / 'case-result.json') if (root / 'case-result.json').exists() else {'status': 'unexecuted'}
        row = dict(label=cfg['label'], kind=cfg['kind'], engine=cfg['engine'], profile=cfg['profile'],
                   surface=cfg['surface'], hot=cfg['hot'], output=str(root), result=result, resources=resources(root))
        for key in ('selected_order', 'reused_from', 'reused_manifest_sha256', 'reuse_reason'):
            if key in cfg:
                row[key] = cfg[key]
        if (root / 'safety-stop.json').exists():
            row['stop'] = read(root / 'safety-stop.json')
        if (root / 'summary.json').exists():
            summary = read(root / 'summary.json')
            row['summary'] = summary
            offered = summary['client']['offered']
            completed = summary['client']['outcomes'].get('completed', 0)
            row['errors_in_denominator'] = dict(offered=offered, completed=completed, failed_or_dropped=offered-completed)
            row['overhead_p95_below_100ms'] = summary['per_request_overhead_upper_bound_us']['p95'] < 100000
            row['storage'] = storage(root)
            indexed[cfg['kind'], cfg['engine'], cfg['profile'], cfg['surface'], cfg['hot']] = row
        elif cfg['kind'] == 'seed':
            row['structure'] = {str(n): read(root / f'structure-{n}.json') for n in (10,100,1000) if (root / f'structure-{n}.json').exists()}
        cases.append(row)
    pairs = []
    for surface, hot in [('whole', False), ('sse', False), ('sse', True)]:
        for profile in ('legacy', 'reported'):
            pair = dict(profile=profile, surface=surface, hot=hot, status='incomplete')
            a = indexed.get(('screening', 'control', profile, surface, hot))
            b = indexed.get(('screening', 'candidate', profile, surface, hot))
            if a and b:
                checks = {}
                for metric in ('first_content_us', 'completion_us', 'schedule_content_us', 'schedule_completion_us'):
                    for percentile in ('p95','p99'):
                        old, new = a['summary']['client'][metric][percentile], b['summary']['client'][metric][percentile]
                        checks[f'{metric}_{percentile}'] = dict(control=old,candidate=new,allowed=max(old*.10,5000),passed=new-old<=max(old*.10,5000))
                correct = all(r['result']['status']=='completed' and r['summary']['valid_clean_path'] for r in (a,b))
                equal = a['errors_in_denominator'] == b['errors_in_denominator']
                noisy = any(r['summary']['load_system_limited'] for r in (a,b))
                passes = correct and equal and b['overhead_p95_below_100ms'] and all(v['passed'] for v in checks.values())
                pair.update(status='regression_or_failure' if not correct or not equal else
                            'inconclusive' if noisy else 'within_thresholds' if passes else 'regression_or_failure',
                            correct=correct,equal_outcomes=equal,load_system_limited=noisy,
                            candidate_overhead_p95_below_100ms=b['overhead_p95_below_100ms'],checks=checks)
            pairs.append(pair)
    output = dict(manifest=str(args.root/'manifest.json'), identities=manifest['identities'], cases=cases, comparisons=pairs,
                  scope='One approved screening repetition; no formal repeated performance, capacity or release certification.')
    with args.output.open('x') as target:
        json.dump(output,target,indent=2);target.write('\n')
    print(json.dumps({'statuses': {s:sum(c['result']['status']==s for c in cases) for s in ('completed','stopped','failed','unexecuted')},'comparisons':pairs},indent=2))


if __name__ == '__main__':
    main()
