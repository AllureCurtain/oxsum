#!/usr/bin/env python3
"""Run a frozen baseline lane with an external fail-closed resource guard."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time


def module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


def signal_group(pid, sig):
    """Signal only a child session created by this guard; tolerate exit races."""
    try:
        os.killpg(pid, sig)
    except ProcessLookupError:
        pass


def supervise(process, root, guard, first, point_limit, points):
    """Retain observations and terminate this run on unsafe or unseen resources."""
    start = phase_start = time.monotonic()
    current = None
    failures = 0
    reason = None
    with (root / 'guard-safety.ndjson').open('x') as trace:
        try:
            while process.poll() is None:
                elapsed = time.monotonic() - start
                point_paths = sorted(root.glob('[0-9][0-9]-*/workload.json'))
                point = point_paths[-1].parent.name if point_paths else None
                if point != current:
                    current, phase_start = point, time.monotonic()
                try:
                    sample = guard.resources(root, 'postgres')
                    failures = 0
                    reason = guard.unsafe(sample, first['oom_kill'])
                except Exception as error:
                    failures += 1
                    sample = {'observation_error': str(error)}
                    reason = 'resource safety observation unavailable' if failures >= guard.LIMITS['consecutive_observation_failures'] else None
                if elapsed > point_limit * points or time.monotonic() - phase_start > point_limit:
                    reason = 'finite wall-clock budget'
                sample.update(elapsed_seconds=elapsed, point=current)
                trace.write(json.dumps(sample) + '\n')
                trace.flush()
                if reason:
                    guard.save(root / 'guard-stop.json', {'reason': reason, 'point': current,
                                                         'elapsed_seconds': elapsed})
                    break
                time.sleep(guard.LIMITS['sample_seconds'])
        finally:
            if process.poll() is None:
                signal_group(process.pid, signal.SIGTERM)
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    signal_group(process.pid, signal.SIGKILL)
                    process.wait(timeout=10)
    return reason, current, time.monotonic() - start


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--worktree', type=Path, required=True)
    parser.add_argument('--artifacts', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--mode', choices=('matrix', 'c1', 'h0', 'faults'), required=True)
    parser.add_argument('--worker', action='store_true', help=argparse.SUPPRESS)
    args = parser.parse_args()
    source = args.worktree.resolve()
    artifacts = args.artifacts.resolve()
    root = args.output.resolve()
    guard = module('diagnostic', Path(__file__).with_name('gateway-diagnostic.py'))
    driver = module('baseline', source / 'scripts/gateway-baseline.py')
    identity = json.loads((artifacts / 'identity.json').read_text())
    revision = subprocess.check_output(['git', '-C', str(source), 'rev-parse', 'HEAD'], text=True).strip()
    if revision != identity['source']:
        raise ValueError('worktree revision differs from frozen artifact source')
    if subprocess.check_output(['git', '-C', str(source), 'status', '--porcelain'], text=True).strip():
        raise ValueError('baseline source must be clean')
    binary = artifacts / 'oxsum'
    runner = artifacts / 'gateway_baseline'
    for path in (binary, runner):
        if guard.digest(path) != identity['files'][path.name]:
            raise ValueError('frozen executable digest mismatch')
    driver.CONTROL = revision
    if args.worker:
        manifest = driver.manifest(binary, runner, args.mode, allow_competing_work=True)
        manifest['original_pre_fix_control'] = identity.get('base')
        manifest['external_guard'] = str(Path(__file__).resolve())
        manifest['external_guard_sha256'] = guard.digest(__file__)
        driver.save(root / 'manifest.json', manifest)
        try:
            if args.mode == 'matrix':
                driver.performance(root, binary, runner, False, allow_competing_work=True)
            elif args.mode == 'c1':
                driver.correctness(root)
                if not json.loads((root / 'coverage.json').read_text())['passed']:
                    raise RuntimeError('required C1 case coverage is incomplete')
            elif args.mode == 'h0':
                driver.historical(root, allow_competing_work=True)
            else:
                driver.faults(root, binary, runner)
                if not json.loads((root / 'faults.json').read_text())['passed']:
                    raise RuntimeError('required process-loss cases failed')
        except Exception as error:
            driver.save(root / 'failure.json', {'error': str(error), 'evidence_preserved': True})
            raise
        return
    root.mkdir(parents=True, exist_ok=False)
    first = guard.resources(root, 'postgres')
    point_limit = {'matrix': 900, 'c1': 1200, 'h0': 1200, 'faults': 1500}[args.mode]
    points = 38 if args.mode == 'matrix' else 6 if args.mode == 'faults' else 1
    guard.save(root / 'guard-preflight.json', {
        'limits': {**guard.LIMITS, 'wall_seconds': point_limit * points,
                   'per_point_wall_seconds': point_limit},
        'resources': first, 'artifact_identity': identity,
        'phase_policy': 'original workload; 120-second warmup, 300-second measurement for matrix points',
        'review': 'current-agent review explicitly authorized by user; no independent review claimed',
        'guard_sha256': guard.digest(__file__),
        'diagnostic_monitor_sha256': guard.digest(Path(__file__).with_name('gateway-diagnostic.py'))})
    reason = guard.unsafe(first, first['oom_kill'])
    if reason:
        guard.save(root / 'guard-stop.json', {'reason': reason, 'phase': 'preflight'})
        raise RuntimeError(reason)
    with (root / 'driver.log').open('x') as log:
        process = subprocess.Popen([sys.executable, str(Path(__file__).resolve()),
            '--worktree', str(source), '--artifacts', str(artifacts), '--output', str(root),
            '--mode', args.mode, '--worker'], stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
        reason, current, elapsed = supervise(process, root, guard, first, point_limit, points)
    result = {'returncode': process.returncode, 'safety_stop': reason,
              'elapsed_seconds': elapsed, 'last_point': current,
              'mode': args.mode, 'source': revision,
              'success': process.returncode == 0 and reason is None}
    guard.save(root / 'guard-result.json', result)
    print(json.dumps(result, indent=2))
    if not result['success']:
        raise SystemExit(1)


if __name__ == '__main__':
    main()
