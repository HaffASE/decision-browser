// Rebuild all pairings from the pre-run plan, never from successful attempts.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { buildPlan } from './action-batches-fixtures.mjs';

const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const count = n => Number.isSafeInteger(n) && n >= 0;
const duration = n => Number.isFinite(n) && n >= 0;

function fields(record, keys) {
  assert.deepEqual(Object.keys(record).sort(), keys.split(' ').sort(), 'unexpected or missing fields');
}

function validatePlan(m) {
  fields(m, 'phase seed platform arch chrome node revision dirty sha256 model policy limits pollMs run_id plan');
  assert(['smoke', 'full'].includes(m.phase) && count(m.seed) && m.seed <= 0xffffffff);
  assert(['darwin', 'linux'].includes(m.platform) && ['arm64', 'x64'].includes(m.arch));
  assert.match(m.revision, /^[a-f0-9]{40}$/);
  assert.equal(typeof m.dirty, 'boolean');
  assert.match(m.node, /^v\d+\.\d+\.\d+$/);
  assert.match(m.chrome, /^(?:(?:Google Chrome|Chromium)(?: for Testing)? )?\d+(?:\.\d+){2,3}$/);
  assert.match(m.run_id, /^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/);
  assert.equal(m.model, 'nimble-latest');
  assert.equal(m.policy, 'task_scope');
  assert.equal(m.pollMs, 25);
  assert.deepEqual(m.limits, { max_steps: 12, max_provider_calls: 12, max_seconds: 30 });
  fields(m.sha256, 'binary chrome driver fixtures verifier cases workflows');
  for (const digest of Object.values(m.sha256)) assert.match(digest, /^[a-f0-9]{64}$/);
  for (const [key, name] of Object.entries({
    driver: 'action-batches-ab', fixtures: 'action-batches-fixtures', verifier: 'verify-action-batches-ab',
  })) {
    assert.equal(m.sha256[key], hash(readFileSync(new URL('./' + name + '.mjs', import.meta.url))), key + ' hash');
  }
  assert.equal(m.sha256.cases, hash(readFileSync(new URL('../fixtures/cases.json', import.meta.url))));
  assert.equal(m.sha256.workflows, hash(readFileSync(new URL('../fixtures/workflows.html', import.meta.url))));
  assert.deepEqual(m.plan, buildPlan(m.phase, m.seed), 'seed or plan mismatch');

  // Check matrix coverage independently of the generator, including a balanced
  // AB/BA split for every measured cell. Faults never enter the timing sample.
  const remaining = new Map();
  const smoke = m.phase === 'smoke';
  function expect(a, b, ids) {
    for (const id of ids.split(' ')) {
      const prefix = [a, b, id].join('/');
      if (id.startsWith('D')) {
        remaining.set(prefix + '/0/fault', smoke ? 1 : 5);
      } else if (smoke) {
        remaining.set(prefix + '/0/measure', 1);
      } else {
        for (const delay of [0, 300]) {
          remaining.set(prefix + '/' + delay + '/warmup', 2);
          for (const order of ['AB', 'BA']) remaining.set(prefix + '/' + delay + '/measure/' + order, 10);
        }
      }
    }
  }
  const shared = 'F2 F3 F5 F6 C1 C2 C3 C4 C5 C6 C7 D1 D2 D3 D4 D5';
  expect('strict', 'fields', shared);
  expect('strict', 'mixed', shared + ' G2 G3 G4 D6');
  expect('fields', 'mixed', 'G2 G3 G4');
  expect('off', 'strict', 'C3 C4 C5 C6');
  for (const [i, p] of m.plan.entries()) {
    assert.equal(p.pair_id, i + 1);
    assert(['AB', 'BA'].includes(p.order));
    let key = [p.a, p.b, p.case, p.delayMs, p.stage].join('/');
    if (!smoke && p.stage === 'measure') key += '/' + p.order;
    assert(remaining.get(key) > 0, 'unexpected cell ' + key);
    remaining.set(key, remaining.get(key) - 1);
  }
  assert([...remaining.values()].every(v => v === 0), 'missing cells');
}

