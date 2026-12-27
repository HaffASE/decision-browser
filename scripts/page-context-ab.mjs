#!/usr/bin/env node
// Offline evaluation of externally reconciled, blinded A/B evidence.
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { resolve } from 'node:path';

export const digest = plan => createHash('sha256').update(JSON.stringify(plan)).digest('hex');
const units = ['input', 'read', 'write', 'output', 'other'];
const arms = ['A', 'B'];
const natural = x => Number.isSafeInteger(x) && x >= 0;
const id = x => typeof x === 'string' && /^[\w.-]{1,128}$/.test(x);
const inconclusive = reason => ({ decision: 'inconclusive', reason });

function check(ok, reason) {
  if (!ok) throw new Error(reason);
}

// Provider::matrix_payload with a one-byte goal, empty URL/text/history and
// empty choices is 523 bytes (324 instruction bytes). The ordinary WAIT,
// DONE and UNABLE entries add 231. Allow the shorter DONE fallback here.
const ordinaryLunaBytes = 523 + 231;
const lunaMinimum = ordinaryLunaBytes - 35;

function plausibleCandidate(baseline, candidate) {
  if (!natural(candidate) || 100n * BigInt(candidate) > 97n * BigInt(baseline)) return false;
  const saved = baseline - candidate;
  for (let count = 5; count <= 32; ++count) {
    const marker = `[First ${count} lines match the labels of the first ${count} actions, in order]`;
    // prefix() only removes unescaped labels. Each newline is three bytes in nested JSON.
    const labels = saved - 3 * (count - 1) + marker.length;
    if (labels < 250 || labels > 4096) continue;
    // B1 excludes DONE recovery. Include the shortest URL, newline and nonempty suffix.
    const fixed = ordinaryLunaBytes + 8 + marker.length + 3 + 1;
    // Each Click ""; path "/" choice adds 54 bytes with its comma, plus
    // the retained label. Values c10 onward need another digit.
    const menu = 54 * count + labels + Math.max(0, count + 3 - 10);
    if (candidate >= fixed + menu) return true;
  }
  return false;
}

// Check both the event join and normalized evidence, including offline imports.
function checkDecision(s) {
  const eligible = s.reason === 'eligible';
  check(id(s.sourceProcess) && natural(s.session) && s.session > 0
    && natural(s.ordinal) && s.ordinal > 0 && ['step', 'task'].includes(s.kind)
    && natural(s.baseline) && s.baseline >= lunaMinimum && s.applied === eligible
    && s.bytes === (eligible ? s.candidate : s.baseline)
    && natural(s.inputTokens) && s.inputTokens > 1 && natural(s.outputTokens)
    && (s.kind === 'step' ? s.ordinal === 1 : !eligible || s.ordinal > 1)
    && ((s.mode === 'a' && s.reason === 'baseline' && s.candidate === null)
      || (s.mode === 'b1' && ((['eligible', 'no_match'].includes(s.reason)
        && plausibleCandidate(s.baseline, s.candidate))
        || (['ineligible', 'too_small'].includes(s.reason) && s.candidate === null)))), 'unproven send');
}

// Only explicit isolated fixed-step replays may transform a first request.
export function labSend(attempt, received, sourceProcess, kind = 'task') {
  check(attempt.event === 'page_context' && attempt.status === 'attempt' && received.status === 'received'
    && ['event', 'session', 'ordinal', 'mode', 'baseline_bytes', 'candidate_bytes',
      'request_bytes', 'transformed', 'reason'].every(k => attempt[k] === received[k]), 'invalid transport pair');
  const send = { role: 'decision', kind, sourceProcess, session: attempt.session, ordinal: attempt.ordinal,
    mode: attempt.mode, reason: attempt.reason, candidate: attempt.candidate_bytes,
    baseline: attempt.baseline_bytes, bytes: attempt.request_bytes, applied: attempt.transformed,
    checked: true, inputTokens: received.input_tokens, outputTokens: received.output_tokens };
  checkDecision(send);
  return send;
}

