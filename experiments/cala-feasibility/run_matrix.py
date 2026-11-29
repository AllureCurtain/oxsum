#!/usr/bin/env python3
"""Execute frozen exploratory pairs; retain every failed point and database."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import uuid
ROOT=Path(__file__).resolve().parents[2]
BASELINE=ROOT.parent/'baseline-evidence'
def sha(path):
    with Path(path).open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def command(args,log,env=None):
    with log.open('x') as out:subprocess.run([str(a) for a in args],check=True,stdout=out,stderr=subprocess.STDOUT,env=env)
def main():
    p=argparse.ArgumentParser();p.add_argument('--output',type=Path,required=True);p.add_argument('--artifacts',type=Path,required=True);a=p.parse_args();a.output.mkdir(parents=True,exist_ok=False)
    identity=json.loads((a.artifacts/'identity.json').read_text());candidate=a.artifacts/'oxsum-cala-feasibility'
    assert sha(candidate)==identity['binary_sha256']
    assert subprocess.check_output(['git','-C',str(ROOT),'rev-parse','HEAD'],text=True).strip()==identity['source']
    assert not subprocess.check_output(['git','-C',str(ROOT),'status','--porcelain'],text=True).strip()
    baseline_identity=json.loads((BASELINE/'artifacts-control/identity.json').read_text())
    for name,digest in baseline_identity['files'].items():assert sha(BASELINE/'artifacts-control'/name)==digest
    old=json.loads((BASELINE/'control-matrix/03-reported-p0-20-uniform-1/workload.json').read_text())
    token=uuid.uuid4().hex[:8];seed=f'oxsum_cala_perf_{token}_seed'
    subprocess.run(['docker','exec','oxsum-postgres-1','createdb','-U','postgres',seed],check=True)
    env={**os.environ,'CALA_DATABASE_URL':f'postgres://postgres:postgres@127.0.0.1:5432/{seed}'}
    command([sys.executable,ROOT/'experiments/cala-feasibility/guard.py','--output',a.output/'seed-guard',candidate,'catalog'],a.output/'seed.log',env)
    (a.output/'manifest.json').write_text(json.dumps({'candidate':identity,'control':baseline_identity,'control_seed':old['template'],'candidate_seed':seed,'seed':20261128,'environment':'shared local Mac/Docker; no Linux capacity certification'},indent=2))
    results=[]
    for index,(surface,rate,hot) in enumerate([('whole',5,False),('whole',20,False),('sse',5,False),('sse',20,False),('sse',20,True)]):
        for engine in (['control','candidate'] if index%2==0 else ['candidate','control']):
            name=f'{index+1:02}-{engine}-{surface}-{rate}-'+('hot' if hot else 'uniform');output=a.output/name
            cfg={**old,'output':str(output),'run_id':str(uuid.uuid5(uuid.NAMESPACE_URL,f'20261128/{token}/{index}/{engine}')),'rate':rate,'stream':surface=='sse','hot':hot,'lane':'P3' if hot else ('P1' if surface=='sse' else 'P0'),'duration_secs':300,'warmup_secs':120}
            if engine=='control':
                cfg['database']=f'oxsum_baseline_cala_{token}_{index}';output.mkdir();(output/'resources').mkdir()
                executable=[BASELINE/'artifacts-control/gateway_baseline','run',a.output/f'{name}.json']
            else:
                cfg.update(binary=str(candidate),template=seed,database=f'oxsum_cala_perf_{token}_{index}')
                executable=[sys.executable,ROOT/'experiments/cala-feasibility/perf.py',a.output/f'{name}.json']
            (a.output/f'{name}.json').write_text(json.dumps(cfg,indent=2))
            guard=[sys.executable,ROOT/'experiments/cala-feasibility/guard.py','--output',a.output/f'{name}-guard','--seconds','900',*executable]
            print(f'Running {name}',flush=True)
            try:
                command(guard,a.output/f'{name}-driver.log')
                results.append({'name':name,'status':'completed','summary':json.loads((output/'summary.json').read_text())})
            except Exception as error:
                results.append({'name':name,'status':'failed_or_stopped','error':str(error)})
                (a.output/'results.json').write_text(json.dumps(results,indent=2));raise
            (a.output/'results.json').write_text(json.dumps(results,indent=2))
if __name__=='__main__':main()