const sum = values => values.reduce((a, b) => a + b, 0);
const sorted = values => values.sort((a, b) => a - b);
const rank = (values, q) => values[Math.ceil(values.length * q) - 1];
function median(values) {
  sorted(values);
  const i = Math.floor(values.length / 2);
  return values.length % 2 ? values[i] : (values[i-1] + values[i]) / 2;
}

function interval(pairs, seed) {
  const strata = Object.values(Object.groupBy(pairs, pair => pair.case));
  const changes = strata.map(group => group.map(({A, B}) => (B.elapsedMs - A.elapsedMs) / A.elapsedMs));
  // Fixed-size resampling within each scenario preserves both arm pairing and mix.
  let state = seed;
  const estimates = Array.from({ length: 10_000 }, () => {
    const sample = [];
    for (const group of changes) {
      for (let i = 0; i < group.length; i++) {
        state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
        sample.push(group[Math.floor(state / 0x100000000 * group.length)]);
      }
    }
    return median(sample);
  });
  sorted(estimates);
  return [rank(estimates, 0.025), rank(estimates, 0.975)];
}

function armStats(rows) {
  const total = key => sum(rows.map(row => row[key]));
  const calls = total('calls');
  const result = {
    calls, steps: total('steps'), input_bytes: total('input_bytes'), output_bytes: total('output_bytes'),
    bytes_per_call: calls ? (total('input_bytes') + total('output_bytes')) / calls : null,
    offered: total('offered'), selected: total('selected'), planned: total('planned'),
    confirmed: total('confirmed'), stopped: total('stopped'),
    outcomes: Object.fromEntries(Object.entries(Object.groupBy(rows, r => r.terminal)).map(([k,v]) => [k, v.length])),
  };
  for (const key of ['elapsedMs', 'totalMs', 'providerMs', 'artifactMs']) {
    const values = rows.map(row => row[key]);
    result[key] = { median: median(values), p95: rank(values, 0.95), total: sum(values) };
  }
  return result;
}

// These independent transcripts include decisions and observed server effects in
// their actual order. C3 and C4 also perform local steps without a provider call.
function controlTranscript(id, mode) {
  const legacy = mode === 'off';
  return {
    C1: [2, ['fill','submit','save']],
    C2: [1, ['fill']],
    C3: [10, ['submit','stage1','click','stage2','select','check','submit','stage3','select','submit','stage4','submit','stage5']],
    C4: [5, ['category','cancellation',...(legacy ? [] : ['click']),'search','property']],
    C5: [4, ['fill','fill','select','done',...(legacy ? [] : ['submit']),'profile']],
    C6: [3, ['submit','increment','submit','increment','submit','increment']],
    C7: [1, ['fill']],
  }[id];
}

const filterActions = {
  G2: ['check','check'],
  G3: ['check','select','select'],
  G4: ['check','select','select','check'],
};

const decisions = ['fill', 'batch', 'check', 'select', 'click', 'submit', 'done', 'unable'];

const cancellation = ['cancel_task','cancel_ack','terminal_snapshot'];

