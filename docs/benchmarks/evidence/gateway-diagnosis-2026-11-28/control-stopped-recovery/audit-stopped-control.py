"""Read-only snapshot audit for the resource-stopped workload, never a clean pass."""
from collections import Counter
import json
from pathlib import Path
import re
import subprocess

root=Path(__file__).parent
run=root/'control-matrix/27-legacy-p2-80-uniform-1'
recovery=root/'control-stopped-recovery'
accounts=json.loads((root/'control-matrix/customer-map.json').read_text())
def rows(path):
 # PostgreSQL json_agg of composite rows may include line breaks within one object.
 value=path.read_text(); decoder=json.JSONDecoder(); result=[]; offset=0
 while offset<len(value):
  while offset<len(value) and value[offset].isspace():offset+=1
  if offset==len(value):break
  item,offset=decoder.raw_decode(value,offset);result.append(item)
 return result
def save(name,value):
 path=recovery/'audit-final'/name
 path.parent.mkdir(exist_ok=True)
 with path.open('x') as f:json.dump(value,f,indent=2);f.write('\n')
# Read ledger projections and descriptions without opening/bootstrapping wallets.
queries=['BEGIN READ ONLY;','SET LOCAL statement_timeout=30000;']
for a in accounts:
 assert re.fullmatch('[a-f0-9]+',a['tenant'])
 s='"ledger_'+a['tenant']+'"'
 queries.append(f'''SELECT json_build_object('customer_id','{a['id']}','balances',(SELECT json_agg(v) FROM (SELECT a.path,p.layer,sum(CASE WHEN p.direction='C' THEN p.amount_minor ELSE -p.amount_minor END)::bigint AS credit_net FROM {s}.postings p JOIN {s}.accounts a USING(account_index) GROUP BY a.path,p.layer)v),'unbalanced_entries',(SELECT count(*) FROM (SELECT entry_id,currency,layer FROM {s}.postings GROUP BY entry_id,currency,layer HAVING SUM(CASE WHEN direction='D' THEN amount_minor ELSE -amount_minor END)<>0)v),'settlements',(SELECT coalesce(json_agg(json_build_object('entry_id',e.entry_id,'description',e.description,'wallet_delta',(SELECT coalesce(sum(CASE WHEN p.direction='C' THEN p.amount_minor ELSE -p.amount_minor END),0) FROM {s}.postings p JOIN {s}.accounts a USING(account_index) WHERE p.entry_id=e.entry_id AND p.layer='settled' AND a.path IN ('Liabilities:Wallet','Equity:Promo','Equity:Bonus','Liabilities:CreditLine')),'income_delta',(SELECT coalesce(sum(CASE WHEN p.direction='C' THEN p.amount_minor ELSE -p.amount_minor END),0) FROM {s}.postings p JOIN {s}.accounts a USING(account_index) WHERE p.entry_id=e.entry_id AND p.layer='settled' AND a.path='Income:Usage'))),'[]') FROM {s}.entries e WHERE description LIKE '%"charged":%')); ''')
queries.append('COMMIT;')
ledger=recovery/'recovered-ledger-postings.ndjson'
if not ledger.exists():
 with ledger.open('x') as output:
  subprocess.run(['docker','exec','-i','oxsum-postgres-1','psql','-X','-A','-t','-q','-U','postgres','-d','oxsum_baseline_recovery_238d1864e2_27','-v','ON_ERROR_STOP=1'],input='\n'.join(queries),text=True,stdout=output,check=True,timeout=120)
