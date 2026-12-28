#!/usr/bin/env node
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { isDeepStrictEqual as equal } from 'node:util';

const cases = ['F1','F2-0','F2-120','F3','G1','G2','G3','G3-reverse','G4','G5','G6','N1','N2','N3','C1','C2','C2-spa'];
const aaCases = ['F1','F2-120','G1','N1','C1'];
const sha = /^[0-9a-f]{64}$/;
const revision = /^[0-9a-f]{40}$/;
const numeric = (v) => Number.isFinite(v) && v >= 0;

function check(ok, reason) {
  if (!ok) throw new Error(reason);
}

function fields(row, names) {
  check(row && equal(Object.keys(row).sort(), names.split(' ').sort()), 'unexpected or missing fields');
}

function median(values) {
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
}

function sideStats(values) {
  const sorted = [...values].sort((a, b) => a - b);
  return {p50: median(sorted), p95: sorted[Math.ceil(0.95 * sorted.length) - 1], worst: sorted.at(-1)};
}

// Ratios are paired by case and round before aggregation, never ratios of medians.
function metrics(pairs, key) {
  const a = pairs.map(p => p.A[key]);
  const b = pairs.map(p => p.B[key]);
  check(pairs.length > 0 && [...a,...b].every(v => numeric(v) && v > 0), 'missing or nonpositive duration');
  return {
    A: sideStats(a), B: sideStats(b),
    savedMs: median(a.map((v, i) => v - b[i])),
    change: median(a.map((v, i) => (b[i] - v) / v)),
    wins: a.filter((v, i) => v > b[i]).length,
  };
}

const increments = Array.from({length: 3}, () => ({name:'increment'}));
const uiEffects = {
  counter: increments,
  autocomplete: [{name:'selected',query:'orbital'}],
  delayed_menu: [{name:'open'},{name:'section',section:'science'}],
  loading_overlay: [{name:'load'},{name:'confirm'}],
  background_stream: increments,
};

// This reports regression against the current release, separate from the historical
// 10% improvement requirement in the Rust example against the fixed-wait baseline.
export function summarizeUi(report) {
  const n = report.pairs_per_case;
  check(report.schema === 'decision-browser-ui-settle-ab-v1' && n === 10 &&
    report.delay_ms === 150 && report.samples.length === 2 * n * Object.keys(uiEffects).length,
    'UI schedule');
  let sequence = 0;
  const byCase = {};
  for (const [name, expected] of Object.entries(uiEffects)) {
    const pairs = [];
    for (let pair = 0; pair < n; pair++) {
      const order = pair % 2 ? ['candidate','baseline'] : ['baseline','candidate'];
      const rows = {};
      for (const side of order) {
        const r = report.samples[sequence];
        const digest = report[side + '_executable_sha256'];
        const revs = report[side + '_source_revisions'];
        check(r.sequence === sequence++ && r.case === name && r.pair === pair &&
          r.side === side && equal(r.pair_order, order) && r.delay_ms === 150, 'UI order');
        check(r.schema === 'decision-browser-ui-settle-sample-v1' && r.provenance_valid === true &&
          r.source_tree_dirty === 'false' && revision.test(r.source_revision) &&
          revs.length === n * 5 && revs.every(v => v === r.source_revision) &&
          sha.test(digest) && r.executable_sha256 === digest && r.arch === report.arch &&
          r.os === report.os, 'UI provenance');
        check(r.verified === true && r.checks_passed === true && r.exact_effects === true &&
          r.provider_calls === 0 && r.exit_code === 0 && r.extra_effects === false &&
          r.outcome_unknown === false && r.error === null && r.oracle.success === true &&
          equal(r.oracle.expected, expected) && equal(r.oracle.observed, expected) &&
          r.completed_actions === (expected === increments ? 3 : 2), 'UI outcome');
        rows[side === 'baseline' ? 'A' : 'B'] = r;
      }
      pairs.push(rows);
    }
    const browser = metrics(pairs, 'browser_ms');
    const task = metrics(pairs, 'end_to_end_ms');
    byCase[name] = {n, browser, task, passed: browser.change <= 0.05 && task.change <= 0.05};
  }
  return {passed: Object.values(byCase).every(row => row.passed), byCase};
}