export function checkArm(p, row, events) {
  const id = p.case;
  const fault = p.stage === 'fault';
  const fieldsCase = id.startsWith('F');
  const filtersCase = id.startsWith('G');
  fields(row, 'id pair_id arm mode case elapsedMs totalMs artifactMs providerMs calls steps input_bytes output_bytes usageCalls forms terminal reason cleanup artifact oracle offered selected valid planned confirmed stopped');
  for (const k of ['calls','steps','usageCalls','forms','input_bytes','output_bytes','offered','selected','planned','confirmed','stopped']) {
    assert(count(row[k]), 'unknown or invalid ' + k);
  }
  assert(row.calls <= (id === 'C3' ? 24 : 12));
  assert(row.steps <= (['C3','C4','C5'].includes(id) ? 24 : 12));
  assert(row.valid === true && row.oracle === true && row.cleanup === true, 'oracle, adapter or cleanup failure');
  assert(duration(row.elapsedMs) && row.elapsedMs > 0 && duration(row.totalMs) && row.totalMs >= row.elapsedMs);
  assert(duration(row.providerMs) && row.providerMs <= row.totalMs);
  // Serial provider calls run inside the task. Allow 1 ms per arm for clock precision.
  const clockToleranceMs = 1;
  assert(row.providerMs <= row.elapsedMs + clockToleranceMs, 'elapsed time shorter than serial provider time');
  // Node timers can fire slightly early. Allow 1 ms per call, plus any real handling overhead.
  if (p.delayMs > 0) {
    assert(row.providerMs >= row.calls * (p.delayMs - 1), 'missing configured provider delay');
  }
  if (!row.calls) assert.equal(row.providerMs, 0, 'provider time without calls');
  assert(duration(row.artifactMs) || (row.artifact === false && row.artifactMs === null));
  if (row.calls > 0 && !fault) assert(row.input_bytes > 0 && row.output_bytes > 0);
  assert.equal(row.calls, row.usageCalls, 'usage disagrees with transport');
  assert(row.offered <= row.calls && row.selected <= row.offered && row.confirmed <= row.planned);
  assert(row.planned >= 2 * row.selected && row.planned <= 5 * row.selected && row.stopped <= row.selected);
  let last = 0, firstDecisionMs, lastDecisionMs;
  const log = [], actions = [];
  for (const [i, e] of events.entries()) {
    fields(e, 'id seq kind code index ms');
    assert(e.seq === i + 1 && duration(e.ms) && e.ms >= last, 'event order');
    last = e.ms;
    log.push(e.code);
    if (cancellation.includes(e.code)) {
      assert(id === 'D3' && e.kind === 'rpc' && e.index === null, 'invalid cancellation');
    } else if (e.kind === 'effect') {
      assert(!decisions.includes(e.code) && e.index === null, 'invalid effect');
    } else {
      assert(e.kind === 'decision' && decisions.includes(e.code) && count(e.index) && e.index < 26, 'invalid decision');
      firstDecisionMs ??= e.ms;
      lastDecisionMs = e.ms;
      actions.push(e.code);
    }
  }
  assert.equal(actions.length, row.calls, 'unknown or missing transport calls');
  // Event timestamps start before start_task, so only their span is comparable.
  if (actions.length > 1) {
    assert(lastDecisionMs - firstDecisionMs <= row.elapsedMs + clockToleranceMs, 'elapsed time shorter than decision span');
  }
  assert.equal(actions.filter(v => v === 'batch').length, row.selected, 'batch selections');
  assert.equal(row.forms, Number(id === 'C4'), 'unexpected admission count');
  assert.equal(row.offered, row.selected, 'unselected offer');
  if (fault) {
    const grouped = row.arm === 'B';
    assert.equal(row.selected, Number(grouped), 'fault must exercise the designated policy');
    assert.equal(row.stopped, row.selected, 'fault must interrupt every selected group');
    assert.equal(row.planned, grouped ? (id === 'D6' ? 3 : 2) : 0);
    assert.equal(row.confirmed, 0);
    assert.equal(row.steps, 1, 'unexpected fault prefix');
    assert.equal(row.artifact, false);
    const effect = { D3:'cancel', D4:'disconnect', D5:'autosave' }[id];
    const expected = [grouped ? 'batch' : id === 'D6' ? 'check' : 'fill'];
    if (effect) expected.push(effect);
    const outcome = row.terminal + '/' + row.reason;
    if (id === 'D3') {
      expected.push(...cancellation);
      assert(['outcome_unknown/action_outcome_unknown','cancelled/cancelled'].includes(outcome));
    } else if (grouped && effect) {
      assert.equal(outcome, 'outcome_unknown/action_outcome_unknown');
    } else {
      assert.equal(outcome, 'verification_failed/verification_failed');
      if (!grouped) expected.push('unable');
    }
    assert.deepEqual(log, expected, 'unexpected fault transcript');
    return;
  }
  assert.equal(row.terminal, 'verified');
  assert.equal(row.reason, null);
  assert.equal(row.artifact, true);
  assert.equal(row.stopped, 0);
  assert.equal(row.confirmed, row.planned);
  if (fieldsCase || filtersCase) {
    const n = Number(id[1]);
    const grouped = row.mode === 'mixed' || (fieldsCase && row.mode === 'fields');
    assert.equal(row.steps, n + Number(fieldsCase), 'unexpected browser step count');
    assert.equal(row.selected, Number(grouped));

    assert.equal(row.planned, grouped ? Math.min(n, 5) : 0);
    if (fieldsCase) {
      const fills = Array(grouped ? Math.max(n - 5, 0) : n).fill('fill');
      assert.deepEqual(log, [...(grouped ? ['batch'] : []), ...fills, 'submit','save'], 'field transcript');
    } else {
      assert.deepEqual(log, grouped ? ['batch'] : filterActions[id], 'filter transcript');
    }
  } else {
    const [steps, transcript] = controlTranscript(id, row.mode);
    assert.equal(row.steps, steps, 'control step count');
    assert.deepEqual(log, transcript, 'control transcript');
  }
}

