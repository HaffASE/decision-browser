// Recompute paired gates and cross-check archive provenance against the frozen inputs.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {fileURLToPath} from 'node:url';
import {summarizeUi, verify} from '../../../scripts/verify-action-readiness.mjs';

const path = file => fileURLToPath(new URL(file, import.meta.url));
const json = file => JSON.parse(readFileSync(path(file), 'utf8'));
const sha = file => createHash('sha256').update(readFileSync(path(file))).digest('hex');
const A = '34b1315430dcac6f2e4060bf8ddf06321b2eb8b7';
const B = '301881bb4b8a8c635380d696ec408fb9f0e4b43d';
const rollback = '8787e8a469cca7f572fa533a0f052a4f9fda3981';
const historical = '76ae8a4d6da8b65c06a300ff598a91a335efe9a8';
const blocked = [];

// These are the outcomes of the full suite, including the original failures.
// An isolated retry never replaces an entry in this record.
const checks = json('checks.json');
assert.equal(checks.candidate, B);
assert.deepEqual(checks.rust, {
  macos:{passed:665, failed:['supplied_fill_allows_combobox_expansion_on_focus']},
  linux:{passed:665, failed:['navigation_reveal_rechecks_the_link_and_requires_a_new_click_decision']},
});
for (const [group,n] of Object.entries({required:8,readLedger:6,race:20,timing:3,safety:13,node:15})) {
  assert.equal(checks.passedOnBoth[group].length, n);
  assert.equal(new Set(checks.passedOnBoth[group]).size, n);
}

function verifyTiming(os) {
  const log = readFileSync(path(os+'/timings.txt'),'utf8');
  const raw = JSON.parse(log.match(/^F2 raw (.+)$/m)[1].replaceAll('ms', ''));
  assert.equal(raw.length,4);
  const median = raw.map(series => {
    assert.equal(series.length,5);
    assert(series.every(ms => Number.isFinite(ms) && ms >= 150));
    return series.sort((a,b)=>a-b)[2];
  });
  const values = line => [...line.matchAll(/=([\d.]+)ms/g)].map(m=>Number(m[1]));
  assert.deepEqual(values(log.match(/^F2 n=5 median .+$/m)[0]),median);
  assert(Math.abs(median[0] - median[1]) <= 50);
  assert(median[2] >= 300 && median[3] > median[1]);
  const pending = values(log.match(/^G4=.+$/m)[0]);
  assert.equal(pending.length,2);
  assert(pending.every(ms=>ms>=300));
  const independent = [...log.matchAll(/ independent=([\d.]+)ms/g)];
  assert.equal(independent.length,2);
  assert(independent.every(m=>Number(m[1])>=150));
}

const earlier = verify(path('mac-initial/ab'), path('mac-initial/frozen.json'));
assert.deepEqual(earlier.failures, ['G4:median','N3:median','C2:task']);
assert.equal(earlier.attempts,680);
assert.deepEqual(verify(path('mac-initial/first-smoke')).failures,
  ['10:outcome','10:decision sequence','10:observation timing']);
for (const arch of ['mac-initial','linux-initial']) {
  for (const mode of ['aa','smoke']) assert.equal(verify(path(arch+'/'+mode)).passed,true);
}
const unstable = verify(path('macos/aa-under-load'));
assert.deepEqual(unstable.failures,['F1:unstable AA']);
assert.equal(verify(path('macos/aa-before-load')).passed, true);
const busy = verify(path('macos/ab-under-load'), path('macos/frozen.json'));
assert.deepEqual(busy.failures,['F1:tail','F2-120:tail']);
assert.equal(busy.attempts,680);
// These digests predate the reporting fix. Recheck every original byte.
assert.equal(sha('macos/raw-SHA256SUMS'),'1c36b637793713ff3371bf9515d1177a0dd3a5b8404997602e232a309724ba42');
for (const line of readFileSync(path('macos/raw-SHA256SUMS'),'utf8').trim().split('\n')) {
  const [digest,file] = line.split('  ');
  assert.equal(sha('macos/ab/'+file),digest);
}
// Pin both the amended reporter and the exact one-line delta from the
// verifier in the manifests. The expected effects and gates are unchanged.
const reporter = '../../../scripts/verify-action-readiness.mjs';
assert.equal(sha(reporter),'0300042c6748b52cbfd85ed1b2d117ed4fcf75724d846ce099bf0c85cb93793c');
const originalVerifier = readFileSync(path(reporter),'utf8').replace("'favicon','get2-cancel',","'favicon',");
// The driver gained one failure-only logging block after the measurements.
const driver = '../../../scripts/action-readiness-ab.mjs';
assert.equal(sha(driver),'c7341d0843f555a68bed5ffed44580674c3a3758a6e2fa7eb6a6e32e220a268d');
const originalDriver = readFileSync(path(driver),'utf8')
  .replace(/^    if \(result.terminal !== 'completed_unverified'\) \{[\s\S]*?^    \}\n/m,'');
