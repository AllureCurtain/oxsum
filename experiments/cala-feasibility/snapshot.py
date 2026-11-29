#!/usr/bin/env python3
"""Collect read-only final catalogs and worker frontiers after the matrix stops."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import time

CATALOG = """SELECT json_build_object(
 'schemas',(SELECT count(*) FROM pg_namespace WHERE nspname NOT LIKE 'pg_%' AND nspname!='information_schema'),
 'tables',(SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname NOT LIKE 'pg_%' AND n.nspname!='information_schema' AND c.relkind IN ('r','p')),
 'indexes',(SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname NOT LIKE 'pg_%' AND n.nspname!='information_schema' AND c.relkind IN ('i','I')),
 'triggers',(SELECT count(*) FROM pg_trigger t JOIN pg_class c ON c.oid=t.tgrelid JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname NOT LIKE 'pg_%' AND n.nspname!='information_schema'),
 'sequences',(SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname NOT LIKE 'pg_%' AND n.nspname!='information_schema' AND c.relkind='S'),
 'table_partitions',(SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname NOT LIKE 'pg_%' AND n.nspname!='information_schema' AND c.relispartition AND c.relkind IN ('r','p')),
 'partition_indexes',(SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname NOT LIKE 'pg_%' AND n.nspname!='information_schema' AND c.relispartition AND c.relkind IN ('i','I')),
 'database_bytes',pg_database_size(current_database()),
 'relation_bytes',(SELECT sum(pg_total_relation_size(c.oid)) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname NOT LIKE 'pg_%' AND n.nspname!='information_schema' AND c.relkind='r'),
 'largest_relations',(SELECT json_agg(t) FROM (SELECT n.nspname,c.relname,pg_total_relation_size(c.oid) AS bytes FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname NOT LIKE 'pg_%' AND n.nspname!='information_schema' AND c.relkind='r' ORDER BY bytes DESC LIMIT 12) t),
 'stats',(SELECT to_jsonb(s) FROM pg_stat_database s WHERE datname=current_database()))"""
QUEUES = """SELECT json_build_object(
 'outbox_pending',(SELECT count(*) FROM cf_outbox WHERE delivered_at IS NULL),
 'nonterminal',(SELECT count(*) FROM cf_operations WHERE state!='closed'),
 'events',(SELECT count(*) FROM cala_persistent_outbox_events),
 'max_event',(SELECT max(sequence) FROM cala_persistent_outbox_events),
 'jobs',(SELECT json_agg(to_jsonb(t)) FROM job_executions t),
 'states',(SELECT json_agg(to_jsonb(t)) FROM job_execution_states t),
 'tips',(SELECT json_agg(to_jsonb(t)) FROM cala_joinable_tips t),
 'subscriptions',(SELECT json_agg(to_jsonb(t)) FROM cala_subscriptions t))"""


def sql(database, query):
    assert re.fullmatch(r'oxsum_(cala|baseline)_[a-z0-9_]+', database)
    return json.loads(subprocess.check_output([
        'docker', 'exec', '-e', 'PGOPTIONS=-c default_transaction_read_only=on -c statement_timeout=15000',
        'oxsum-postgres-1', 'psql', '-X', '-U', 'postgres', '-d', database, '-Atc', query,
    ], text=True, timeout=20))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('matrix', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    manifest = json.loads((args.matrix/'manifest.json').read_text())
    databases = {'candidate_seed': manifest['candidate_seed'], 'control_seed': manifest['control_seed']}
    for config in sorted(args.matrix.glob('[0-9][0-9]-*.json')):
        databases[config.stem] = json.loads(config.read_text())['database']
    result = {'collected_unix': time.time(), 'phase': 'after the workload; no database mutations', 'databases': {}}
    for name, database in databases.items():
        item = {'database': database, 'catalog': sql(database, CATALOG)}
        if name.startswith('candidate') or '-candidate-' in name:
            item['queues'] = sql(database, QUEUES)
        result['databases'][name] = item
    with args.output.open('x') as output:
        json.dump(result, output, indent=2)
        output.write('\n')


if __name__ == '__main__':
    main()