export function summarize(m, starts, attempts, events) {
  validatePlan(m);
  assert.equal(starts.length, m.plan.length * 2, 'missing or duplicate starts');
  assert.equal(attempts.length, starts.length, 'missing or duplicate attempts');
  const pairs = [];
  let cursor = 0, event = 0;
  for (const p of m.plan) {
    const pair = { ...p };
    for (const arm of p.order) {
      const start = starts[cursor];
      const row = attempts[cursor++];
      fields(start, 'id pair_id arm mode case started_at');
      assert.equal(new Date(start.started_at).toISOString(), start.started_at);
      const keys = {id: cursor, pair_id: p.pair_id, arm, mode: arm === 'A' ? p.a : p.b, case: p.case};
      for (const [key, value] of Object.entries(keys)) {
        assert.equal(start[key], value, 'start order ' + cursor);
        assert.equal(row[key], value, 'attempt order ' + cursor);
      }
      const from = event;
      while (events[event]?.id === cursor) event++;
      try {
        checkArm(p, row, events.slice(from, event));
      } catch (err) {
        throw new Error('attempt ' + cursor + ' (' + p.case + '/' + arm + ') ' + err.message);
      }
      pair[arm] = row;
    }
    if (p.case.startsWith('C') && p.a !== 'off') {
      assert(pair.B.calls <= pair.A.calls && pair.B.steps === pair.A.steps, 'control regression');
    }
    pairs.push(pair);
  }
  assert.equal(event, events.length, 'unexpected event id');
  const measured = pairs.filter(pair => pair.stage === 'measure');
  const cells = Object.groupBy(measured, p => [p.a, p.b, p.case[0], p.delayMs].join('/'));
  const results = [];
  for (const [key, group] of Object.entries(cells)) {
    const {a,b,case: id,delayMs} = group[0];
    const A = armStats(group.map(p => p.A)), B = armStats(group.map(p => p.B));
    const savings = A.calls ? 1 - B.calls / A.calls : null;
    const change = median(group.map(({A,B}) => (B.elapsedMs - A.elapsedMs) / A.elapsedMs));
    const ci = m.phase === 'full' ? interval(group, m.seed) : null;
    const gates = [];
    if (id[0] !== 'C' && !(savings >= 0.4)) gates.push('call savings');
    if (ci && a !== 'off') {
      if (id[0] !== 'C' && delayMs === 300) {
        if (ci[1] >= 0) gates.push('latency interval');
      } else if (B.elapsedMs.p95 - A.elapsedMs.p95 > Math.max(100, A.elapsedMs.p95 * 0.1)) {
        gates.push('p95 regression');
      }
    }
    results.push({key, a,b,delayMs, pairs: group.length, A,B,savings,change,ci,gates});
  }
  const summary = {
    phase: m.phase, run_id: m.run_id, platform: m.platform,
    measured: measured.length, warmup: pairs.filter(p => p.stage === 'warmup').length,
    fault: pairs.filter(p => p.stage === 'fault').length,
    attempts: attempts.length, matchedExpectations: attempts.length,
    outcomes: Object.fromEntries(Object.entries(Object.groupBy(attempts, r => r.terminal)).map(([k, v]) => [k, v.length])),
    passed: results.every(cell => !cell.gates.length), results,
  };
  return {summary, pairs};
}

