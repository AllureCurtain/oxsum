/** Actual Cala exports through the packed SDK, with original JSON tokens. */
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import * as api from 'verify-oxsum-bill';
import { inspect, scopedBill } from './scope.mjs';

const read = name => readFileSync(new URL(`fixtures/cala/${name}.json`, import.meta.url), 'utf8');
const fixture = inspect(read('accounting-period'));
const origin = fixture.get(['export','seal','ledger']);
const head = fixture.token(['export','head']);
const record = path => fixture.token(path);
async function refuses(run) {
  try { assert.equal((await run()).ok, false); }
  catch (error) { if (error instanceof assert.AssertionError) throw error; }
}

test('packed SDK verifies actual Cala bill with externally retained customer and signed origin',async()=>{
  const bill=read('settlement-bundle'), manifest=read('manifest'), head=read('signed-head'), key=read('operator-key');
  assert.equal((await scopedBill(bill,manifest,head,key,api)).ok,true);
  await assert.rejects(scopedBill(bill,inspect(manifest).replace(['organizationId'],'"00000000000000000000000000000000"'),head,key,api));
  const changed=inspect(bill).replace(['entry','protocol'],'"oxsum/accounting-evidence/v999"');
  await assert.rejects(scopedBill(changed,manifest,head,key,api));
});

test('packed SDK verifies full accounting history and refuses omitted, altered or foreign records',async()=>{
  assert.equal((await api.verifyAccountingEventPage(record(['page']),origin,record(['page','head']))).ok,true);
  assert.equal((await api.verifyAccountingPeriod(record(['export']),origin,head,record(['history']))).ok,true);
  const attested=await api.verifyAccountingPeriod(record(['export']),origin,head);
  assert.equal(attested.ok,true);
  assert.match(attested.detail,/not recomputed/);
  await refuses(()=>api.verifyAccountingPeriod(record(['export']),origin,head,'[]'));
  await refuses(()=>api.verifyAccountingPeriod(record(['export']),origin+'/foreign',head,record(['history'])));
  const altered=inspect(record(['export'])).replace(['seal','checkpoint',0,'settled'],'999999999999999999');
  await refuses(()=>api.verifyAccountingPeriod(altered,origin,head,record(['history'])));
  const page=inspect(record(['page'])).replace(['entries'],'[]');
  await refuses(()=>api.verifyAccountingEventPage(page,origin,record(['page','head'])));
});
