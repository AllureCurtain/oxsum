#!/usr/bin/env python3
"""Freeze and resume the approved Cala structural/smoke/screening matrix.

Inputs are copied release artifacts with exact source/hash identities. Every case
uses a new retained database and create-only artifact files. Stop on any guard or
correctness failure; never silently change workloads, proofs or resource limits.
"""
import argparse
import datetime
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import uuid


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def save(path, data):
    with path.open('x') as target:
        json.dump(data, target, indent=2)
        target.write('\n')


def artifacts(path):
    identity = json.loads((path / 'identity.json').read_text())
    for name in ('oxsum', 'cala_integration'):
        if digest(path / name) != identity['artifacts'][name]['sha256']:
            raise ValueError(f'artifact changed: {path / name}')
    return {'directory': str(path), **identity}


def freeze(args):
    root = args.output.resolve()
    root.mkdir(parents=True, exist_ok=False)
    identities = {name: artifacts(getattr(args, name).resolve()) for name in ('candidate', 'control')}
    cases = []
    seeds = {}
    token = uuid.uuid4().hex[:8]

    def add(kind, engine, profile, surface='whole', hot=False):
        number = len(cases) + 1
        label = f'{number:02}-{kind}-{engine}-{profile}-{surface}' + ('-hot' if hot else '')
        output = root / label
        output.mkdir()
        (output / 'resources').mkdir()
        prefix = 'oxsum_cala_integration_' if engine == 'candidate' else 'oxsum_cala_control_'
        database = prefix + token + '_' + str(number)
        if kind == 'seed':
            seeds[engine, profile] = (database, str(output / 'credentials.json'))
        template, credentials = seeds[engine, profile]
        smoke = kind == 'smoke'
        cfg = dict(output=str(output), binary=str(Path(identities[engine]['directory']) / 'oxsum'),
                   credentials=credentials, database=database + '_run' if kind == 'seed' else database,
                   template=template, run_id=str(uuid.uuid4()), profile=profile, lane=kind,
                   customers=1000, keys_each=10, duration_secs=60 if smoke else 300,
                   warmup_secs=30 if smoke else 120, warmup_rate=5 if smoke else 10,
                   rate=5 if smoke else 20, ceiling=1024, pool=8,
                   stream=surface == 'sse', direct=False, hot=hot, mock_port=17881,
                   server_port=17882, pause_stage=None)
        save(output / 'workload.json', cfg)
        cases.append(dict(label=label, kind=kind, engine=engine, profile=profile,
                          surface=surface, hot=hot, output=str(output),
                          workload_sha256=digest(output / 'workload.json')))

    for profile in ('legacy', 'reported'):
        add('seed', 'candidate', profile)
    for profile in ('legacy', 'reported'):
        for surface in ('whole', 'sse'):
            add('smoke', 'candidate', profile, surface)
    for profile in ('legacy', 'reported'):
        add('seed', 'control', profile)
    for index, (surface, hot) in enumerate((('whole', False), ('sse', False), ('sse', True))):
        for profile in ('legacy', 'reported'):
            for engine in (('control', 'candidate') if index % 2 == 0 else ('candidate', 'control')):
                add('screening', engine, profile, surface, hot)
    guard = Path(__file__).with_name('cala-guard.py').resolve()
    manifest = dict(protocol='oxsum/cala-screening/v1', frozen_at=datetime.datetime.now(datetime.timezone.utc).isoformat(),
        source_baseline='59a878ed00555e78f76fa9a4061e4b1348971f28', identities=identities,
        runner=str(Path(__file__).resolve()), runner_sha256=digest(Path(__file__)),
        guard=str(guard), guard_sha256=digest(guard), container=args.container,
        policy=dict(seed=20261128, funding_minor=1000000000, input_tokens=128, output_tokens=64,
                    charge_minor=192, deadline_seconds=30, outstanding_ceiling=1024,
                    hold_timeout_seconds=1800, reported_evidence_window_seconds=900,
                    proof_work='every charge plus all customer records from opening funding and complete account/layer totals',
                    repetitions=1, scheduled_screening_seconds=5040,
                    pools='both app max8; candidate 2 persistent listeners and separate max4 jobs pool; observer max4'),
        thresholds=dict(p95_added_completion_overhead_us=100000, relative_nonregression=0.10,
                        absolute_nonregression_us=5000, exact_financial_proof=True,
                        unexplained_clean_repairs=0, equal_correct_success_counts=True),
        limitations=['Local macOS + Docker VM; not exact-SHA Linux image/release certification.',
                     'Single screening repetition cannot establish formal performance acceptance.',
                     'Observed total connections and resource placement are reported; engine listener requirements are not hidden.'],
        cases=cases)
    save(root / 'manifest.json', manifest)
    print(root / 'manifest.json', flush=True)