const inputs = ['manifest.json','starts.jsonl','attempts.jsonl','events.jsonl'];
function outputs(dir) {
  const raw = Object.fromEntries(inputs.map(name => [name, readFileSync(join(dir, name), 'utf8')]));
  const rows = key => raw[key].trimEnd().split('\n').map(line => JSON.parse(line));
  const m = JSON.parse(raw['manifest.json']);
  const {summary, pairs} = summarize(m, rows('starts.jsonl'), rows('attempts.jsonl'), rows('events.jsonl'));
  const pct = n => n === null ? 'n/a' : (n * 100).toFixed(1) + '%';
  const csv = ['pair_id,case,a,b,order,stage,delay_ms,round,calls_a,calls_b,steps_a,steps_b,ms_a,ms_b,terminal_a,terminal_b',
    ...pairs.map(({pair_id,case:id,a,b,order,stage,delayMs,round,A,B}) =>
      [pair_id,id,a,b,order,stage,delayMs,round,A.calls,B.calls,A.steps,B.steps,A.elapsedMs,B.elapsedMs,A.terminal,B.terminal].join(','))];
  const report = [
    '# Guarded action batches · ' + m.platform + ' · ' + m.phase,
    '',
    summary.passed ? 'PASS' : 'FAIL',
    '',
    [summary.measured + ' measured pairs',summary.warmup + ' warmup pairs',summary.fault + ' fault pairs'].join(', ') + '.',
    summary.matchedExpectations + '/' + summary.attempts + ' attempts matched their expected outcomes, including intentional faults.',
    'The loopback provider selects an eligible group whenever offered. Timings cover start_task through the terminal result. No paid model ran.',
    m.phase === 'smoke' ? 'Smoke checks do not establish a speedup.' : 'Intervals use 10,000 paired bootstrap draws stratified by scenario.',
    '',
    '| Control / treatment / set / delay (ms) | Pairs | Calls A → B | Saved | Median change | 95% interval | p95 A → B (ms) | Gates |',
    '|---|---:|---:|---:|---:|---|---:|---|',
    ...summary.results.map(({key,pairs,A,B,savings,change,ci,gates}) => '| ' + [
      key,pairs,A.calls + ' → ' + B.calls,pct(savings),pct(change),ci?.map(pct).join(' to ') ?? 'n/a',
      A.elapsedMs.p95.toFixed(1) + ' → ' + B.elapsedMs.p95.toFixed(1),gates.join(', ') || 'pass',
    ].join(' | ') + ' |'),
    '',
    '[Settings](manifest.json) · [Pairs](pairs.csv) · [Detailed metrics](summary.json)',
  ];
  const derived = {
    'pairs.csv': csv.join('\n') + '\n',
    'summary.json': JSON.stringify(summary, null, 2) + '\n',
    'report.md': report.join('\n') + '\n',
  };
  derived.SHA256SUMS = Object.entries({...raw,...derived}).map(([name,data]) => hash(data) + '  ' + name + '\n').join('');
  return {summary, derived};
}

export function finalize(dir) {
  const {summary,derived} = outputs(dir);
  for (const [name,data] of Object.entries(derived)) writeFileSync(join(dir,name),data,{flag:'wx'});
  return summary;
}

export function verify(dir) {
  const {summary, derived} = outputs(dir);
  for (const [name,data] of Object.entries(derived)) {
    assert(readFileSync(join(dir,name),'utf8') === data, 'mismatch in ' + name);
  }
  assert(summary.passed, 'benchmark gates failed');
  return summary;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const {values} = parseArgs({ options:{dir:{type:'string'}} });
  assert(values.dir, '--dir is required');
  const summary = verify(values.dir);
  console.log(summary.phase, 'verified', summary.measured, 'measured pairs and', summary.fault, 'fault pairs');
}
