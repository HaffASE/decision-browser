import assert from 'node:assert/strict';
import { test } from 'node:test';
import { cancelActiveTask, decide, runPlan } from './action-batches-ab.mjs';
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

const payload=(labels,text='')=>({questions:{action:{criteria:Object.fromEntries(labels.map((s,i)=>['c'+i,s]))}},state:{page:{page:{text}}}});
test('single index, explicit submit and stop on changed public state',()=>{
  const task={goal:'Fill the supplied required fields and save',values:{First:'a',Second:'b'}};
  const options=['Fill "Second"','Fill "First"','UNABLE'];
  assert.equal(decide(task,payload(options)).index,1);
  const group=[...options,'Batch 2 without submitting: Fill "First"; Fill "Second"'];
  const selected=decide(task,payload(group));
  assert.equal(selected.response.answers.action.choice,'c3');
  assert.equal(selected.code,'batch');
  assert.throws(()=>decide(task,payload([...options,'Batch 2 without submitting: Fill "Second"; Fill "First"'])));
  assert.equal(decide(task,payload(group,'Review required')).code,'unable');
  assert.equal(decide(task,payload(['Click "Save"','DONE'])).code,'submit');
  assert.throws(()=>decide(task,payload(['DONE'])));
});

test('log the local cN wire index even when criteria are lexicographically ordered',()=>{
  const task={goal:'Increase the counter'};
  const menu=payload([...Array(10).fill('UNABLE'),'Click "Increase"']);
  const action=menu.questions.action;
  action.criteria=Object.fromEntries(Object.entries(action.criteria).sort());
  assert.equal(Object.keys(action.criteria)[2],'c10');
  const answer=decide(task,menu);
  assert.equal(answer.index,10);
  assert.equal(answer.response.answers.action.choice,'c10');
  assert.equal(answer.response.answers.action.probabilities.c10,1);
  for (const key of ['v0','c01','c2','c26']) {
    action.criteria={c0:'UNABLE',[key]:'Click "Increase"'};
    assert.throws(()=>decide(task,menu),/choice key/);
  }
  assert.equal(decide(task,payload([...Array(25).fill('UNABLE'),'Click "Increase"'])).index,25);
  assert.throws(()=>decide(task,payload(['Click "Increase"',...Array(26).fill('UNABLE')])),/choice count/);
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

test('D3 holds the input response until release and unblocks on cleanup',async()=>{
  for (const cleanup of [false,true]) {
    const fixture=await startFixture('D3',()=>{});
    let responded=false;
    const response=fetch(fixture.task.start_url+'cancel',{method:'POST',headers:{connection:'close'}}).then(async r=>{
      responded=true;
      assert(r.ok);
      await r.text();
    });
    try {
      await fixture.cancelSignal;
      await new Promise(resolve=>setTimeout(resolve,30));
      assert.equal(responded,false);
      if (!cleanup) {
        fixture.releaseCancel();
        await response;
      }
    } finally {assert(await fixture.finish());}
    await response;
  }
});

test('D3 journals an acknowledgement only for the matching active cancellation',async()=>{
  const active={run_id:'run-test',terminal:'running',reason:'cancelled',timings:{}};
  for (const change of [null,{run_id:'other'},{terminal:'cancelled'},{reason:null},{timings:null},{timings:{total:0}}]) {
    const events=[];
    const tool=async(name,args)=>{
      assert.equal(name,'cancel_task');
      assert.deepEqual(args,{run_id:active.run_id});
      return {result:{...active,...change}};
    };
    const pending=cancelActiveTask(tool,active.run_id,(...args)=>events.push(args));
    if (change) await assert.rejects(pending,/active task/);
    else await pending;
    assert.deepEqual(events,change ? [['rpc','cancel_task',null]] :
      [['rpc','cancel_task',null],['rpc','cancel_ack',null]]);
  }
});

test('replay each journaled arm before starting the next input',async()=>{
  const plan=buildPlan('smoke',27122026);
  for (const issue of ['sequence','steps','unexpected success',null]) {
    const fault=issue==='unexpected success';
    const pair=plan.find(p=>p.case===(fault?'D1':'C2'));
    const journal={starts:[],events:[],attempts:[]};
    const append=(name,entry)=>journal[name].push(entry);
    const inputs=[];
    const pending=runPlan({},[pair],append,async(_,p,arm,id,ports,write)=>{
      inputs.push(arm);
      const keys={id,pair_id:p.pair_id,arm,mode:arm==='A'?p.a:p.b,case:p.case};
      write('starts',{...keys,started_at:new Date().toISOString()});
      const selected=Number(fault && arm==='B');
      const codes=fault ? (selected?['batch']:['fill','unable']) : [issue==='sequence'?'click':'fill'];
      codes.forEach((code,i)=>write('events',{id,seq:i+1,kind:'decision',code,index:0,ms:i+1}));
      const row={...keys,elapsedMs:5,totalMs:7,artifactMs:fault?null:1,providerMs:1,
        calls:codes.length,steps:issue==='steps'?2:1,input_bytes:10,output_bytes:10,
        usageCalls:codes.length,forms:0,terminal:'verified',reason:null,cleanup:true,artifact:!fault,
        oracle:true,offered:selected,selected,planned:2*selected,confirmed:0,stopped:selected,valid:true};
      write('attempts',row);
      return row;
    });
    if (issue) {
      await assert.rejects(pending,{message:'invalid arm 1 ('+pair.case+'/'+pair.order[0]+'), stopping before next input'});
    } else await pending;
    const expected=issue?[pair.order[0]]:[...pair.order];
    assert.deepEqual(inputs,expected);
    for (const name of ['starts','attempts']) assert.deepEqual(journal[name].map(r=>r.arm),expected);
    assert.deepEqual(journal.events.map(e=>e.id),journal.attempts.flatMap(r=>Array(r.calls).fill(r.id)));
  }
});
