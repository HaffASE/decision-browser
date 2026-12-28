// Offline replay. The application, comparison driver and release thresholds
// are independent of this report. A second run checks the previous release.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import {summarizeUi, verify} from '../../../scripts/verify-action-readiness.mjs';

const path = name => fileURLToPath(new URL(name,import.meta.url));
const read = name => readFileSync(path(name),'utf8');
const json = name => JSON.parse(read(name));
const rows = name => read(name).trimEnd().split('\n').map(JSON.parse);
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const sha = name => digest(readFileSync(path(name)));
const ref = '../2026-12-27-g3-reverse/';
const scripts = '../../../scripts/';
const base = '34b1315430dcac6f2e4060bf8ddf06321b2eb8b7';
const prev = 'e8f4730b5d8fd1973a376066162240c5d2eda292';
const profiled = 'e82debcd962dd8c3f3a444d7d00fc43188b40d25';
const candidate = '1235dbf79610e39a2bafd5b1d4bf0d972efbd8ad';
const targets = ['G4','G6','N3'];
const driver = read(scripts+'action-readiness-ab.mjs');
assert.equal(driver.split(base).length,2);
const directDriver = digest(driver.replace(base,prev));
const failed = [];
const pins = {
  'checks.json':'9aa781b3ba0f2b3169567eb5d5fc11eb131d571a2d034b315c5b90300dfefb44',
  'linux/builds.json':'0aa35e96619b46f5bb778a6a05ba629a3aac90c160ebe5ecf02ecb6b5afc805b',
  'macos/builds.json':'e9ce5055a3a8bd0b92ff4065ca830ced79c014573be7cad99d05ec0085e9e6da',
  'linux/trace.json':'31cb469f34624b3a192a330f66b81412a3a93d5eb79f4b18e59fe6b943d80ee4',
  'macos/trace.json':'c897cfeaef8dedca4b884e4c3a33b93cf4b114d1c2d435180686f40fe37cc6a0',
  'linux/timings.txt':'edda42dbef78db137708dbf8f832abc008fac8fabe3e74a0fed1229f29a94c61',
  'macos/timings.txt':'0c7a8ed89b15163a71b503e36d06ab0e57e060cc74e83c5b04ec8501bb5a93e8',
  'linux/frozen.json':'0e0d51188d94e3040177d9443012003529318692b1a87a98551fe1607c226f11',
  'linux/loaded/direct-frozen.json':'b70fd076d254b3020d43b9a4cb3fb1c27a4d2d7ab52a87ce974fb619b59a4e2b',
  'linux/loaded/targets-frozen.json':'2383319afeee21bbdb3e91ba47b293b75b9cad2bb1e1d6dcf29289e78f971ab4',
  'macos/frozen.json':'3ab88382ed6c593fff47dd629ecf86d833bf7df1d931477816a2dd87d48b4114',
  'macos/direct-frozen.json':'9990bfe13e2a2c828c1557b483e8369f90bf1e3570fdd7b30fcc0f92400482da',
  'macos/targets-frozen.json':'2c1af4ff58d5359bac1fd061a5014e5923723949ead07ab851aedaf0fc381be2',
};
for (const [name,hash] of Object.entries(pins)) assert.equal(sha(name),hash,name);
const checks = json('checks.json');
assert.equal(checks.candidate,candidate);
assert.deepEqual(checks.rust,{
  macos:{passed:669,failed:[]},
  linux:{passed:668,failed:['navigation_reveal_rechecks_the_link_and_requires_a_new_click_decision']},
});
assert.deepEqual(checks.initialMacUnderLoad.failed,checks.initialMacUnderLoad.passedOnSeparateRerun);
const required = json(ref+'checks.json').passedOnBoth;
required.race.push('input_snapshot_missing_observer_uses_full_source_for_both_live_scans',
  'input_snapshot_does_not_retry_a_failed_observer');
for (const [key,names] of Object.entries(required)) {
  assert.deepEqual(checks.passedOnBoth[key].toSorted(),names.toSorted());
}

