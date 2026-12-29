import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';
import { appendFileSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { buildPlan, limits } from './action-batches-fixtures.mjs';
import { checkArm, finalize, summarize, verify } from './verify-action-batches-ab.mjs';

const digest = path => createHash('sha256').update(readFileSync(new URL(path, import.meta.url))).digest('hex');

function sample(phase = 'smoke') {
  const seed = 27122026;
  const plan = buildPlan(phase, seed);
  const m = {
    seed, plan, phase, platform:'darwin', arch:'arm64', node:process.version, chrome:'Chromium 141.1.2.3',
    run_id:randomUUID(), revision:'a'.repeat(40), dirty:false, model:'nimble-latest', policy:'task_scope',
    pollMs:25, limits, sha256:{
      binary:'b'.repeat(64), chrome:'c'.repeat(64), driver:digest('./action-batches-ab.mjs'),
      fixtures:digest('./action-batches-fixtures.mjs'), verifier:digest('./verify-action-batches-ab.mjs'),
      cases:digest('../fixtures/cases.json'), workflows:digest('../fixtures/workflows.html'),
    },
  };
  const starts = [], rows = [], events = [];
  for (const p of plan) for (const arm of p.order) {
    const name = p.case, mode = arm === 'A' ? p.a : p.b;
    const base = {id:rows.length+1,pair_id:p.pair_id,arm,mode,case:name};
    starts.push({...base, started_at:new Date().toISOString()});
    const n = Number(name[1]);
    const fault = p.stage === 'fault';
    const grouped = fault ? arm === 'B' : name[0] === 'F' ? mode !== 'strict' : name[0] === 'G' && mode === 'mixed';
    const selected = Number(grouped);
    const planned = grouped ? (fault ? (name === 'D6' ? 3 : 2) : Math.min(n,5)) : 0;
    const unknown = name === 'D3' || (grouped && ['D4','D5'].includes(name));
    const effects = ['save','stage1','stage2','stage3','stage4','stage5','category','cancellation','search',
      'property','profile','increment','cancel','disconnect','autosave'];
    const controls = {
      C1: 'fill submit save', C2: 'fill',
      C3: 'submit stage1 click stage2 select check submit stage3 select submit stage4 submit stage5',
      C4: mode === 'off' ? 'category cancellation search property' : 'category cancellation click search property',
      C5: mode === 'off' ? 'fill fill select done profile' : 'fill fill select done submit profile',
      C6: 'submit increment submit increment submit increment', C7: 'fill',
    };
    const log = controls[name]?.split(' ') ?? (grouped ? ['batch'] : []);
    if (name.startsWith('F')) log.push(...Array(n-planned).fill('fill'),'submit','save');
    if (name.startsWith('G') && !grouped) log.push(...['check', ...Array(n===2 ? 0 : 2).fill('select'), ...(n===3 ? [] : ['check'])]);
    if (fault) {
      if (!grouped) log.push(name === 'D6' ? 'check' : 'fill');
      if (n>=3 && n<=5) log.push(['cancel','disconnect','autosave'][n-3]);
      if (!grouped && !unknown) log.push('unable');
    }
    const calls = log.filter(code=>!effects.includes(code)).length;
    if (name==='D3') log.push('cancel_task','cancel_ack','terminal_snapshot');
    const steps = {C1:2,C2:1,C3:10,C4:5,C5:4,C6:3,C7:1}[name] ?? (fault?1:n+Number(name[0]==='F'));
    const elapsedMs = 500 + p.delayMs * calls;
    rows.push({...base,selected,offered:selected,planned,confirmed:fault?0:planned,stopped:fault?selected:0,elapsedMs,totalMs:elapsedMs+10,
      artifactMs:fault?null:1,providerMs:calls*(p.delayMs+0.4),calls,steps,
      usageCalls:calls,forms:Number(name==='C4'),input_bytes:123*calls,output_bytes:45*calls,terminal:unknown?'outcome_unknown':fault?'verification_failed':'verified',
      reason:unknown?'action_outcome_unknown':fault?'verification_failed':null,cleanup:true,artifact:!fault,oracle:true,valid:true});
    for (const [i,code] of log.entries()) {
      const kind = effects.includes(code) ? 'effect' : ['cancel_task','cancel_ack','terminal_snapshot'].includes(code) ? 'rpc' : 'decision';
      events.push({id:base.id,seq:i+1,kind,code,index:kind==='decision'?1:null,ms:i+1});
    }
  }
  return [m, starts, rows, events];
}

test('full matrix uses measured pairs, with separate controls and scenario-stratified intervals', () => {
  const {summary} = summarize(...sample('full'));
  assert(summary.passed);
  assert.deepEqual([summary.measured,summary.warmup,summary.fault],[1280,128,55]);
  const fields = summary.results.find(r=>r.key==='strict/fields/F/300');
  assert.equal(fields.pairs, 80);
  assert.equal(fields.savings, 1 - 9/20);
  assert(fields.ci[1] < 0);
  assert.equal(fields.A.elapsedMs.p95, 2600);
  assert.equal(fields.B.elapsedMs.p95, 1400);
});

test('full delayed arms require the configured cumulative wait for every call', () => {
  const data=sample('full');
  const [m,,rows]=data;
  const row=rows.find(r=>m.plan[r.pair_id-1].delayMs===300 && r.calls>1);
  for (const ms of [0,300*(row.calls-1),298*row.calls]) {
    row.providerMs=ms;
    assert.throws(()=>summarize(...data),/missing configured provider delay/);
  }
  row.providerMs=299.5*row.calls;
  assert(rows.some(r=>m.plan[r.pair_id-1].delayMs===300 && r.mode==='off' && !r.calls && !r.providerMs));
  assert(summarize(...data).summary.passed);
});

test('elapsed time covers serial provider work and the span between decisions', () => {
  const [m,,rows,events]=sample('full');
  const row=rows.find(r=>m.plan[r.pair_id-1].delayMs===300 && r.calls===6 && r.case==='F5');
  const pair=m.plan[row.pair_id-1];
  const transcript=events.filter(e=>e.id===row.id);
  const times=[4000,4500,5000,5500,6100,6764,7100];
  transcript.forEach((e,i)=>{e.ms=times[i];});
  Object.assign(row,{totalMs:6048,providerMs:1800,elapsedMs:1});
  assert.throws(()=>checkArm(pair,row,transcript),/shorter than serial provider time/);
  row.elapsedMs=2500;
  assert.throws(()=>checkArm(pair,row,transcript),/shorter than decision span/);
  row.elapsedMs=3300;
  checkArm(pair,row,transcript);
});

test('smoke never claims a confidence interval', () => {
  const {summary} = summarize(...sample());
  assert(summary.passed);
  assert.equal(summary.measured, 32);
  assert.equal(summary.fault, 11);
  assert(summary.results.every(r => r.ci === null));
});

test('reject incomplete, duplicated, rearranged, unsafe or malformed journals', () => {
  const baseline = sample();
  const mutations = {
    'misordered stages': (_,s,r,e) => {
      const i=e.findIndex(x=>x.code==='stage1');
      [e[i].code,e[i+1].code]=[e[i+1].code,e[i].code];
      [e[i].kind,e[i+1].kind]=[e[i+1].kind,e[i].kind];
      [e[i].index,e[i+1].index]=[e[i+1].index,e[i].index];
    },
    'no rail submit': (_,s,r,e) => {e[e.findIndex(x=>x.code==='stage1')-1].code='done';},
    'wrong filter': (_,s,r,e) => {e.find(x=>x.id===r.find(a=>a.case==='G3'&&a.arm==='A').id).code='select';},
    'wrong profile steps': (_,s,r) => {r.find(a=>a.case==='C5').steps++;},
    'extra admission': (_,s,r) => {r.find(a=>a.case==='C3').forms++;},
    'missing confirmation': (_,s,r) => {r.find(a=>a.case==='C4').forms=0;},
    'wrong fault classification': (_,s,r) => Object.assign(r.find(a=>a.case==='D5'&&a.arm==='B'),
      {terminal:'verification_failed',reason:'verification_failed'}),
    'wrong hash': m => {m.sha256.driver = '0'.repeat(64);},
    'missing pair': m => {m.plan.pop();},
    'swapped order': m => {m.plan[0].order = [...m.plan[0].order].reverse().join('');},
    'orphan start': (_,s) => s.push(s[0]),
    'removed timeout': (_,s,r) => r.pop(),
    'duplicate row': (_,s,r) => {r[1] = r[0];},
    'wrong calls': (_,s,r) => r[0].usageCalls++,
    'fault without input': (_,s,r) => {r.find(a=>a.case==='D2').steps=0;},
    'missing fault decision': (_,s,r) => {r.find(a=>a.case==='D1'&&a.arm==='B').selected=0;},
    'missing cancellation': (_,s,r,e) => e.splice(e.findIndex(x=>x.code==='cancel_task'),3),
    'missing acknowledgement': (_,s,r,e) => e.splice(e.findIndex(x=>x.code==='cancel_ack'),2),
    'late acknowledgement': (_,s,r,e) => {
      const i=e.findIndex(x=>x.code==='cancel_ack');
      [e[i].code,e[i+1].code]=[e[i+1].code,e[i].code];
    },
    'page effect as acknowledgement': (_,s,r,e) => {e.find(x=>x.code==='cancel_ack').kind='effect';},
    'ack before request': (_,s,r,e) => {
      const i=e.findIndex(x=>x.code==='cancel_task');
      [e[i].code,e[i+1].code]=[e[i+1].code,e[i].code];
    },
    'out-of-range local index': (_,s,r,e) => {e.find(x=>x.kind==='decision').index=26;},
    'unknown count': (_,s,r) => {r[0].calls = null;},
    'missing oracle': (_,s,r) => {delete r[0].oracle;},
    'false success': (_,s,r) => {r[0].oracle = false;},
    'incomplete cleanup': (_,s,r) => {r[0].cleanup = false;},
    'missing artifact': (_,s,r) => {r[0].artifact = false;},
    'partial batch': (_,s,r) => r.find(a=>a.selected).confirmed--,
    'skipped step': (_,s,r) => r[0].steps--,
    'secret': (_,s,r,e) => {e[0].value = 'forbidden';},
    'duplicate POST': (_,s,r,e) => e.push(e.find(x=>x.code === 'save')),
    'no submit decision': (_,s,r,e) => {e.find(x=>x.code === 'submit').code = 'done';},
    'wrong operation': (_,s,r,e) => {e.find(x=>x.code === 'stage1').code = 'stage2';},
    'unknown response': (_,s,r,e) => {e[0].code = 'invalid';},
  };
  for (const [label,mutate] of Object.entries(mutations)) {
    const data = structuredClone(baseline);
    mutate(...data);
    assert.throws(() => summarize(...data), undefined, label);
  }
});

test('verify on disk rebuilds all derived evidence and checks raw journal bytes', t => {
  const dir = mkdtempSync(join(tmpdir(),'action-pairs-'));
  t.after(()=>rmSync(dir,{recursive:true,force:true}));
  const [m,...rows] = sample();
  writeFileSync(join(dir,'manifest.json'),JSON.stringify(m));
  for (const [i,name] of ['starts','attempts','events'].entries()) {
    writeFileSync(join(dir,name+'.jsonl'),rows[i].map(r=>JSON.stringify(r)).join('\n')+'\n');
  }
  assert(finalize(dir).passed);
  assert(verify(dir).passed);
  for (const name of ['report.md','pairs.csv','summary.json','SHA256SUMS','manifest.json']) {
    const path = join(dir,name);
    const prior = readFileSync(path);
    appendFileSync(path,'\n');
    assert.throws(()=>verify(dir), /mismatch/);
    writeFileSync(path,prior);
  }
});