def run(args):
    root = args.output.resolve()
    manifest = json.loads((root / 'manifest.json').read_text())
    if digest(Path(__file__)) != manifest['runner_sha256'] or digest(Path(manifest['guard'])) != manifest['guard_sha256']:
        raise ValueError('frozen runner or guard differs')
    for identity in manifest['identities'].values():
        artifacts(Path(identity['directory']))
    env = os.environ.copy()
    if args.env_file:
        for line in args.env_file.read_text().splitlines():
            if line.startswith('DATABASE_URL='):
                env['BASELINE_DATABASE_URL'] = line.split('=', 1)[1].strip().strip('\"\'')
    for case in manifest['cases']:
        output = Path(case['output'])
        completed = output / 'case-result.json'
        if completed.exists():
            previous = json.loads(completed.read_text())
            if previous['status'] != 'completed':
                raise ValueError(f"retained failed/stopped case {case['label']}; new manifest required after diagnosis")
            continue
        if (output / 'guard-preflight.json').exists():
            raise ValueError(f"interrupted case {case['label']}; preserve it, diagnose, and freeze a new manifest")
        if digest(output / 'workload.json') != case['workload_sha256']:
            raise ValueError('frozen workload differs')
        artifact = Path(manifest['identities'][case['engine']]['directory']) / 'cala_integration'
        command = [sys.executable, manifest['guard'], '--output', str(output), '--container', manifest['container'],
                   '--wall-seconds', '3000', '--', str(artifact), 'seed' if case['kind'] == 'seed' else 'run',
                   str(output / 'workload.json')]
        print('START', case['label'], flush=True)
        start = datetime.datetime.now(datetime.timezone.utc).isoformat()
        result = subprocess.run(command, env=env)
        status = 'completed' if result.returncode == 0 else 'stopped' if result.returncode == 75 else 'failed'
        if status == 'completed' and case['kind'] != 'seed':
            summary = json.loads((output / 'summary.json').read_text())
            if not summary['valid_clean_path']:
                status = 'failed'
        save(completed, dict(status=status, exit=result.returncode, started_at=start,
                             finished_at=datetime.datetime.now(datetime.timezone.utc).isoformat()))
        print('FINISH', case['label'], status, flush=True)
        if status != 'completed':
            print('Stopped matrix; retained case and database. Later cases remain unexecuted.', flush=True)
            raise SystemExit(result.returncode or 1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='command', required=True)
    f = sub.add_parser('freeze')
    f.add_argument('--candidate', type=Path, required=True)
    f.add_argument('--control', type=Path, required=True)
    f.add_argument('--container', default='oxsum-postgres-1')
    f.add_argument('--output', type=Path, required=True)
    r = sub.add_parser('run')
    r.add_argument('--output', type=Path, required=True)
    r.add_argument('--env-file', type=Path)
    args = parser.parse_args()
    (freeze if args.command == 'freeze' else run)(args)


if __name__ == '__main__':
    main()