const expected = {
  macos:'669021a158a0cc923e15a8cfd952f04b9c6a3e61688f4f33ea1751153659a99e',
  linux:'2556e7dd21bce76c3377b88c5cf97989ffff43ae4d4963c24d72146040915f46',
};
for (const os of ['macos','linux']) {
  verifyTiming(os);
  assert.equal(sha(os+'/frozen.json'),expected[os]);
  const frozen = json(os+'/frozen.json');
  const digests = json(os+'/builds.json');
  assert.deepEqual(frozen.source, {A,B});
  assert.equal(frozen.platform, os === 'macos' ? 'darwin' : 'linux');
  assert.equal(frozen.mode, 'ab');
  assert.equal(frozen.sha256.A, digests.A);
  assert.equal(frozen.sha256.B, digests.B);
  assert.equal(frozen.sha256.chrome, digests.chrome);
  assert.equal(digests.lockfile, sha('../../../Cargo.lock'));
  assert.equal(frozen.sha256.verifier,createHash('sha256').update(originalVerifier).digest('hex'));
  assert.equal(frozen.sha256.driver,createHash('sha256').update(originalDriver).digest('hex'));
  assert.equal(frozen.sha256.fixtures,sha('../../../scripts/action-readiness-fixtures.mjs'));
  for (const mode of ['pilot','overhead','aa','smoke','ab']) {
    const dir = os+'/'+mode;
    const summary = verify(path(dir), mode === 'ab' ? path(os+'/frozen.json') : undefined);
    assert.equal(summary.mode, mode);
    const m = json(dir+'/manifest.json');
    assert.deepEqual(m.sha256, {...frozen.sha256, B: ['ab','smoke'].includes(mode) ? digests.B : digests.A});
    if (!summary.passed) blocked.push(os+'/'+mode+' '+summary.failures.join(', '));
    console.log(os, mode, summary.attempts, 'attempts');
    if (mode !== 'ab') continue;
    assert.deepEqual(summary.failures,os==='macos' ? [
      '49:outcome','49:decision sequence','49:provider accounting','49:observation timing',
      'G3-reverse:2:first observation',
    ] : []);
    const rows = Object.values(summary.byCase);
    const totals = side => Object.fromEntries(['http','usage','decisions','text','firstUseful'].map(key =>
      [key,rows.reduce((n,row) => n + row[side][key],0)]));
    console.log('A', totals('A'), 'B', totals('B'));
  }
  for (const mode of ['aa','smoke']) {
    const dir = os+'/rollback-'+mode;
    const result = verify(path(dir));
    const m = json(dir+'/manifest.json');
    assert.equal(result.mode, mode);
    assert.deepEqual(m.source, {A, B:mode==='aa'?A:rollback});
    assert.deepEqual(m.sha256, {...frozen.sha256, B:mode==='aa'?digests.A:digests.rollback});
    if (!result.passed) blocked.push(dir+' '+result.failures.join(', '));
    assert.equal(result.attempts,mode==='aa'?40:34);
    if (mode==='smoke') {
      assert.deepEqual(m.cases,frozen.cases);
      for (const row of Object.values(result.byCase)) {
        for (const metric of ['http','usage','decisions','text','firstUseful']) {
          assert.equal(row.A[metric],row.B[metric],dir+' '+metric);
        }
      }
    }
    console.log(dir, result.attempts, 'attempts');
  }
  for (const control of ['historical','current']) {
    const report = json(os+'/'+control+'.json');
    const old = control === 'historical';
    assert.equal(report.baseline_executable_sha256, old ? digests.uiHistorical : digests.uiA);
    assert.equal(report.candidate_executable_sha256, digests.uiB);
    assert.equal(report.chrome_version, frozen.chrome);
    assert.deepEqual([...new Set(report.baseline_source_revisions)], [old ? historical : A]);
    assert.deepEqual([...new Set(report.candidate_source_revisions)], [B]);
    const paired = summarizeUi(report);
    if (old) {
      // Original UI acceptance uses the ratio of the two medians.
      for (const [name, {browser, task}] of Object.entries(paired.byCase)) {
        assert(task.B.p50 / task.A.p50 <= 1.05, name+' end-to-end');
        if (['autocomplete','delayed_menu'].includes(name)) {
          assert(browser.B.p50 / browser.A.p50 <= 0.9, name+' historical speed');
        }
      }
      assert.equal(report.summary.passed, true);
    } else {
      assert.equal(paired.passed, true);
    }
    console.log(os, control, report.samples.length, 'samples');
  }
  for (const side of ['A','B']) {
    const traces = json(os+'/trace-'+side+'.json');
    assert.deepEqual(traces.map(r=>r.case),
      ['F1','F2-0','F2-120','F3','G4','N3','timer250','timer450','timer750']);
    for (const row of traces) {
      const fast = row.case.startsWith('F') && side === 'B';
      const events = row.timeline_us;
      assert.deepEqual(events[0], ['dispatch',0]);
      assert(events.every(([,us],i)=>Number.isSafeInteger(us) && (!i || us>=events[i-1][1])));
      const times = phase => events.filter(([name])=>name===phase).map(([,us])=>us);
      const starts = [...times('fresh'),...times('serve_until')];
      assert.equal(starts.length,fast ? 0 : 2);
      assert.equal(times('serve_until').length,times('fresh_from').length);
      if (!fast) {
        assert(starts[1]-starts[0] >= 150000);
        assert(times('read')[0]-starts[1] >= 150000);
      }
      assert.equal(times('input').length,fast ? 1 : 0);
      assert.equal(times('read').length,1);
      assert(times('read')[0] >= (fast ? 150000 : 300000));
      if (fast) assert(times('resume').some(t => t < times('read')[0]));
      assert.equal(row.first_useful,row.case!=='timer750');
    }
    if (side==='B') {
      const reading = i => traces[i].timeline_us.find(([name])=>name==='read')[1];
      assert(Math.abs(reading(1)-reading(2)) <= 50000);
    }
  }
  console.log(os, 'traces verified');
}
console.log('Archive checks complete. Original Rust suite failures are recorded in checks.json.');
if (blocked.length) {
  console.error('BLOCKED', ...blocked);
  process.exitCode = 1;
}