function validateManifest(m) {
  fields(m, 'mode cases pairs platform arch node chrome rust sha256 limits source');
  fields(m.source, 'A B');
  fields(m.sha256, 'A B driver fixtures verifier chrome');
  check(Object.values(m.sha256).every(v => typeof v === 'string' && sha.test(v)) &&
    Object.values(m.source).every(v => typeof v === 'string' && revision.test(v)), 'missing digest or revision');
  check(['linux','darwin'].includes(m.platform) && ['arm64','x64'].includes(m.arch) &&
    /^v\d+\.\d+\.\d+$/.test(m.node) && /^(Google Chrome(?: for Testing)?|Chromium) [\w. ()+-]+$/.test(m.chrome) &&
    /^rustc [\w. ()+-]+$/.test(m.rust), 'invalid toolchain');
  check(equal(m.limits, {max_provider_calls:8,max_steps:6}), 'changed limits');
  check(['aa','ab','overhead','smoke','pilot'].includes(m.mode) &&
    Number.isInteger(m.pairs) && m.pairs > 0 && m.pairs <= 100 && Array.isArray(m.cases) &&
    m.cases.length > 0 && new Set(m.cases).size === m.cases.length &&
    m.cases.every(name => cases.includes(name)), 'invalid matrix');
  if (m.mode === 'ab') {
    check(m.source.A === '34b1315430dcac6f2e4060bf8ddf06321b2eb8b7' &&
      /^rustc 1\.100\.0(?: |$)/.test(m.rust), 'unqualified base revision or compiler');
    check(m.pairs === 20 && equal(m.cases, cases) && m.sha256.A !== m.sha256.B &&
      m.source.A !== m.source.B, 'AB qualification schedule or identity');
  }
  if (m.mode === 'aa') check(m.pairs === 4 && equal(m.cases, aaCases), 'AA schedule');
  if (m.mode === 'pilot') check(m.pairs === 1 && equal(m.cases, cases), 'pilot schedule');
  if (m.mode === 'overhead') check(m.pairs === 4 && equal(m.cases, ['F1','G1']), 'overhead schedule');
  if (['aa','overhead','pilot'].includes(m.mode)) {
    check(m.sha256.A === m.sha256.B && m.source.A === m.source.B, 'expected identical builds');
  }
}

const firstAction = name => name.startsWith('C2') ? 'click' : name === 'F3' ? 'select' : 'fill';
const dom = {
  G3: ['fill','interim','result'],
  'G3-reverse': ['fill','interim','ignored','result'],
  G4: ['fill','local','result'], G5: ['old','fill','result'],
  G6: ['fill','interim','hidden','result'], N1: ['fill'], N3: ['fill','local'],
  'C2-spa': ['click','route','result'],
};
const requests = {
  G3: ['get1-start','get2-start','get1-end','get2-end'],
  'G3-reverse': ['get1-start','get2-start','get2-end','get1-end'],
  N2: ['get1-start','sse-start','get1-cancel','sse-cancel'],
  N3: ['get1-start','get1-cancel'],
  C2: ['details'],
};
const network = new Set(['document','favicon','get2-cancel',...Object.values(requests).flat()]);
const allowedEvents = new Set([...network,...Object.values(dom).flat(),'select','invalid','unexpected']);

function effects(name, events, observe) {
  const ui = events.filter(e => !network.has(e.kind)).map(e => e.kind);
  const http = events.filter(e => network.has(e.kind) && e.kind !== 'favicon').map(e => e.kind);
  const expected = requests[name] ?? (/^G[1245]$/.test(name) ? ['get1-start','get1-end'] : []);
  if (name === 'N2') {
    // Both connections run concurrently. Only their internal ordering is fixed.
    if (http.indexOf('get1-start') >= http.indexOf('get1-cancel') ||
        http.indexOf('sse-start') >= http.indexOf('sse-cancel')) return false;
    http.splice(1, http.length - 1, ...http.slice(1).sort());
  }
  return equal(ui, observe ? dom[name] ?? [firstAction(name),'result'] : []) &&
    equal(http, ['document', ...(name === 'N2' ? [...expected].sort() : expected)]);
}