operations={x['operation_id']:x for x in rows(recovery/'recovered-operations.ndjson')}
usages={x['request_id']:x for x in rows(recovery/'recovered-usage.ndjson')}
settlements={};customer_checks=[];ledger_errors=[]
for x in rows(ledger):
 total=0
 for e in x['settlements']:
  d=json.loads(e['description']);oid=d.get('request')
  if oid:
   if oid in settlements:ledger_errors.append('duplicate settlement for '+oid)
   settlements[oid]={'entry_id':e['entry_id'],'customer_id':x['customer_id'],'description':d,'wallet_delta':e['wallet_delta'],'income_delta':e['income_delta']};total+=d['charged']
   if e['wallet_delta']!=-d['charged'] or e['income_delta']!=d['charged']:ledger_errors.append('posting charge mismatch for '+oid)
 b={ (v['path'],v['layer']):v['credit_net'] for v in x['balances']}
 pools=['Liabilities:Wallet','Equity:Promo','Equity:Bonus','Liabilities:CreditLine']
 settled=sum(b.get((p,'settled'),0) for p in pools)
 reserved=-sum(b.get((p,'pending'),0) for p in pools)
 ok=x['unbalanced_entries']==0 and reserved==0 and settled==1000000000-total
 customer_checks.append({'customer_id':x['customer_id'],'settled_minor':settled,'reserved_minor':reserved,'recorded_settlement_minor':total,'unbalanced_entries':x['unbalanced_entries'],'passed':ok})
request_checks=[]
for phase in ['warmup','measured']:
 for r in rows(run/f'{phase}-requests.ndjson'):
  if r['outcome']!='completed':continue
  oid=r['operation_id'];o=operations.get(oid,{});u=usages.get(oid,{});s=settlements.get(oid,{})
  ok=o.get('state')=='succeeded' and o.get('charged_minor')==192 and u.get('charged_minor')==192 and s.get('description',{}).get('charged')==192 and s.get('customer_id')==accounts[r['customer']]['id']
  request_checks.append({'request_id':r['request_id'],'operation_id':oid,'phase':phase,'expected_minor':192,'operation_minor':o.get('charged_minor'),'usage_minor':u.get('charged_minor'),'ledger_minor':s.get('description',{}).get('charged'),'passed':ok})
errors=[]
for oid,o in operations.items():
 u=usages.get(oid,{});s=settlements.get(oid,{})
 if not ((o['customer_id'] or o['organization_id'])==s.get('customer_id') and u.get('tenant_id')==s.get('customer_id','').replace('-','') and u.get('entry_id')==s.get('entry_id') and o['state'] in ['succeeded','failed','cancelled','timed_out'] and o['charged_minor']==u.get('charged_minor')==s.get('description',{}).get('charged')):errors.append(oid)
measured=rows(run/'measured-requests.ndjson')
protocol=[{'client':{k:r[k] for k in ['index','request_id','operation_id','status','outcome','bytes']},'operation':operations.get(r['operation_id']),'usage':usages.get(r['operation_id']),'ledger':settlements.get(r['operation_id'])} for r in measured if r['outcome']=='protocol_error']
save('completed-request-checks.json',request_checks)
save('customer-checks.json',customer_checks)
save('protocol-errors.json',protocol)
save('financial-audit.json',{'completed_response_checks':len(request_checks),'failed_completed_response_checks':sum(not x['passed'] for x in request_checks),'customers':len(customer_checks),'failed_customer_checks':sum(not x['passed'] for x in customer_checks),'operation_usage_ledger_mismatches':errors,'duplicate_ledger_errors':ledger_errors,'operation_states':dict(Counter(x['state'] for x in operations.values())),'operation_outcomes':dict(Counter(x['outcome_kind'] for x in operations.values())),'recorded_measured_outcomes':dict(Counter(x['outcome'] for x in measured)),'all_closed_operation_count':len(operations),'usage_count':len(usages),'settlement_count':len(settlements),'operation_usage_set_match':set(operations)==set(usages),'operation_ledger_set_match':set(operations)==set(settlements),'scope':'Read-only checks on recovered clone; exact 192-minor check for recorded client completions and all-customer balance/entry conservation. Interrupted or unrecorded deliveries are not relabeled successful; no full clean-path oracle, recovery-free claim or new exported-proof claim.','formal_matrix_pass':False})
result=json.loads((recovery/'audit-final/financial-audit.json').read_text())
print(json.dumps({k:(len(v) if isinstance(v,list) else v) for k,v in result.items()},indent=2))
assert not errors and not ledger_errors and all(x['passed'] for x in request_checks+customer_checks)
assert set(operations)==set(usages)==set(settlements)
