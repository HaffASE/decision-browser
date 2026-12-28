import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { cases, expectedEvents } from './action-readiness-fixtures.mjs';
import { summarize, summarizeUi, verify } from './verify-action-readiness.mjs';

function dataset() {
  const manifest = {
    mode:'ab', cases, pairs:20, platform:'darwin', arch:'arm64', node:'v24.0.0',
    chrome:'Google Chrome 129.0.0.1', rust:'rustc 1.100.0',
    sha256:Object.fromEntries(['A','B','driver','fixtures','verifier','chrome'].map((k,i) => [k,String(i).repeat(64)])),
    limits:{max_provider_calls:8,max_steps:6}, source:{A:'34b1315430dcac6f2e4060bf8ddf06321b2eb8b7',B:'b'.repeat(40)},
  };
  const attempts = [], calls = [], events = [];
  for (let round = 1; round <= 20; round++) for (const name of cases) {
    for (const side of round % 2 ? 'AB' : 'BA') {
      const id = attempts.length + 1;
      const action = name === 'F3' ? 'select' : name.startsWith('C2') ? 'click' : 'fill';
      const request = (choice, ms) => calls.push({id,kind:choice === 'text' ? 'text' : 'decision',
        choice,useful:choice === 'done',requestMs:ms,replyMs:ms+1});
      request(action, 100);
      if (name === 'C1') request('text', 120);
      const wait = name === 'G1' && side === 'A';
      if (wait) request('wait', 400);
      request('done', name === 'G1' ? 900 : side === 'B' && (name.startsWith('F') || name === 'N2') ? 251 : 451);
      attempts.push({id,case:name,side,round,observe:true,oracle:true,success:true,
        usage:2 + Number(name === 'C1' || wait),steps:1 + Number(wait),status:'ok',startMs:5,endMs:1200,closeMs:1250});
      expectedEvents(name).forEach((kind,ms) => events.push({id,kind,ms:130+ms}));
    }
  }
  return [manifest,attempts,calls,events];
}

test('17 cases qualify only with the fixed schedule, paired medians and nearest-rank p95', () => {
  const data = dataset();
  const report = summarize(...data);
  assert.deepEqual(report.failures, []);
  assert.equal(report.attempts, 680);
  assert.equal(report.byCase.F1.useful.savedMs, 200);
  assert.equal(report.byCase.C1.useful.A.p50, 330);
  assert.equal(report.byCase.G1.A.firstUseful, 0);
  assert.equal(report.byCase.G1.B.firstUseful, 20);
  const tail = data[2].filter(c => c.choice === 'done' && data[1][c.id-1].case === 'F3' && data[1][c.id-1].side === 'B');
  for (const row of tail.slice(0,2)) {
    row.requestMs = 600;
    row.replyMs = 601;
  }
  assert.deepEqual(summarize(...data).failures, ['F3:tail']);
});

test('extra calls fail even if one saving cancels the regression elsewhere', () => {
  const data = dataset();
  const [,attempts,calls] = data;
  const row = attempts[1];
  row.steps++;
  row.usage++;
  const beforeDone = calls.findIndex(c => c.id === row.id && c.choice === 'done');
  calls.splice(beforeDone, 0, {id:row.id, kind:'decision',choice:'wait',useful:false,requestMs:180,replyMs:181});
  const report = summarize(...data);
  assert.equal(report.passed,false);
  assert.ok(report.failures.includes('F1:1:more decisions'));
  assert.ok(report.failures.includes('F1:1:first observation'));
});

test('failed requests count even when timing samples are excluded', () => {
  for (const kind of ['decision','text']) {
    const data = dataset();
    const [,attempts,calls] = data;
    const row = attempts[1];
    row.status = 'failed';
    row.success = false;
    calls.splice(4,0,{id:2,kind,choice:'invalid',useful:false,requestMs:500,replyMs:501});
    const report = summarize(...data);
    assert.equal(report.passed,false);
    assert.ok(report.failures.includes('2:invalid HTTP request'));
    assert.ok(report.failures.includes('F1:1:more http'));
    assert.ok(report.failures.includes('F1:1:more '+(kind === 'text' ? kind : 'decisions')));
    assert.equal(report.byCase.F1.B.http,41);
    assert.equal(report.byCase.F1.n,19);
  }
});

test('cancelling the second GET is reportable and can never qualify a pair', () => {
  const data = dataset();
  const [,attempts,calls,events] = data;
  const row = attempts.find(a=>a.case==='G3-reverse' && a.side==='B');
  const cancel = events.find(e=>e.id===row.id && e.kind==='get2-end');
  cancel.kind = 'get2-cancel';
  // Even a forged success with a useful final decision must fail the event oracle.
  assert.deepEqual(summarize(...data).failures,[row.id+':outcome']);
  Object.assign(row,{success:false,oracle:false,status:'failed',usage:1});
  calls.splice(calls.findIndex(c=>c.id===row.id && c.choice==='done'),1);
  const result = summarize(...data);
  assert.equal(result.passed,false);
  assert(result.failures.includes(row.id+':observation timing'));
  assert.equal(result.byCase[row.case].n,19);
  assert.equal(result.byCase[row.case].B.http,39);
  cancel.kind = 'unknown';
  assert.throws(()=>summarize(...data),/invalid event/);
});