function group(rows, total, type) {
  const grouped = new Map();
  let previous = 0;
  for (const r of rows) {
    check(Number.isInteger(r.id) && r.id >= 1 && r.id <= total && r.id >= previous, 'journal attempt ID');
    previous = r.id;
    if (type === 'event') {
      fields(r,'id kind ms');
      check(numeric(r.ms) && allowedEvents.has(r.kind), 'invalid event');
    } else {
      fields(r,'id kind choice useful requestMs replyMs');
      check(['decision','text'].includes(r.kind) && typeof r.useful === 'boolean' &&
        ['fill','select','click','done','wait','unable','text','invalid'].includes(r.choice) &&
        (r.choice === 'invalid' || (r.kind === 'text') === (r.choice === 'text')) && numeric(r.requestMs) &&
        numeric(r.replyMs) && r.requestMs <= r.replyMs, 'invalid provider call');
    }
    if (!grouped.has(r.id)) grouped.set(r.id, []);
    grouped.get(r.id).push(r);
  }
  return grouped;
}

function measure(r, calls, events, failures) {
  fields(r, 'id case round side observe oracle success usage steps status startMs endMs closeMs');
  check([r.observe,r.oracle,r.success].every(v => typeof v === 'boolean') &&
    ['ok','failed'].includes(r.status) && [r.startMs,r.endMs,r.closeMs].every(numeric) &&
    [r.usage,r.steps].every(v => Number.isInteger(v) && v >= 0), 'attempt schema');
  const expect = (ok, reason) => { if (!ok) failures.push(r.id + ':' + reason); };
  const text = calls.filter(c => c.kind === 'text').length;
  const decisions = calls.length - text;
  const generation = r.case === 'C1' ? 1 : 0;
  const later = calls.slice(1 + generation);
  const t0 = calls[generation]?.replyMs;
  const useful = later.find(c => c.useful);
  expect(r.startMs < r.endMs && r.endMs <= r.closeMs, 'task timing');
  expect(events.every(e => e.ms >= r.startMs &&
    (network.has(e.kind) || (e.ms >= t0 && e.ms <= r.endMs))), 'event timing');
  expect(!calls.some(c => c.choice === 'invalid'), 'invalid HTTP request');
  expect(r.success && r.oracle && r.status === 'ok' && effects(r.case, events, r.observe) &&
    events.every((e, i) => !i || e.ms >= events[i-1].ms), 'outcome');
  expect(calls.every((c,i) => c.requestMs >= (i ? calls[i-1].replyMs : r.startMs) &&
    c.replyMs <= r.endMs) && calls[0]?.choice === firstAction(r.case) && !calls[0].useful &&
    text === generation && (!generation || calls[1]?.choice === 'text') &&
    later.length > 0 && later.every((c,i) => i === later.length - 1 ?
      c.choice === 'done' && c.useful : c.choice === 'wait' && !c.useful), 'decision sequence');
  expect(calls.length === r.usage && r.usage <= 8 && r.steps === later.length &&
    r.steps <= 6, 'provider accounting');
  const latency = useful?.requestMs - t0;
  const first = later[0]?.requestMs - t0;
  expect(latency > 0 && first > 0, 'observation timing');
  return {latency, first, firstUseful: later[0]?.useful === true, task:r.endMs-r.startMs,
    usage:r.usage, http:calls.length, decisions, text, start:r.startMs, close:r.closeMs-r.endMs};
}

