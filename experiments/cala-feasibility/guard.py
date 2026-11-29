#!/usr/bin/env python3
"""Reuse the retained baseline guard for one owned finite subprocess."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import signal
import subprocess
import time

ROOT=Path(__file__).resolve().parents[2]
BASELINE=ROOT.parent/'gateway-baseline/scripts/gateway-diagnostic.py'

def main():
    p=argparse.ArgumentParser();p.add_argument('--output',required=True,type=Path);p.add_argument('--seconds',type=int,default=720);p.add_argument('command',nargs=argparse.REMAINDER);a=p.parse_args()
    a.output.mkdir(parents=True,exist_ok=False)
    spec=importlib.util.spec_from_file_location('baseline_guard',BASELINE);guard=importlib.util.module_from_spec(spec);spec.loader.exec_module(guard)
    first=guard.resources(a.output,'postgres');reason=guard.unsafe(first,first['oom_kill'])
    # Avoid publishing unrelated host process names; retain task/build interference only.
    def redact(sample):
        sample['competing']=[line for line in sample.get('competing','').splitlines() if any(x in line for x in ['cargo','rustc','nextest','oxsum','gateway_baseline'])]
        return sample
    (a.output/'manifest.json').write_text(json.dumps({'guard_sha256':guard.digest(BASELINE),'limits':guard.LIMITS,'wall_seconds':a.seconds,'command':a.command,'initial':redact(first)},indent=2))
    if reason: raise RuntimeError(reason)
    start=time.monotonic();failures=0
    with (a.output/'run.log').open('w') as log,(a.output/'resources.ndjson').open('w') as trace:
        child=subprocess.Popen(a.command,stdout=log,stderr=subprocess.STDOUT,start_new_session=True)
        try:
            while child.poll() is None:
                try:
                    sample=guard.resources(a.output,'postgres');reason=guard.unsafe(sample,first['oom_kill']);failures=0
                except Exception as error:
                    failures+=1;sample={'error':str(error)};reason='missing safety observations' if failures>=2 else None
                elapsed=time.monotonic()-start
                if elapsed>a.seconds:reason='wall-clock budget'
                sample['elapsed_seconds']=elapsed;trace.write(json.dumps(redact(sample))+'\n');trace.flush()
                if reason:break
                time.sleep(3)
        finally:
            if child.poll() is None:
                os.killpg(child.pid,signal.SIGTERM)
                try:child.wait(timeout=10)
                except subprocess.TimeoutExpired:os.killpg(child.pid,signal.SIGKILL);child.wait()
    (a.output/'result.json').write_text(json.dumps({'returncode':child.returncode,'stop':reason,'elapsed_seconds':time.monotonic()-start},indent=2))
    if reason or child.returncode:raise SystemExit(1)
if __name__=='__main__':main()
