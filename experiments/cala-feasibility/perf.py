#!/usr/bin/env python3
"""Bounded full vertical-slice measurements, never full product parity certification."""
import argparse
import asyncio
import hashlib
import json
import math
import os
from pathlib import Path
import signal
import subprocess
import time
import uuid
import aiohttp

ROOT=Path(__file__).resolve().parents[2]
EVIDENCE=ROOT.parent/'cala-evidence'

def identity(name):return str(uuid.uuid5(uuid.NAMESPACE_URL,'oxsum/cala-feasibility/v1/'+name))
def sql(db,q):return subprocess.check_output(['docker','exec','oxsum-postgres-1','psql','-X','-U','postgres','-d',db,'-Atc',q],text=True).strip()
def assign(i,hot):
    if not hot:return i%1000,(i//1000)%10
    if i%5!=4:return 0,(i-i//5)%10
    return 1+(i//5)%999,((i//5)//999)%10

def percentile(a,p):
    a=sorted(a);return a[min(len(a)-1,math.ceil(p*len(a))-1)] if a else None

async def measure(cfg,output):
    output.mkdir(parents=True,exist_ok=False)
    (output/'workload.json').write_text(json.dumps(cfg,indent=2))
    database=cfg['database'];sql('postgres',f"CREATE DATABASE {database} TEMPLATE {cfg['template']}")
    env={**os.environ,'CALA_DATABASE_URL':f'postgres://postgres:postgres@127.0.0.1:5432/{database}','CALA_POOL':'30'}
    with (output/'server.log').open('wb') as log:
        server=await asyncio.create_subprocess_exec(cfg['binary'],'serve','41282',env=env,stdout=log,stderr=log)
        try:
            async with aiohttp.ClientSession(timeout=aiohttp.ClientTimeout(total=30),connector=aiohttp.TCPConnector(limit=1024)) as session:
                for _ in range(120):
                    try:
                        async with session.get('http://127.0.0.1:41282/readyz') as r:
                            if r.status==200:break
                    except (aiohttp.ClientError,ConnectionError):pass
                    await asyncio.sleep(.25)
                else:raise RuntimeError('server readiness')
                rows=[]
                origin=time.monotonic()
                async def phase(name,seconds,rate,hot):
                    start=time.monotonic();tasks=set()
                    async def request(i,scheduled):
                        customer,key=assign(i,hot);rid=str(uuid.uuid5(uuid.UUID(cfg['run_id']),f'20261128/{name}/{i}'))
                        body={'model':'baseline-chat','messages':[{'role':'user','content':rid+' '+'a'*512}],'max_tokens':64,'stream':cfg['stream']}
                        token=f'cala-fixture/{identity(f"customer/{customer}")}/{key}'
                        begin=time.monotonic();row=dict(phase=name,index=i,customer=customer,key=key,request_id=rid,scheduled=scheduled-origin,submitted=begin-origin)
                        content=[]
                        try:
                            async with session.post('http://127.0.0.1:41282/v1/chat/completions',json=body,headers={'Authorization':'Bearer '+token,'Idempotency-Key':rid}) as response:
                                row['status']=response.status
                                if cfg['stream']:
                                    terminal=False;finish=False;usage=False
                                    async for line in response.content:
                                        if not line.startswith(b'data: '):continue
                                        data=line[6:].strip()
                                        if data==b'[DONE]':terminal=True;continue
                                        event=json.loads(data)
                                        if 'error' in event:raise RuntimeError(event['error'])
                                        usage=usage or event.get('usage',{} ) is not None and event.get('usage',{}).get('total_tokens')==192
                                        for choice in event.get('choices',[]):
                                            if choice.get('delta',{}).get('content'):content.append(time.monotonic()-begin)
                                            finish=finish or choice.get('finish_reason')=='stop'
                                    row['outcome']='completed' if response.status==200 and terminal and finish and usage and len(content)==100 else 'protocol_error'
                                else:
                                    data=await response.json();row['outcome']='completed' if response.status==200 and data.get('usage',{}).get('total_tokens')==192 else 'protocol_error'
                                    if row['outcome']=='completed':content.append(time.monotonic()-begin)
                        except Exception as e:row['outcome']='error';row['error']=str(e)
                        end=time.monotonic();row.update(ended=end-origin,latency_ms=(end-begin)*1000,schedule_latency_ms=(end-scheduled)*1000,first_content_ms=content[0]*1000 if content else None)
                        rows.append(row)
                        with (output/'requests.ndjson').open('a') as out:out.write(json.dumps(row)+'\n')
                    for i in range(seconds*rate):
                        deadline=start+i/rate;await asyncio.sleep(max(0,deadline-time.monotonic()))
                        tasks={t for t in tasks if not t.done()}
                        if len(tasks)>=1024:
                            rows.append(dict(phase=name,index=i,outcome='capacity_drop'));continue
                        tasks.add(asyncio.create_task(request(i,deadline)))
                    await asyncio.gather(*tasks)
                    return time.monotonic()-start
                await phase('warmup',cfg['warmup_secs'],10,False)
                elapsed=await phase('measured',cfg['duration_secs'],cfg['rate'],cfg['hot'])
                await asyncio.sleep(1)
                expected={identity(f'customer/{n}'):0 for n in range(1000)}
                for row in rows:
                    if 'customer' in row:expected[identity(f"customer/{row['customer']}")]+=192
                accounts=json.loads(sql(database,"SELECT json_agg(t) FROM (SELECT c.id,(b.latest_values->'settled'->>'cr_balance')::numeric-(b.latest_values->'settled'->>'dr_balance')::numeric AS balance,(b.latest_values->'pending'->>'cr_balance')::numeric-(b.latest_values->'pending'->>'dr_balance')::numeric AS pending FROM cf_customers c JOIN cala_current_balances b ON b.account_id=c.wallet AND b.journal_id=c.journal) t"))
                issues=[]
                for a in accounts:
                    if a['balance']!=1000000000-expected[a['id']] or a['pending']!=0:issues.append(a)
                totals=json.loads(sql(database,"SELECT json_build_object('operations',(SELECT count(*) FROM cf_operations),'closed',(SELECT count(*) FROM cf_operations WHERE state='closed'),'correct_charges',(SELECT count(*) FROM cf_operations WHERE charge=192),'usage',(SELECT count(*) FROM cf_usage WHERE quantity=192 AND charge=192 AND kind='usage'),'provider',(SELECT count(*) FROM cf_provider_receipts),'outbox',(SELECT count(*) FROM cf_outbox WHERE delivered_at IS NOT NULL),'evidence',(SELECT count(*) FROM cf_evidence),'recovery',(SELECT count(*) FROM cf_usage WHERE kind!='usage'),'database_bytes',pg_database_size(current_database()),'unbalanced',(SELECT count(*) FROM (SELECT e.transaction_id,v.event->'values'->>'layer' FROM cala_entries e JOIN cala_entry_events v ON e.id=v.id GROUP BY e.transaction_id,v.event->'values'->>'layer' HAVING sum((v.event->'values'->>'units')::numeric*CASE WHEN v.event->'values'->>'direction'='credit' THEN 1 ELSE -1 END)!=0) q))"))
                identities=json.loads(sql(database,"SELECT coalesce(json_agg(t),'[]') FROM (SELECT o.id,o.customer,o.key,o.state,o.charge,(SELECT count(*) FROM cf_provider_receipts p WHERE p.operation=o.id) AS provider,(SELECT count(*) FROM cf_usage u WHERE u.operation=o.id AND u.quantity=192 AND u.charge=192 AND u.kind='usage') AS usage,(SELECT count(*) FROM cf_evidence e WHERE e.operation=o.id) AS evidence FROM cf_operations o) t"))
                by_id={o['id']:o for o in identities}
                for row in rows:
                    if 'customer' not in row:continue
                    customer=identity(f"customer/{row['customer']}");operation=identity(f"operation/{customer}/{row['request_id']}")
                    actual=by_id.get(operation)
                    if actual is None or actual['customer']!=customer or actual['key']!=row['request_id'] or actual['state']!='closed' or actual['charge']!=192 or actual['provider']!=1 or actual['usage']!=1 or actual['evidence']!=2:issues.append({'operation':operation,'actual':actual})
                (output/'operations.json').write_text(json.dumps(identities))
                count=(cfg['warmup_secs']*10+cfg['duration_secs']*cfg['rate'])
                passed=not issues and len(accounts)==1000 and all(totals[k]==count for k in ['operations','closed','correct_charges','usage','provider','outbox']) and totals['evidence']==2*count and totals['recovery']==totals['unbalanced']==0
                (output/'oracle.json').write_text(json.dumps({'passed':passed,'expected_charge_each':192,'expected_operations':count,'totals':totals,'account_mismatches':issues},indent=2))
                audit=await asyncio.create_subprocess_exec(cfg['binary'],'audit',env=env,stdout=asyncio.subprocess.PIPE,stderr=asyncio.subprocess.STDOUT)
                audit_out,_=await audit.communicate();(output/'proof-audit.log').write_bytes(audit_out)
                passed=passed and audit.returncode==0
                measured=[r for r in rows if r['phase']=='measured'];good=[r for r in measured if r['outcome']=='completed']
                summary={'scope':'full minimal vertical slice; missing production capabilities and proof parity prohibit adoption-speed claims','passed_oracle':passed,'offered':cfg['duration_secs']*cfg['rate'],'completed':len(good),'error_rate':1-len(good)/len(measured),'elapsed_with_drain':elapsed,'throughput_with_drain':len(good)/elapsed,'latency_ms':{str(p):percentile([r['latency_ms'] for r in good],p) for p in [.5,.95,.99]},'quiet_latency_ms':{str(p):percentile([r['latency_ms'] for r in good if r['customer']!=0],p) for p in [.5,.95,.99]},'slo_goodput':sum(r['latency_ms']<(5100 if cfg['stream'] else 100) for r in good)/cfg['duration_secs'],'database_bytes':totals['database_bytes']}
                (output/'summary.json').write_text(json.dumps(summary,indent=2))
                assert passed,summary
        finally:
            if server.returncode is None:server.send_signal(signal.SIGINT);await server.wait()

async def main():
    p=argparse.ArgumentParser();p.add_argument('config',type=Path);a=p.parse_args();cfg=json.loads(a.config.read_text());await measure(cfg,Path(cfg['output']))
if __name__=='__main__':asyncio.run(main())