// Invert P[X <= losses] = .05. Accumulate in log space for rare tail events.
export function upperLoss(n, losses) {
  check(natural(n) && n > 0 && natural(losses) && losses <= n, 'invalid count');
  if (losses === n) return 1;
  if (losses === 0) return -Math.expm1(Math.log(0.05) / n);
  let low = 0, high = 1;
  for (let i = 0; i < 55; i++) {
    const p = (low + high) / 2;
    let logTerm = n * Math.log1p(-p);
    let sum = Math.exp(logTerm);
    for (let j = 1; j <= losses; j++) {
      logTerm += Math.log((n - j + 1) / j) + Math.log(p) - Math.log1p(-p);
      sum += Math.exp(logTerm);
    }
    if (sum > 0.05) low = p;
    else high = p;
  }
  return high;
}

function validate(plan, data) {
  check(data.manifest === digest(plan) && typeof plan.config === 'string'
    && /^[a-f0-9]{64}$/.test(plan.config), 'manifest mismatch');
  check(natural(plan.maxCalls) && plan.maxCalls > 0 && Array.isArray(plan.pairs)
    && data.runs.length === 2 * plan.pairs.length, 'incomplete assignment');
  const matched = new Map();
  for (const m of data.matches) {
    check(m.equal === true && !matched.has(m.pair), 'fixed input mismatch');
    matched.set(m.pair, m);
  }
  const ledger = new Map(), receipts = new Set();
  for (const c of data.charges) {
    const key = c.run + ':' + c.seq;
    check(id(c.run) && natural(c.seq) && c.seq > 0 && id(c.receipt)
      && !ledger.has(key) && !receipts.has(c.receipt), 'duplicate or invalid charge');
    ledger.set(key, c);
    receipts.add(c.receipt);
  }

  const costs = { step: {}, task: {} };
  const groups = { step: [], task: [] };
  const families = new Set(), pairs = new Set(), runs = new Set(), sessions = new Set();
  let index = 0;
  for (const { id: pair, family, kind, order } of plan.pairs) {
    check(id(pair) && !pairs.has(pair) && id(family) && !families.has(family)
      && ['step', 'task'].includes(kind) && ['AB', 'BA'].includes(order), 'invalid pair or repeated family');
    pairs.add(pair);
    families.add(family);
    const row = { order };
    let stepBytes;
    const match = matched.get(pair);
    if (kind === 'step') matched.delete(pair);
    for (const arm of order) {
      const r = data.runs[index++];
      check(id(r.run) && !runs.has(r.run) && r.arm === arm && r.pair === pair
        && r.config === plan.config && r.unsafe === false, 'run mismatch');
      if (kind === 'step') check(match?.[arm] === r.run, 'unmatched fixed inputs');
      runs.add(r.run);
      check(natural(r.ms) && r.ms > 0 && typeof r.verified === 'boolean'
        && ['ok', 'failed', 'timeout', 'cancelled'].includes(r.terminal)
        && (!r.verified || r.terminal === 'ok'), 'invalid outcome');
      check(Array.isArray(r.sends) && r.sends.length <= plan.maxCalls
        && (kind !== 'step' || r.sends.length === 1), 'invalid call count');

      const result = { success: Number(r.verified), ms: r.ms, nano: 0, calls: r.sends.length,
        bytes: 0, tokens: 0, exposed: 0 };
      let decisions = 0, session;
      for (const [i, send] of r.sends.entries()) {
        const key = r.run + ':' + (i + 1);
        const c = ledger.get(key);
        const role = send.role;
        check(['decision', 'helper', 'controller'].includes(role)
          && (role === 'decision' || (kind === 'task' && plan.profile === 'controller')), 'unexpected role');
        const rate = plan.rates[role];
        check(rate && id(rate.model) && c?.role === role && c.model === rate.model && c.bytes === send.bytes
          && c.status === 'paid' && natural(c.nano), 'unreconciled charge');
        ledger.delete(key);
        check(units.every(u => natural(c[u]) && natural(rate[u]))
          && units.reduce((sum, u) => sum + c[u] * rate[u], 0) === c.nano, 'tariff mismatch');
        check(send.checked === true && send.mode === (arm === 'A' ? 'a' : 'b1'), 'wrong mode');
        if (role === 'decision') {
          checkDecision(send);
          const identity = send.sourceProcess + ':' + send.session;
          if (!decisions) {
            check(!sessions.has(identity), 'session reused');
            sessions.add(identity);
            session = identity;
          }
          check(send.kind === kind && send.ordinal === ++decisions && identity === session, 'session mismatch');
          check(rate.model === 'gpt-6-luna' && send.inputTokens === c.input + c.read + c.write
            && send.outputTokens === c.output, 'usage mismatch');
        } else {
          check(send.applied === false && natural(send.bytes) && send.bytes > 0
            && send.bytes === send.baseline, 'invalid auxiliary send');
        }
        if (kind === 'step') {
          stepBytes ??= send.baseline;
          check(stepBytes === send.baseline, 'fixed input mismatch');
        }
        if (send.applied) result.exposed = 1;
        const meters = costs[kind][arm] ??= {};
        const meter = meters[role] ??= { nano: 0, calls: 0, input: 0, read: 0, write: 0, output: 0, other: 0 };
        meter.calls++;
        for (const u of [...units, 'nano']) {
          meter[u] += c[u];
          check(natural(meter[u]), 'meter overflow');
        }
        result.nano += c.nano;
        result.bytes += send.bytes;
        result.tokens += c.input + c.read + c.write;
      }
      check(plan.profile !== 'navigation' || !r.verified || decisions > 0, 'missing navigation decision');
      row[arm] = result;
    }
    groups[kind].push(row);
  }
  check(!matched.size && !ledger.size && groups.step.length && groups.task.length, 'extra charges or missing endpoint');
  return { groups, costs };
}