function phases(key, revision, hash) {
  const dir = 'linux/profile-'+key;
  const m = json(dir+'/manifest.json');
  const s = verify(path(dir));
  assert.equal(s.passed,true);
  assert.equal(m.mode,'smoke');
  assert.deepEqual(m.source,{A:base,B:revision});
  assert.deepEqual(m.cases,targets);
  assert.equal(m.pairs,6);
  assert.equal(m.sha256.driver,'b1644e72aa6337dc9df6529da7cdda088e0661b8f12a35e5b219cd77cbf3a3bc');
  const a = json(ref+'linux/frozen.json');
  for (const k of ['A','chrome','fixtures','verifier']) assert.equal(m.sha256[k],a.sha256[k]);
  assert.equal(m.sha256.B,key==='reference'?
    '7b25b5333dea7c8768c943394c348a6c27098d9b780aaf61cc702ea5bcc6453d':
    '78c6eb70fcda5b866373d0326d6f456f49f446ffbeb2839cfa8dc598d69585d3');
  for (const k of ['platform','arch','chrome','node','rust','limits']) assert.deepEqual(m[k],a[k]);
  assert.equal(sha(dir+'/phases.jsonl'),hash);
  const log = rows(dir+'/phases.jsonl');
  const expected = rows(dir+'/attempts.jsonl').filter(t=>t.side==='B');
  assert.deepEqual(log.map(r=>[r.id,r.name]),expected.map(t=>[t.id,t.case]));
  for (const {timeline} of log) {
    assert(timeline.every(([,us],i)=>Number.isSafeInteger(us) && (!i || us>=timeline[i-1][1])));
    assert.deepEqual(timeline.map(([k])=>k).filter(k=>!['frame','world','eval','insert','other'].includes(k)),
      ['start','prepared','dispatch','ui_done','before_read','read','observed','validated','inspected','revalidated','finished']);
    const times = Object.fromEntries(timeline);
    assert.equal(times.start,0);
    assert(times.read-times.ui_done>=300000);
    assert.equal(timeline.filter(([k])=>k==='insert').length,1);
  }
  console.log(dir,log.length,'timelines');
}
assert.equal(sha(scripts+'instrument-input-phases.mjs'),'24753cde2e72620438355b248b5002b8f8ac8371809cd099e44a05e8a2bbca87');
phases('reference',prev,'74f55ab5661e5f50128f2e3f2f99f35682818551802c3bfe1ba186b9951cf4d2');
phases('improved',profiled,'1d2176b448ff1c263e319d949e9eab59cabfddacce471edc14b39cad134380f7');

function focusedMisses(dir, key, r) {
  const misses = [];
  const prefix = dir+' '+key+' ';
  if (r.n!==20 || r.B.firstUseful!==20 ||
      (key!=='G3-reverse' && r.A.firstUseful!==20)) misses.push(prefix+'outcome');
  if (r.useful.change>.05) misses.push(prefix+'median');
  if (r.task.change>.05) misses.push(prefix+'task');
  if (r.useful.B.p95>r.useful.A.p95+100) misses.push(prefix+'tail');
  if (key==='N3' && r.useful.B.p95>650) misses.push(prefix+'long poll');
  if (dir.startsWith('linux/') && dir.endsWith('/direct') && r.useful.change>=0)
    misses.push(prefix+'no improvement');
  return misses;
}

// Retain the high-load experiment, including its G4 task-time miss.
// It was started as a diagnostic before the idle-host comparison.
for (const mode of ['pilot','overhead','aa','direct','targets']) {
  const dir = 'linux/loaded/'+mode;
  const direct = mode==='direct';
  const focused = direct||mode==='targets';
  const s = verify(path(dir),focused?path(dir+'-frozen.json'):undefined);
  const m = json(dir+'/manifest.json');
  const frozen = json('linux/frozen.json');
  assert.equal(s.passed,true);
  assert.equal(m.mode,focused?'smoke':mode);
  assert.deepEqual(m.source,{A:direct?prev:base,B:focused?candidate:base});
  assert.deepEqual(m.sha256,{...frozen.sha256,
    A:direct?json(ref+'linux/builds.json').B:frozen.sha256.A,
    B:focused?frozen.sha256.B:frozen.sha256.A,
    driver:direct?directDriver:frozen.sha256.driver});
  if (focused) {
    assert.deepEqual(m.cases,targets);
    assert.equal(m.pairs,20);
    for (const [key,r] of Object.entries(s.byCase)) {
      for (const side of [r.A,r.B]) {
        assert.equal(side.firstUseful,20);
        assert.equal(side.http,40);
        assert.equal(side.usage,40);
      }
      assert.deepEqual(focusedMisses(dir,key,r),direct&&key==='G4'?[dir+' G4 task']:[]);
    }
  }
  console.log(dir,s.attempts,'attempts, diagnostic only');
}

function checkTiming(os) {
  const traces = json(os+'/trace.json');
  assert.deepEqual(traces.map(t=>t.case),['F1','F2-0','F2-120','F3','G4','N3','timer250','timer450','timer750']);
  for (const t of traces) {
    const events = t.timeline_us;
    assert.deepEqual(events[0],['dispatch',0]);
    assert(events.every(([,us],i)=>Number.isSafeInteger(us) && (!i || us>=events[i-1][1])));
    const times = name => events.filter(([k])=>name===k).map(([,us])=>us);
    const fast = t.case.startsWith('F');
    const start = [...times('fresh'),...times('serve_until')];
    assert.equal(start.length,fast?0:2);
    assert.equal(times('input').length,fast?1:0);
    assert.equal(times('serve_until').length,times('fresh_from').length);
    assert.equal(times('read').length,1);
    const end = times('read')[0];
    if (fast) assert(end>=150000 && times('resume').some(us=>us<end));
    else assert(start[1]-start[0]>=150000 && end-start[1]>=150000);
    assert.equal(t.first_useful,t.case!=='timer750');
  }
  const reading = i => traces[i].timeline_us.find(([k])=>k==='read')[1];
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
}

