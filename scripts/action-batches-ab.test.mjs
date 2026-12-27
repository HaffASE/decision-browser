import assert from 'node:assert/strict';
import { test } from 'node:test';
import { decide } from './action-batches-ab.mjs';
import { buildPlan, startFixture } from './action-batches-fixtures.mjs';

test('fixed coverage, balanced measured arms and independent fault trials', () => {
  const plan=buildPlan('full',27122026);
  assert.deepEqual(buildPlan('full',27122026),plan);
  assert.notDeepEqual(buildPlan('full',1),plan);
  assert.equal(buildPlan('smoke',1).length,43);
  const stages=Object.groupBy(plan,p=>p.stage);
  assert.equal(stages.warmup.length,128);
  assert.equal(stages.measure.length,1280);
  assert.equal(stages.fault.length,55);
  for(const cell of Object.values(Object.groupBy(stages.measure,p=>[p.case,p.a,p.b,p.delayMs]))) {
    assert.equal(cell.length,20);
    assert.equal(cell.filter(p=>p.order==='AB').length,10);
  }
});

const payload=(labels,text='')=>({questions:{action:{criteria:Object.fromEntries(labels.map((s,i)=>['v'+i,s]))}},state:{page:{page:{text}}}});
test('single index, explicit submit and stop on changed public state',()=>{
  const task={goal:'Fill the supplied required fields and save',values:{First:'a',Second:'b'}};
  const options=['Fill "Second"','Fill "First"','UNABLE'];
  assert.equal(decide(task,payload(options)).index,1);
  const group=[...options,'Batch 2 without submitting: Fill "First"; Fill "Second"'];
  const selected=decide(task,payload(group));
  assert.equal(selected.response.answers.action.choice,'v3');
  assert.equal(selected.code,'batch');
  assert.throws(()=>decide(task,payload([...options,'Batch 2 without submitting: Fill "Second"; Fill "First"'])));
  assert.equal(decide(task,payload(group,'Review required')).code,'unable');
  assert.equal(decide(task,payload(['Click "Save"','DONE'])).code,'submit');
  assert.throws(()=>decide(task,payload(['DONE'])));
});

test('profile exercises one premature DONE and a fresh explicit decision',()=>{
  const task={goal:'Complete the local profile'};
  const menu=payload(['Submit "Confirm profile"','DONE']);
  assert.equal(decide(task,menu,false).code,'done');
  assert.equal(decide(task,menu,true).code,'submit');
});

test('server rejects wrong fields and duplicate saves even with a valid receipt',async()=>{
  for (const forms of [['f0=entry0&f1=entry1'],['f0=entry0&f1=entry1','f0=entry0&f1=entry1'],['f0=entry1&f1=entry0']]) {
    const effects=[];
    const fixture=await startFixture('F2',e=>effects.push(e));
    let ok;
    try {
      for (const body of forms) {
        const response=await fetch(fixture.task.start_url,{method:'POST',body});
        await response.text();
      }
    } finally {ok=await fixture.finish();}
    assert.equal(ok,forms.length===1 && forms[0].startsWith('f0=entry0'));
    assert.equal(effects.length,forms.length);
  }
});

test('filter checks distinguish checked from merely present',async()=>{
  const fixture=await startFixture('G4',()=>{});
  try {
    const selectors=fixture.task.checks.map(c=>c.target);
    for(const id of ['f0','f3','f4']) {
      assert(selectors.includes('#'+id));
      assert(selectors.includes('#'+id+':checked'));
    }
    assert.equal(decide(fixture.task,payload(['Select "North" for "Region"','Check "Available"'])).code,'check');
  } finally {await fixture.finish();}
});
