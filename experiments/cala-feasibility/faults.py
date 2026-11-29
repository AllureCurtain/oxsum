#!/usr/bin/env python3
"""Actual process-loss and PostgreSQL COMMIT acknowledgement-loss fixtures.

All databases are created by this run and retained. No existing DB is modified.
"""
import argparse
import asyncio
import hashlib
import json
import os
from pathlib import Path
import signal
import struct
import subprocess
import time
import uuid

ROOT = Path(__file__).resolve().parents[2]
BINARY = ROOT.parent / 'target/debug/oxsum-cala-feasibility'
PREFIX = 'oxsum/cala-feasibility/v1/'

def identity(s):
    return str(uuid.uuid5(uuid.NAMESPACE_URL, PREFIX+s))

def sql(database, query):
    return subprocess.check_output(['docker','exec','oxsum-postgres-1','psql','-X','-U','postgres','-d',database,'-Atc',query],text=True).strip()

def env(database, port=5432):
    return {**os.environ,'CALA_DATABASE_URL':f'postgres://postgres:postgres@127.0.0.1:{port}/{database}?sslmode=disable'}

def snapshot(database):
    return json.loads(sql(database,"SELECT json_build_object('operations',(SELECT count(*) FROM cf_operations),'closed',(SELECT count(*) FROM cf_operations WHERE state='closed'),'charge',(SELECT coalesce(sum(charge),0) FROM cf_operations),'usage',(SELECT count(*) FROM cf_usage),'evidence',(SELECT count(*) FROM cf_evidence),'outbox',(SELECT count(*) FROM cf_outbox),'provider',(SELECT count(*) FROM cf_provider_receipts),'pending',(SELECT coalesce(sum((latest_values->'pending'->>'cr_balance')::numeric-(latest_values->'pending'->>'dr_balance')::numeric),0) FROM cala_current_balances b JOIN cf_customers c ON c.wallet=b.account_id))"))

async def run(binary, database, args, log, extra=None, port=5432):
    with log.open('wb') as out:
        p=await asyncio.create_subprocess_exec(str(binary),*args,env={**env(database,port),**(extra or {})},stdout=out,stderr=asyncio.subprocess.STDOUT)
        return await p.wait()

async def frame(reader):
    tag=await reader.readexactly(1)
    size=await reader.readexactly(4)
    n=struct.unpack('!I',size)[0]
    if not 4<=n<=64*1024*1024:
        raise ValueError('invalid PG frame size')
    body=await reader.readexactly(n-4)
    return tag,body,tag+size+body

async def proxy_connection(reader,writer,events,mode):
    upstream_reader,upstream_writer=await asyncio.open_connection('127.0.0.1',5432)
    state={'closure':False,'commit':False}
    try:
        size=await reader.readexactly(4)
        body=await reader.readexactly(struct.unpack('!I',size)[0]-4)
        upstream_writer.write(size+body);await upstream_writer.drain()
        async def forward():
            while True:
                tag,body,raw=await frame(reader)
                if tag in (b'Q',b'P') and b'CALA_CLOSE_COMMIT' in body:
                    state['closure']=True
                if tag==b'Q' and body.upper().strip(b'\x00; \n')==b'COMMIT' and state['closure']:
                    state['commit']=True
                    if mode=='before':
                        events.append({'fault':'closed_before_commit_forward'})
                        writer.close();upstream_writer.close();return
                upstream_writer.write(raw);await upstream_writer.drain()
        async def backward():
            while True:
                tag,body,raw=await frame(upstream_reader)
                if tag==b'C' and body==b'COMMIT\0' and state['commit']:
                    events.append({'fault':'lost_actual_commit_ack','server_command_complete':'COMMIT'})
                    writer.close();upstream_writer.close();return
                writer.write(raw);await writer.drain()
        tasks=[asyncio.create_task(forward()),asyncio.create_task(backward())]
        await asyncio.wait(tasks,return_when=asyncio.FIRST_COMPLETED)
        for task in tasks: task.cancel()
        await asyncio.gather(*tasks,return_exceptions=True)
    except (asyncio.IncompleteReadError,ConnectionError):
        pass
    finally:
        writer.close();upstream_writer.close()