function compareUsage(os,folder) {
  // Same case and round from the recorded previous suite. This cross-run
  // comparison concerns discrete calls only, never latency.
  function counts(folder) {
    const requests = rows(folder+'/calls.jsonl');
    return rows(folder+'/attempts.jsonl').filter(t=>t.side==='B').map(t=>{
      const calls = requests.filter(c=>c.id===t.id);
      const text = calls.filter(c=>c.kind==='text').length;
      assert(t.success && calls.length===t.usage);
      return [t.case,t.round,t.usage,calls.length,calls.length-text,text];
    });
  }
  assert.deepEqual(counts(folder+'/ab'),counts(ref+os+'/ab'));
}

for (const folder of ['linux/concurrent','linux','macos']) {
  const os = folder.split('/')[0];
  const concurrent = folder!==os;
  const misses = [];
  const frozen = json(os+'/frozen.json');
  const b = json(os+'/builds.json');
  const old = json(ref+os+'/builds.json');
  for (const key of ['chrome','lockfile','A','uiA','uiHistorical']) assert.equal(b[key],old[key]);
  assert.equal(sha('../../../Cargo.lock'),b.lockfile);
  const baseline = json(ref+os+'/frozen.json');
  assert.deepEqual(frozen,{...baseline,source:{A:base,B:candidate},sha256:{...baseline.sha256,B:b.B}});
  for (const [key,name] of Object.entries({driver:'action-readiness-ab',fixtures:'action-readiness-fixtures',verifier:'verify-action-readiness'}))
    assert.equal(sha(scripts+name+'.mjs'),frozen.sha256[key]);

  for (const mode of ['pilot','overhead','aa','smoke','g3','direct','targets','ab']) {
    const dir = folder+'/'+mode;
    const focused = ['direct','targets'].includes(mode);
    const control = ['pilot','overhead','aa'].includes(mode);
    const direct = mode==='direct';
    const pin = mode==='ab' ? path(os+'/frozen.json') : focused ? path(dir+'-frozen.json') : undefined;
    if (os==='linux' && focused) assert.equal(sha(dir+'-frozen.json'),sha('linux/loaded/'+mode+'-frozen.json'));
    const s = verify(path(dir),pin);
    const m = json(dir+'/manifest.json');
    assert.deepEqual(m.source,{A:direct?prev:base,B:control?base:candidate});
    assert.deepEqual(m.sha256,{...frozen.sha256,A:direct?old.B:b.A,B:control?b.A:b.B,
      driver:direct?directDriver:frozen.sha256.driver});
    for (const k of ['platform','arch','chrome','node','rust','limits']) assert.deepEqual(m[k],frozen[k]);
    assert.equal(m.mode,focused||mode==='g3'?'smoke':mode);
    if (m.mode==='smoke') {
      assert.deepEqual(m.cases,focused?targets:mode==='g3'?['G3-reverse']:frozen.cases);
      assert.equal(m.pairs,mode==='smoke'?1:20);
    }
    if (!s.passed) misses.push(dir+' '+s.failures.join(', '));
    if (focused || mode==='g3') for (const [key,r] of Object.entries(s.byCase)) {
      misses.push(...focusedMisses(dir,key,r));
    }
    const sum = (side,key) => Object.values(s.byCase).reduce((total,r)=>total+r[side][key],0);
    console.log(dir,s.attempts,'attempts, calls',sum('A','http'),...(mode==='pilot'?[]:['→',sum('B','http')]));
  }
  compareUsage(os,folder);
  if (concurrent) {
    assert.deepEqual(misses,['linux/concurrent/direct G4 task','linux/concurrent/targets N3 task']);
    console.log('Under concurrent load, task time exceeded 5% in both focused comparisons',misses);
  } else failed.push(...misses);
  for (const control of ['historical','current']) {
    const r = json(folder+'/'+control+'.json');
    const historical = control==='historical';
    assert.equal(r.chrome_version,frozen.chrome);
    assert.equal(r.baseline_executable_sha256,historical?b.uiHistorical:b.uiA);
    assert.equal(r.candidate_executable_sha256,b.uiB);
    assert.deepEqual([...new Set(r.baseline_source_revisions)],[historical?'76ae8a4d6da8b65c06a300ff598a91a335efe9a8':base]);
    assert.deepEqual([...new Set(r.candidate_source_revisions)],[candidate]);
    const paired = summarizeUi(r);
    if (historical) {
      assert(r.summary.passed);
      for (const [key,{browser,task}] of Object.entries(paired.byCase)) {
        assert(task.B.p50/task.A.p50<=1.05);
        if (['autocomplete','delayed_menu'].includes(key)) assert(browser.B.p50/browser.A.p50<=.9);
      }
    } else assert(paired.passed);
  }
  if (!concurrent) checkTiming(os);
  console.log(folder,'UI controls and previous call counts checked');
}
if (failed.length) {
  console.error('BLOCKED',failed);
  process.exitCode = 1;
} else console.log('Paired browser checks passed.');