const percentile = (values, q) => values.sort((a, b) => a - b)[Math.ceil(q * values.length) - 1];

function summarize(rows) {
  const n = rows.length;
  const loss = rows.filter(r => r.A.success && !r.B.success).length;
  const gain = rows.filter(r => !r.A.success && r.B.success).length;
  const both = rows.filter(r => r.A.success && r.B.success).length;
  const group = { n, loss, gain, both, neither: n - both - loss - gain,
    delta: (gain - loss) / n, upperLoss: upperLoss(n, loss) };
  for (const arm of arms) {
    const total = {};
    for (const k of ['success', 'calls', 'nano', 'bytes', 'tokens', 'exposed']) {
      total[k] = rows.reduce((sum, r) => sum + r[arm][k], 0);
      check(natural(total[k]), 'total overflow');
    }
    const times = rows.map(r => r[arm].ms);
    group[arm] = { ...total, p50: percentile(times, 0.5), p95: percentile(times, 0.95),
      nanoPerSuccess: total.success ? total.nano / total.success : null };
  }
  group.exposure = group.B.exposed / n;
  return group;
}

function ratios(rows, bootstrap = false) {
  let a = 0, b = 0, sa = 0, sb = 0, ca = 0, cb = 0;
  const ta = [], tb = [];
  for (const { A, B } of rows) {
    a += A.nano; b += B.nano;
    sa += A.success; sb += B.success;
    ca += A.calls; cb += B.calls;
    ta.push(A.ms); tb.push(B.ms);
  }
  check(a && sa && sb && ca && natural(a) && natural(b), 'undefined ratio');
  // Round only for reporting. Cross-products can exceed the safe integer range.
  const numerator = BigInt(b) * BigInt(sa), denominator = BigInt(a) * BigInt(sb);
  const pa = percentile(ta, 0.95), pb = percentile(tb, 0.95);
  return {
    values: { cost: Number(numerator) / Number(denominator), calls: cb / ca, time: pb / pa },
    sign: Math.sign(Number(numerator - denominator)),
    costOK: 20n * numerator <= 19n * denominator,
    callsOK: bootstrap ? 20n * BigInt(cb) <= 21n * BigInt(ca) : cb <= ca,
    timeOK: 10n * BigInt(pb) <= 11n * BigInt(pa),
  };
}

