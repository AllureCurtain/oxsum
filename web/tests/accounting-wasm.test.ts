/** New protocol vectors exported from actual Cala effects; keep historical fixtures unchanged. */
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const folder=process.env.OXSUM_VERIFY_WASM_DIR ? pathToFileURL(resolve(process.env.OXSUM_VERIFY_WASM_DIR)+"/") : new URL("../../crates/web/verify-wasm/",import.meta.url);
const wasm=await import(new URL("verify_wasm.js",folder).href);
await wasm.default({module_or_path:await readFile(new URL("verify_wasm_bg.wasm",folder))});
const fixture=JSON.parse(await readFile(new URL("fixtures/cala/accounting-period.json",import.meta.url),"utf8"));
const json=JSON.stringify;
const exportJson=json(fixture.export);
const origin=fixture.export.seal.ledger;
const head=json(fixture.export.head);
const good=(value:string)=>assert.equal(JSON.parse(value).ok,true,value);
const bad=(action:()=>string)=>{try {assert.equal(JSON.parse(action()).ok,false);} catch(error) {if(error instanceof assert.AssertionError) throw error;}};

test("actual Cala event and full period history have the same browser verdict",()=>{
  const row=fixture.page.entries[0];
  good(wasm.verifyAccountingEvidence(json(row.entry.record),origin,fixture.customer,row.contentHash,json(row.proof),json(fixture.page.head)));
  good(wasm.verifyAccountingEvent(json(row.entry),origin,fixture.customer,row.contentHash,json(row.proof),json(fixture.page.head)));
  good(wasm.verifyAccountingEventPage(json(fixture.page),origin,json(fixture.page.head)));
  good(wasm.verifyAccountingPeriod(exportJson,origin,head,json(fixture.history)));
  const attested=JSON.parse(wasm.verifyAccountingPeriod(exportJson,origin,head,null));
  assert.equal(attested.ok,true);
  assert.match(attested.detail,/not recomputed/);
});

test("omitted, foreign, tampered and unknown-version evidence fails in WASM",()=>{
  bad(()=>wasm.verifyAccountingPeriod(exportJson,origin,head,"[]"));
  bad(()=>wasm.verifyAccountingPeriod(exportJson,origin+"/foreign",head,json(fixture.history)));
  const changed=structuredClone(fixture.export);changed.seal.checkpoint[0].settled++;
  bad(()=>wasm.verifyAccountingPeriod(json(changed),origin,head,json(fixture.history)));
  changed.seal.protocol="oxsum/accounting-period-seal/v999";
  bad(()=>wasm.verifyAccountingPeriod(json(changed),origin,head));
  const row=structuredClone(fixture.page.entries[0]);row.entry.facts.description+=" changed";
  bad(()=>wasm.verifyAccountingEvent(json(row.entry),origin,fixture.customer,row.contentHash,json(row.proof),json(fixture.page.head)));
  row.entry.protocol="oxsum/accounting-evidence/v999";
  bad(()=>wasm.verifyAccountingEvent(json(row.entry),origin,fixture.customer,row.contentHash,json(row.proof),json(fixture.page.head)));
  const page=structuredClone(fixture.page);page.entries=[];
  bad(()=>wasm.verifyAccountingEventPage(json(page),origin,json(fixture.page.head)));
});
