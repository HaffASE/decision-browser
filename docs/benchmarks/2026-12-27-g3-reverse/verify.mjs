// Replay the controlled failure separately from release qualification.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { summarizeUi, verify } from '../../../scripts/verify-action-readiness.mjs';

const path = p => fileURLToPath(new URL(p,import.meta.url));
const read = p => readFileSync(path(p),'utf8');
const json = p => JSON.parse(read(p));
const rows = p => read(p).trimEnd().split('\n').map(JSON.parse);
const sha = p => createHash('sha256').update(readFileSync(path(p))).digest('hex');
const A = '34b1315430dcac6f2e4060bf8ddf06321b2eb8b7';
const original = '301881bb4b8a8c635380d696ec408fb9f0e4b43d';
const fixed = 'e8f4730b5d8fd1973a376066162240c5d2eda292';
const historical = '76ae8a4d6da8b65c06a300ff598a91a335efe9a8';
const manifests = {
  macos:'24e6a468aac32b0b9f4059e3c2879a20bfe94cb2d59708652a21675e61ae6171',
  linux:'702b10b69547b58420c36d844861f1d3f857687949bb63899bde45195d54eb93',
};

const scripts = '../../../scripts/';
assert.equal(sha('checks.json'),'ef81eee9f076a2b9a430dc957d159860bb428a77ebde23a703bd51c74bba7565');
const checks = json('checks.json');
assert.equal(checks.candidate,fixed);
assert.deepEqual(checks.rust,{
  macos:{passed:667,failed:[]},
  linux:{passed:666,failed:['navigation_reveal_rechecks_the_link_and_requires_a_new_click_decision']},
});
for (const [key,count] of Object.entries({required:8,readLedger:6,race:20,timing:3,safety:13,node:16,probe:5})) {
  assert.equal(checks.passedOnBoth[key].length,count);
  assert.equal(new Set(checks.passedOnBoth[key]).size,count);
}
const builds = json('diagnostic/builds.json');
const mac = json('macos/frozen.json');
const injectedDriver = '97a2e65539584cd659c661bf720601f723937e4962dab9025dbe5a361b1e7150';
const witness = 'a780aedaf03613d7e856f5bcae558e94eac7952ff56f6cb2356fbf38ce03ba71';
assert.equal(sha(scripts+'instrument-g3-poll.mjs'),'57bb96ed414abb03a67f836c9328e88803d40573ad974f33d21dfa0820edb996');
for (const key of ['before','cutoff-before','fault-before','delay-old-0','delay-old-35','delay-new-0','delay-new-35']) {
  const dir = 'diagnostic/'+key;
  const m = json(dir+'/manifest.json');
  const summary = verify(path(dir));
  const injected = key.startsWith('delay-');
  const clean = key==='before';
  const after = key.startsWith('delay-new-');
  assert.equal(m.mode,'smoke');
  assert.deepEqual(m.cases,['G3-reverse']);
  assert.equal(m.pairs,clean?20:4);
  assert.deepEqual(m.source,{A,B:after?fixed:original});
  const B = clean ? json('../2026-12-27-action-readiness-p1/macos/builds.json').B : builds[key].binary;
  assert.deepEqual(m.sha256,{...mac.sha256,B,driver:injected?injectedDriver:mac.sha256.driver});
  assert.equal(summary.passed,clean || after);
  const attempts = rows(dir+'/attempts.jsonl');
  const events = rows(dir+'/events.jsonl');
  const calls = rows(dir+'/calls.jsonl');
  if (injected) {
    assert.equal(builds[key].witness,witness);
    assert.equal(sha(dir+'/delays.jsonl'),witness);
    assert.deepEqual(rows(dir+'/delays.jsonl'),attempts.map(({id,side})=>({id,side,fired:side==='B'})));
  }
  const failures = [];
  let bothCancelled = 0;
  for (const r of attempts) {
    const failed = !clean && !after && r.side==='B';
    const trace = events.filter(e=>e.id===r.id).map(e=>e.kind);
    const observed = calls.filter(c=>c.id===r.id);
    assert.equal(trace.filter(v=>v==='fill').length,1);
    assert.equal(r.success,!failed);
    assert.equal(r.usage,observed.length);
    assert.equal(r.usage,failed ? 1 : r.side==='A' ? 3 : 2);
    if (failed) {
      assert.deepEqual(trace.filter(v=>v.endsWith('-start')),['get1-start','get2-start']);
      const second = trace.includes('get2-cancel') ? 'get2-cancel' : 'get2-end';
      assert.deepEqual(trace.filter(v=>/-(end|cancel)$/.test(v)).sort(),['get1-cancel',second]);
      if (second==='get2-cancel') bothCancelled++;
      assert.equal(observed[0].choice,'fill');
      failures.push('Failure '+r.id+' outcome_unknown action_outcome_unknown browser:input_may_have_been_dispatched browser:input_phase=completed browser:stage=action_settlement code=ui_settlement_failed');
    } else {
      assert(trace.indexOf('get2-end')>=0 && trace.indexOf('get1-end')>trace.indexOf('get2-end'));
      if (r.side==='B') assert(observed[1].useful);
    }
  }
  assert.equal(bothCancelled,({'cutoff-before':4,'delay-old-0':3})[key]??0);
  if (failures.length) assert.deepEqual(read(dir+'/failures.txt').trimEnd().split('\n'),failures);
  console.log(dir,summary.attempts,'attempts,',failures.length,'expected failures');
}

