#!/usr/bin/env python3
"""Read-only matched SQL observation; one transient connection every three seconds."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import time
parser=argparse.ArgumentParser()
parser.add_argument('--matrix',type=Path,required=True)
ROOT=parser.parse_args().matrix
def sql(db,q):
 return json.loads(subprocess.check_output(['docker','exec','-e','PGOPTIONS=-c statement_timeout=2000','oxsum-postgres-1','psql','-X','-U','postgres','-d',db,'-Atc',q],text=True,timeout=5))
start=time.monotonic()
with (ROOT/'matched-observer.ndjson').open('x') as out:
 while time.monotonic()-start<6000:
  configs=sorted(ROOT.glob('[0-9][0-9]-*.json'),key=lambda p:p.stat().st_mtime)
  if configs:
   p=configs[-1];cfg=json.loads(p.read_text());db=cfg['database'];assert re.fullmatch(r'oxsum_(cala|baseline)_[a-z0-9_]+',db)
   row={'point':p.stem,'elapsed':time.monotonic()-start,'time_unix':time.time()}
   try:
    row['database']=sql(db,"SELECT json_build_object('bytes',pg_database_size(current_database()),'wal_lsn',pg_current_wal_lsn(),'stats',(SELECT to_jsonb(s) FROM pg_stat_database s WHERE datname=current_database()),'activity',(SELECT coalesce(json_agg(t),'[]') FROM (SELECT state,wait_event_type,wait_event,count(*),max(extract(epoch FROM clock_timestamp()-xact_start)) AS max_tx_seconds FROM pg_stat_activity WHERE datname=current_database() GROUP BY state,wait_event_type,wait_event) t))")
    if 'candidate' in p.stem:
     row['queues']=sql(db,"SELECT json_build_object('outbox_pending',(SELECT count(*) FROM cf_outbox WHERE delivered_at IS NULL),'cala_events',(SELECT count(*) FROM cala_persistent_outbox_events),'jobs',(SELECT json_agg(t) FROM (SELECT job_type,state,attempt_index,extract(epoch FROM now()-alive_at) AS heartbeat_age FROM job_executions) t),'subscriptions',(SELECT json_agg(to_jsonb(s)) FROM cala_subscriptions s),'operations',(SELECT count(*) FROM cf_operations),'nonterminal',(SELECT count(*) FROM cf_operations WHERE state!='closed'))")
   except Exception as e:row['observation_error']=str(e)
   out.write(json.dumps(row)+'\n');out.flush()
  if (ROOT/'results.json').exists():
   results=json.loads((ROOT/'results.json').read_text())
   if len(results)==10 or any(r['status']!='completed' for r in results):break
  time.sleep(3)
