#!/usr/bin/env python3
"""Verify actual whole/SSE terminal output under rollback and lost COMMIT ack."""
import argparse
import asyncio
import json
import os
from pathlib import Path
import signal
import uuid
import aiohttp
import faults

async def main():
    p=argparse.ArgumentParser();p.add_argument('--binary',type=Path,required=True);p.add_argument('--output',type=Path,required=True);a=p.parse_args();a.output.mkdir(parents=True,exist_ok=False)
    token=uuid.uuid4().hex[:8];seed=f'oxsum_cala_http_{token}_seed';faults.sql('postgres',f'CREATE DATABASE {seed}')
    assert await faults.run(a.binary,seed,['provision','1'],a.output/'seed.log')==0
    results=[]
    for stream in [False,True]:
        for mode in ['normal','rollback','after','before']:
            database=f'oxsum_cala_http_{token}_{int(stream)}_{mode}';faults.sql('postgres',f'CREATE DATABASE {database} TEMPLATE {seed}')
            events=[];proxy=None;port=5432
            if mode in ['after','before']:
                proxy=await asyncio.start_server(lambda r,w:faults.proxy_connection(r,w,events,mode),'127.0.0.1',0);port=proxy.sockets[0].getsockname()[1]
            env=faults.env(database,port)
            if mode=='rollback':env['CALA_FAULT']='close_rollback'
            with (a.output/f'{int(stream)}-{mode}.log').open('wb') as log:
                server=await asyncio.create_subprocess_exec(str(a.binary),'serve','41283',env=env,stdout=log,stderr=log)
                try:
                    async with aiohttp.ClientSession(timeout=aiohttp.ClientTimeout(total=20)) as session:
                        for _ in range(80):
                            try:
                                async with session.get('http://127.0.0.1:41283/readyz') as r:
                                    if r.status==200:break
                            except aiohttp.ClientError:pass
                            await asyncio.sleep(.1)
                        body={'model':'baseline-chat','messages':[{'role':'user','content':'a'*512}],'max_tokens':64,'stream':stream}
                        headers={'Authorization':f'Bearer cala-fixture/{faults.identity("customer/0")}/0','Idempotency-Key':'test'}
                        async with session.post('http://127.0.0.1:41283/v1/chat/completions',json=body,headers=headers) as r:
                            status=r.status;content=await r.text()
                        (a.output/f'{int(stream)}-{mode}-response.txt').write_text(content)
                        success=mode in ['normal','after'];snap=faults.snapshot(database)
                        if stream:
                            assert ('[DONE]' in content)==success and ('"finish_reason":"stop"' in content)==success
                            assert content.count('"content":"x"')==100
                        else:assert status==(200 if success else 503),(status,content)
                        assert snap['closed']==snap['usage']==snap['outbox']==int(success) and snap['provider']==1,snap
                        assert snap['charge']==(192 if success else 0)
                        if success:
                            async with session.post('http://127.0.0.1:41283/v1/chat/completions',json=body,headers=headers) as r:
                                replay=await r.json();assert r.status==200 and replay['replayed']
                            body['messages'][0]['content']='changed'
                            async with session.post('http://127.0.0.1:41283/v1/chat/completions',json=body,headers=headers) as r:assert r.status==409
                            assert faults.snapshot(database)['provider']==1
                        if mode in ['after','before']:assert len(events)==1,events
                        results.append({'stream':stream,'fault':mode,'database':database,'status':status,'terminal_success':success,'snapshot':snap,'proxy_events':events,'passed':True})
                        (a.output/'results.json').write_text(json.dumps(results,indent=2))
                finally:
                    if server.returncode is None:server.send_signal(signal.SIGINT);await server.wait()
                    if proxy:proxy.close();await proxy.wait_closed()
    print(json.dumps({'passed':len(results)}))
if __name__=='__main__':asyncio.run(main())