const rejected = [];
for (const [os,digest] of Object.entries(manifests)) {
  const base = os+'/frozen.json';
  const m = json(base);
  assert.equal(sha(base),digest);
  assert.deepEqual(m.source,{A,B:fixed});
  assert.equal(m.platform,os==='linux'?'linux':'darwin');
  const binaries = json(os+'/builds.json');
  const reference = json('../2026-12-27-action-readiness-p1/'+os+'/builds.json');
  assert.equal(binaries.lockfile,sha('../../../Cargo.lock'));
  for (const k of ['chrome','A','uiA','uiHistorical','lockfile']) assert.equal(binaries[k],reference[k]);
  for (const k of ['chrome','A','B']) assert.equal(binaries[k],m.sha256[k]);
  for (const [key,name] of Object.entries({driver:'action-readiness-ab',fixtures:'action-readiness-fixtures',verifier:'verify-action-readiness'})) {
    assert.equal(m.sha256[key],sha(scripts+name+'.mjs'));
  }
  for (const mode of ['pilot','overhead','aa','smoke','g3','ab']) {
    const dir = os+'/'+mode;
    const g3 = mode==='g3';
    const control = ['pilot','overhead','aa'].includes(mode);
    const summary = verify(path(dir),mode==='ab'?path(base):undefined);
    const actual = json(dir+'/manifest.json');
    assert.deepEqual(actual.source,{A,B:control?A:fixed});
    assert.deepEqual(actual.sha256,{...m.sha256,B:control?binaries.A:binaries.B});
    for (const key of ['arch','platform','node','rust','chrome','limits']) assert.deepEqual(actual[key],m[key]);
    assert.equal(summary.mode,g3?'smoke':mode);
    if (g3) {
      assert.deepEqual(actual.cases,['G3-reverse']);
      assert.equal(actual.pairs,20);
      if (summary.byCase['G3-reverse'].B.firstUseful!==20) rejected.push(dir+' missing first result');
    } else if (mode==='smoke') {
      assert.deepEqual(actual.cases,m.cases);
      assert.equal(actual.pairs,1);
    }
    if (!summary.passed) rejected.push(dir+' '+summary.failures.join(', '));
    const sum = (side,k)=>Object.values(summary.byCase).reduce((n,r)=>n+r[side][k],0);
    if (mode==='pilot') {
      console.log(dir,summary.attempts,'A attempts, calls',sum('A','http'));
      continue;
    }
    console.log(dir,summary.attempts,'attempts, calls',sum('A','http'),'→',sum('B','http'),'first useful',sum('A','firstUseful'),'→',sum('B','firstUseful'));
  }
  for (const control of ['historical','current']) {
    const r = json(os+'/'+control+'.json');
    const old = control==='historical';
    assert.equal(r.chrome_version,m.chrome);
    assert.equal(r.baseline_executable_sha256,old?binaries.uiHistorical:binaries.uiA);
    assert.equal(r.candidate_executable_sha256,binaries.uiB);
    assert.deepEqual([...new Set(r.baseline_source_revisions)],[old?historical:A]);
    assert.deepEqual([...new Set(r.candidate_source_revisions)],[fixed]);
    const paired = summarizeUi(r);
    if (old) {
      for (const [key,{browser,task}] of Object.entries(paired.byCase)) {
        if (task.B.p50/task.A.p50>1.05) rejected.push(os+' old UI task '+key);
        if (['autocomplete','delayed_menu'].includes(key) && browser.B.p50/browser.A.p50>0.9) rejected.push(os+' old UI browser '+key);
      }
      if (!r.summary.passed) rejected.push(os+' historical');
    } else if (!paired.passed) rejected.push(os+' current UI');
    console.log(os,control,r.samples.length,'UI samples');
  }
  const traces = json(os+'/trace.json');
  assert.deepEqual(traces.map(t=>t.case),['F1','F2-0','F2-120','F3','G4','N3','timer250','timer450','timer750']);
  for (const t of traces) {
    const events = t.timeline_us;
    assert.deepEqual(events[0],['dispatch',0]);
    assert(events.every(([,us],i)=>Number.isSafeInteger(us) && (!i || us>=events[i-1][1])));
    const times = name => t.timeline_us.filter(([phase])=>phase===name).map(([,us])=>us);
    assert.deepEqual(times('dispatch'),[0]);
    assert.equal(times('read').length,1);
    const fast = t.case.startsWith('F');
    const start = [...times('fresh'),...times('serve_until')];
    assert.equal(times('serve_until').length,times('fresh_from').length);
    assert.equal(start.length,fast?0:2);
    assert.equal(times('input').length,fast?1:0);
    if (fast) {
      assert(times('read')[0]>=150000);
      assert(times('resume').some(us=>us<times('read')[0]));
    } else {
      assert(start[1]-start[0]>=150000 && times('read')[0]-start[1]>=150000);
    }
    assert.equal(t.first_useful,t.case!=='timer750');
  }
  const reading = i => traces[i].timeline_us.find(([name])=>name==='read')[1];
  assert(Math.abs(reading(1)-reading(2))<=50000);
  const log = read(os+'/timings.txt');
  const raw = JSON.parse(log.match(/^F2 raw (.+)$/m)[1].replaceAll('ms',''));
  const medians = raw.map(a=>{
    assert.equal(a.length,5);
    assert(a.every(n=>Number.isFinite(n)&&n>=150));
    return a.sort((a,b)=>a-b)[2];
  });
  assert.equal(medians.length,4);
  const values = line => [...line.matchAll(/=([\d.]+)ms/g)].map(m=>Number(m[1]));
  assert.deepEqual(values(log.match(/^F2 n=5 median .+$/m)[0]),medians);
  assert(Math.abs(medians[0]-medians[1])<=50 && medians[2]>=300 && medians[3]>medians[1]);
  const pending = values(log.match(/^G4=.+$/m)[0]);
  assert.equal(pending.length,2);
  assert(pending.every(ms=>ms>=300));
  const independent = [...log.matchAll(/ independent=([\d.]+)ms/g)];
  assert.equal(independent.length,2);
  assert(independent.every(m=>Number(m[1])>=150));
  console.log(os,'timing and trace checks complete');
}
if (rejected.length) {
  console.error('BLOCKED',rejected);
  process.exitCode = 1;
} else console.log('Paired browser checks passed.');