async def main():
    parser=argparse.ArgumentParser();parser.add_argument('--output',type=Path,required=True);parser.add_argument('--binary',type=Path,default=BINARY)
    args=parser.parse_args();args.output.mkdir(parents=True,exist_ok=False)
    token=uuid.uuid4().hex[:10];seed=f'oxsum_cala_fault_{token}_seed'
    sql('postgres',f'CREATE DATABASE {seed}')
    assert await run(args.binary,seed,['provision','1'],args.output/'seed.log')==0
    request={'customer':identity('customer/0'),'key':'fault-operation','hold':80000000,'price':1000000,'quantity':30}
    req=json.dumps(request);results=[]
    for stage in ['reserve_uncommitted','admitted','dispatched','provider','checkpoint','posted_uncommitted','closure_uncommitted','closed']:
        database=f'oxsum_cala_fault_{token}_{stage}'
        sql('postgres',f'CREATE DATABASE {database} TEMPLATE {seed}')
        marker=args.output/f'{stage}.marker'
        with (args.output/f'{stage}.log').open('wb') as log:
            p=await asyncio.create_subprocess_exec(str(args.binary),'execute',req,env={**env(database),'CALA_STOP_AT':stage,'CALA_MARKER':str(marker)},stdout=log,stderr=log)
            deadline=time.monotonic()+30
            while not marker.exists() and p.returncode is None and time.monotonic()<deadline:
                await asyncio.sleep(.05)
            assert marker.exists(),f'child failed before {stage}'
            p.kill();await p.wait()
        before=snapshot(database)
        if stage=='reserve_uncommitted':
            assert before==dict(operations=0,closed=0,charge=0,usage=0,evidence=0,outbox=0,provider=0,pending=0),before
        else:
            if stage!='closed':
                assert before['closed']==before['usage']==before['outbox']==0,before
                assert before['evidence']==1 and before['pending']==-80000000,before
            await asyncio.sleep(10.2)
            assert await run(args.binary,database,['recover'],args.output/f'{stage}-recover.log')==0
            final=snapshot(database)
            expected=30000000 if stage in ['checkpoint','posted_uncommitted','closure_uncommitted','closed'] else 0
            assert final['charge']==expected and final['closed']==final['usage']==final['outbox']==1 and final['pending']==0,final
            receipts=final['provider']
            assert await run(args.binary,database,['execute',req],args.output/f'{stage}-replay.log')==0
            assert snapshot(database)['provider']==receipts,'replay repeated provider'
            assert await run(args.binary,database,['audit'],args.output/f'{stage}-audit.log')==0
        results.append({'gate':'SIGKILL','stage':stage,'database':database,'before':before,'after':snapshot(database),'passed':True})
        (args.output/'results.json').write_text(json.dumps(results,indent=2))
    for fault in ['reserve_rollback','close_rollback']:
        database=f'oxsum_cala_fault_{token}_{fault}';sql('postgres',f'CREATE DATABASE {database} TEMPLATE {seed}')
        code=await run(args.binary,database,['execute',req],args.output/f'{fault}.log',{'CALA_FAULT':fault})
        assert code!=0
        snap=snapshot(database)
        assert snap['closed']==snap['usage']==snap['outbox']==0 and snap['charge']==0,snap
        assert snap['evidence']==(0 if fault=='reserve_rollback' else 1),snap
        results.append({'gate':fault,'database':database,'snapshot':snap,'passed':True})
    for mode in ['after','before']:
        database=f'oxsum_cala_fault_{token}_commit_{mode}';sql('postgres',f'CREATE DATABASE {database} TEMPLATE {seed}')
        events=[]
        server=await asyncio.start_server(lambda r,w:proxy_connection(r,w,events,mode),'127.0.0.1',0)
        port=server.sockets[0].getsockname()[1]
        try:
            code=await run(args.binary,database,['execute',req],args.output/f'commit-{mode}.log',port=port)
        finally:
            server.close();await server.wait_closed()
        snap=snapshot(database)
        assert len(events)==1,events
        if mode=='after':
            assert code==0 and snap['closed']==snap['usage']==snap['outbox']==1 and snap['charge']==30000000 and snap['pending']==0,snap
        else:
            assert code!=0 and snap['closed']==snap['usage']==snap['outbox']==0 and snap['charge']==0 and snap['pending']==-80000000,snap
        assert snap['provider']==1
        results.append({'gate':'commit_ack','mode':mode,'database':database,'events':events,'snapshot':snap,'passed':True})
    (args.output/'results.json').write_text(json.dumps(results,indent=2))
    print(json.dumps({'passed':len(results),'output':str(args.output)}))

if __name__=='__main__':
    asyncio.run(main())