function save(dir, [manifest,attempts,calls,events], summary) {
  const jsonl = rows => rows.map(v => JSON.stringify(v)).join('\n') + '\n';
  const files = {'manifest.json':JSON.stringify(manifest),'attempts.jsonl':jsonl(attempts),
    'events.jsonl':jsonl(events),'calls.jsonl':jsonl(calls),'summary.json':JSON.stringify(summary),'report.md':'report'};
  const checks = [];
  for (const [name, value] of Object.entries(files)) {
    writeFileSync(join(dir,name),value);
    checks.push(createHash('sha256').update(value).digest('hex') + '  ' + name);
  }
  writeFileSync(join(dir,'SHA256SUMS'),checks.join('\n'));
}

test('offline verification rejects altered evidence even with regenerated checksums', t => {
  const dir = mkdtempSync(join(tmpdir(), 'readiness-proof-'));
  t.after(() => rmSync(dir, {recursive:true,force:true}));
  const data = dataset();
  const summary = summarize(...data);
  save(dir, data, summary);
  assert.equal(verify(dir).passed,true);
  const frozen = join(dir,'frozen.json');
  writeFileSync(frozen, JSON.stringify(data[0]));
  assert.equal(verify(dir,frozen).passed,true);
  writeFileSync(frozen, JSON.stringify({...data[0],arch:'x64'}));
  assert.throws(() => verify(dir,frozen), /frozen manifest/);
  writeFileSync(join(dir, 'report.md'),'changed');
  assert.throws(() => verify(dir), /digest/);
  for (const mutate of [
    ([m]) => { m.pairs = 19; },
    ([m]) => { m.rust = 'rustc 1.100.1'; },
    ([m]) => { m.source.A = 'c'.repeat(40); },
    ([m]) => { m.limits.max_steps++; },
    ([,a]) => a.pop(),
    ([,a]) => { a[1].side = 'A'; },
    ([,a]) => { a[1].id = 1; },
    ([,a]) => { a[1].oracle = false; },
    ([,a]) => { a[3].usage++; },
    ([,a]) => { a[3].status = 'failed'; a[3].endMs = 300; },
    ([,,c]) => c.splice(c.findIndex(r => r.kind === 'text'),1),
    ([,,c]) => { c[0].url = 'private'; },
    ([,,c]) => { c[1].useful = false; },
    ([,,,e]) => { e[0].kind = 'unexpected'; },
    ([,,,e]) => { e[0].ms = 1; },
    ([,,,e]) => { e[0].ms = 99; },
    ([,,,e]) => e.splice(0,0,e[0]),
  ]) {
    const edited = structuredClone(data);
    mutate(edited);
    save(dir, edited, summary);
    assert.throws(() => verify(dir));
  }
});

test('current UI comparison uses per-pair ratios and checks exact effects', () => {
  const effects = [[{name:'increment'},{name:'increment'},{name:'increment'}],
    [{name:'selected',query:'orbital'}],[{name:'open'},{name:'section',section:'science'}],
    [{name:'load'},{name:'confirm'}]];
  const report = {schema:'decision-browser-ui-settle-ab-v1',pairs_per_case:10,delay_ms:150,
    arch:'arm64',os:'macos',samples:[],baseline_executable_sha256:'a'.repeat(64),candidate_executable_sha256:'b'.repeat(64),
    baseline_source_revisions:Array(50).fill('a'.repeat(40)),candidate_source_revisions:Array(50).fill('b'.repeat(40))};
  for (const [i,name] of ['counter','autocomplete','delayed_menu','loading_overlay','background_stream'].entries()) {
    const expected = effects[i%4];
    for (let pair=0; pair<10; pair++) {
      const order = pair%2 ? ['candidate','baseline'] : ['baseline','candidate'];
      for (const side of order) {
        report.samples.push({schema:'decision-browser-ui-settle-sample-v1',case:name,side,pair,pair_order:order,
          sequence:report.samples.length,delay_ms:150,arch:'arm64',os:'macos',source_tree_dirty:'false',
          source_revision:report[side+'_source_revisions'][0],executable_sha256:report[side+'_executable_sha256'],
          verified:true,provenance_valid:true,checks_passed:true,exact_effects:true,exit_code:0,error:null,
          provider_calls:0,extra_effects:false,outcome_unknown:false,completed_actions:i%4 ? 2 : 3,
          oracle:{success:true,observed:expected,expected},browser_ms:100,end_to_end_ms:200});
      }
    }
  }
  assert.equal(summarizeUi(report).passed,true);
  for (const row of report.samples) if (row.side === 'candidate') row.browser_ms *= 1.06;
  assert.equal(summarizeUi(report).passed,false);
  report.samples[2].provider_calls = 1;
  assert.throws(() => summarizeUi(report), /UI outcome/);
});