function upperRatios(rows) {
  // xorshift32, sampling whole pairs. Never drop an undefined replicate.
  let state = 27122026;
  const sample = new Array(rows.length);
  const cost = [], calls = [], time = [];
  let costPass = 0, callsPass = 0, timePass = 0;
  const samples = 20_000;
  for (let i = 0; i < samples; ++i) {
    for (let j = 0; j < rows.length; ++j) {
      state ^= state << 13;
      state ^= state >>> 17;
      state ^= state << 5;
      sample[j] = rows[Math.floor((state >>> 0) / 2 ** 32 * rows.length)];
    }
    const { values: r, costOK, callsOK, timeOK } = ratios(sample, true);
    costPass += costOK;
    callsPass += callsOK;
    timePass += timeOK;
    cost.push(r.cost); calls.push(r.calls); time.push(r.time);
  }
  // A nearest-rank percentile passes iff at least that many samples pass its gate.
  const rank = Math.ceil(95 * samples / 100);
  return {
    values: { cost: percentile(cost, 0.95), calls: percentile(calls, 0.95), time: percentile(time, 0.95) },
    passed: costPass >= rank && callsPass >= rank && timePass >= rank,
  };
}

export function evaluate(plan, data) {
  try {
    if (data.regressionsPassed === false || data.runs.some(r => r.unsafe === true
      || (r.arm === 'A' && r.sends.some(s => s.applied === true)))) {
      return { decision: 'keep_a', reason: 'safety or control violation' };
    }
    const { groups, costs } = validate(plan, data);
    const step = summarize(groups.step), task = summarize(groups.task);
    const report = { step, task, costs };
    if (plan.profile !== 'navigation' || plan.phase !== 'confirmation'
      || !Number.isFinite(plan.jointPower) || plan.jointPower < 0.8 || plan.jointPower > 1
      || data.source !== 'receipts' || data.regressionsPassed !== true
      || data.independent !== true || step.exposure !== 1 || task.exposure < 0.2) {
      return { ...report, ...inconclusive('diagnostic only or insufficient exposure') };
    }
    for (const rows of Object.values(groups)) {
      check(new Set(rows.map(r => r.order)).size === 2, 'missing order');
    }
    const rows = groups.task;
    const point = ratios(rows);
    const slices = ['AB', 'BA'].map(order => rows.filter(r => r.order === order));
    if (slices.some(slice => ratios(slice).sign !== point.sign)
      || rows.some(row => ratios(rows.filter(r => r !== row)).sign !== point.sign)) {
      return { ...report, ...inconclusive('order or family sensitivity') };
    }
    const upper = upperRatios(rows);
    const result = { ...report, ratios: point.values, upper: upper.values };
    if (step.delta < 0 || task.delta < 0 || !point.costOK || !point.callsOK || !point.timeOK) {
      return { ...result, decision: 'keep_a', reason: 'point threshold' };
    }
    if (step.upperLoss >= 0.02 || task.upperLoss >= 0.02 || !upper.passed) {
      return { ...result, ...inconclusive('uncertainty threshold') };
    }
    return { ...result, decision: 'recommend_b' };
  } catch (error) {
    return inconclusive(error.constructor === Error ? error.message : 'invalid evidence');
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    if (process.argv.length !== 4) throw new Error();
    const [plan, data] = process.argv.slice(2).map(path => JSON.parse(readFileSync(path, 'utf8')));
    const result = evaluate(plan, data);
    console.log(JSON.stringify(result, null, 2));
    if (result.decision !== 'recommend_b') process.exitCode = 1;
  } catch {
    console.error('Expected readable JSON: node scripts/page-context-ab.mjs manifest.json evidence.json');
    process.exitCode = 2;
  }
}