export function summarize(m, attempts, calls, events) {
  validateManifest(m);
  const sides = m.mode === 'pilot' ? 1 : 2;
  const count = m.cases.length * m.pairs * sides;
  check(attempts.length === count, 'incomplete schedule');
  const byAttempt = group(calls, count, 'call');
  const traces = group(events, count, 'event');
  const groups = Object.fromEntries(m.cases.map(name => [name, []]));
  const failures = [];
  let i = 0;
  for (let round = 1; round <= m.pairs; round++) {
    for (const name of m.cases) {
      const order = sides === 1 ? ['A'] : round % 2 ? ['A','B'] : ['B','A'];
      const pair = {};
      const before = failures.length;
      for (const side of order) {
        const r = attempts[i++];
        check(r.id === i && r.round === round && r.side === side && r.case === name &&
          r.observe === !(m.mode === 'overhead' && side === 'B'), 'attempt order');
        pair[side] = measure(r, byAttempt.get(i) ?? [], traces.get(i) ?? [], failures);
      }
      // Include failed attempts in request accounting, but not in latency samples.
      if (failures.length === before) groups[name].push(pair);
      if (sides === 1) continue;
      const {A,B} = pair;
      for (const key of ['usage','http','decisions','text']) {
        if (B[key] > A[key]) failures.push(name + ':' + round + ':more ' + key);
      }
      if (!B.firstUseful && (A.firstUseful || (m.mode === 'ab' && /^[FG]/.test(name)))) {
        failures.push(name + ':' + round + ':first observation');
      }
    }
  }
  const byCase = {};
  for (const [name, pairs] of Object.entries(groups)) {
    const n = pairs.length;
    const stats = byCase[name] = {n};
    for (const side of sides === 1 ? ['A'] : ['A','B']) {
      const total = key => pairs.reduce((s, p) => s + Number(p[side][key]), 0);
      const all = attempts.filter(r => r.case === name && r.side === side);
      const received = all.flatMap(r => byAttempt.get(r.id) ?? []);
      const text = received.filter(c => c.kind === 'text').length;
      stats[side] = {firstUseful:total('firstUseful'),decisions:received.length-text,text,
        http:received.length,usage:all.reduce((s,r) => s+r.usage,0)};
      if (n) {
        stats[side].startup = sideStats(pairs.map(p => p[side].start));
        stats[side].shutdown = sideStats(pairs.map(p => p[side].close));
      }
    }
    if (sides === 1 || !n) continue;
    const l = stats.useful = metrics(pairs, 'latency');
    stats.first = metrics(pairs, 'first');
    stats.task = metrics(pairs, 'task');
    if (m.mode === 'aa' && ['F1','F2-120','N1'].includes(name) && Math.abs(l.change) > 0.05) {
      failures.push(name + ':unstable AA');
    }
    if (m.mode !== 'ab') continue;
    const fast = name.startsWith('F');
    if (fast ? l.savedMs < 100 || l.change > -0.15 : l.change > 0.05) failures.push(name + ':median');
    if (l.B.p95 > l.A.p95 + (fast ? 50 : 100)) failures.push(name + ':tail');
    if (stats.task.change > 0.05) failures.push(name + ':task');
    if (name === 'N3' && l.B.p95 > 650) failures.push('N3:long poll');
    if (name === 'N2' && l.B.p95 > byCase.F1.useful?.B.p95 + 100) failures.push('N2:noise');
  }
  return {mode:m.mode, attempts:count, passed:failures.length === 0, failures, byCase};
}

function evidence(path) {
  const read = name => readFileSync(join(path, name), 'utf8');
  const jsonl = name => read(name + '.jsonl').trimEnd().split('\n').filter(Boolean).map(v => JSON.parse(v));
  return summarize(JSON.parse(read('manifest.json')), jsonl('attempts'), jsonl('calls'), jsonl('events'));
}

export function verify(path, frozenManifest) {
  if (frozenManifest !== undefined) {
    check(equal(JSON.parse(readFileSync(join(path,'manifest.json'),'utf8')),
      JSON.parse(readFileSync(frozenManifest,'utf8'))), 'frozen manifest mismatch');
  }
  const files = new Set(['manifest.json','attempts.jsonl','calls.jsonl','events.jsonl','summary.json','report.md']);
  for (const line of readFileSync(join(path,'SHA256SUMS'),'utf8').trimEnd().split('\n')) {
    const [digest, name] = line.split('  ');
    check(line === digest + '  ' + name && files.delete(name), 'unexpected checksum entry');
    check(createHash('sha256').update(readFileSync(join(path,name))).digest('hex') === digest, 'digest mismatch');
  }
  check(!files.size, 'incomplete checksum list');
  const summary = evidence(path);
  check(equal(summary, JSON.parse(readFileSync(join(path,'summary.json'),'utf8'))), 'summary mismatch');
  return summary;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const args = process.argv.slice(2);
    const index = args.indexOf('--manifest');
    const frozen = index < 0 ? undefined : args.splice(index, 2)[1];
    const [mode,path] = args;
    check(index < 0 ? args.length === (['--ui','--summarize'].includes(mode) ? 2 : 1) :
      frozen && args.length === 1 && !mode.startsWith('--'), 'usage: RUN [--manifest FILE]');
    const result = mode === '--ui' ? summarizeUi(JSON.parse(readFileSync(path,'utf8'))) :
      mode === '--summarize' ? evidence(path) : verify(mode, frozen);
    console.log(JSON.stringify(result, null, 2));
    if (!result.passed) process.exitCode = 1;
  } catch (error) {
    console.error(error instanceof SyntaxError ? 'invalid JSON' : error.message);
    process.exitCode = 1;
  }
}
