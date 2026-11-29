#!/usr/bin/env python3
"""Run Cala PostgreSQL contracts in a newly created, retained candidate database.

Requires the local Compose PostgreSQL container and DATABASE_URL (or --env-file).
Never drops databases, reuses a database name, or prints connection credentials.
"""
import argparse
import datetime
import json
import os
from pathlib import Path
import subprocess
import urllib.parse
import uuid

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--core-filter', help='Run a focused aggregate core suite, retaining its scratch databases')
parser.add_argument('--core-lib-filter', help='Run focused core unit suites with retained databases')
parser.add_argument('--server-filter', help='Run a focused aggregate server suite, retaining its scratch databases')
parser.add_argument('--adapter', action='store_true', help='Run P2 adapter tests in their own retained database')
parser.add_argument('--evidence-dir', required=True, type=Path)
parser.add_argument('--env-file', type=Path)
parser.add_argument('--postgres-container', default='oxsum-postgres-1')
args = parser.parse_args()
root = Path(__file__).resolve().parents[1]
env = os.environ.copy()
if args.env_file:
    for line in args.env_file.read_text().splitlines():
        if line.startswith('DATABASE_URL='):
            env.setdefault('DATABASE_URL', line.split('=', 1)[1].strip().strip('\"\''))
if 'DATABASE_URL' not in env:
    parser.error('DATABASE_URL or --env-file is required')
url = urllib.parse.urlsplit(env['DATABASE_URL'])
if url.scheme not in ('postgres', 'postgresql') or not url.hostname:
    parser.error('DATABASE_URL must be a PostgreSQL URL')
phase = 'P3' if (args.core_filter or args.server_filter or args.core_lib_filter) else ('P2' if args.adapter else 'P1')
name = f'oxsum_cala_integration_{phase.lower()}_' + datetime.datetime.now(datetime.timezone.utc).strftime('%Y%m%d_%H%M%S') + '_' + uuid.uuid4().hex[:8]
output = args.evidence_dir.resolve() / name
output.mkdir(parents=True, exist_ok=False)
subprocess.run(['docker', 'exec', args.postgres_container, 'createdb', '-U', 'postgres', name], check=True)
env['OXSUM_CALA_ADAPTER_TEST_DATABASE_URL' if args.adapter else 'OXSUM_CALA_TEST_DATABASE_URL'] = urllib.parse.urlunsplit(url._replace(path='/' + name))
command = ['cargo', 'nextest', 'run', '-p', 'oxsum-core', '--lib', '--no-fail-fast', '-E', 'test(/^(accounting::adapter_tests|accounting::commercial_tests|accounting::intent_posting::tests|accounting::queue::tests|ledger_source::tests)::/)' if args.adapter else 'test(/^accounting::(tests|unit)::/)']
if args.core_filter or args.server_filter or args.core_lib_filter:
    env['DATABASE_URL'] = urllib.parse.urlunsplit(url._replace(path='/' + name))
    env['OXSUM_TEST_RETAIN_DATABASES'] = '1'
    command = ['cargo', 'nextest', 'run', '-p', 'oxsum-server' if args.server_filter else 'oxsum-core', '--test', 'server' if args.server_filter else 'core', '--no-fail-fast', '-j', '2', '-E', args.server_filter or args.core_filter]
if args.core_lib_filter:
    command = ['cargo','nextest','run','-p','oxsum-core','--lib','--no-fail-fast','-j','2','-E',args.core_lib_filter]
manifest = {'database': name, 'retained': True, 'command': command, 'phase': phase, 'exit': None}
(output / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
with (output / 'tests.log').open('x') as log:
    result = subprocess.run(command, cwd=root, env=env, stdout=log, stderr=subprocess.STDOUT)
manifest['exit'] = result.returncode
(output / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
print(f'{phase} exit={result.returncode}; retained database={name}; evidence={output}')
raise SystemExit(result.returncode)
