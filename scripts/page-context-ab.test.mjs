import test from 'node:test';
import assert from 'node:assert/strict';
import { evaluate, upperLoss, digest, labSend } from './page-context-ab.mjs';

function study(n = 4) {
  const config = 'a'.repeat(64);
  const plan = {
    config, profile: 'navigation', phase: 'confirmation', maxCalls: 8, jointPower: 0.82,
    rates: { decision: { model: 'gpt-6-luna', input: 10, read: 1, write: 12, output: 0, other: 0 } },
    pairs: [],
  };
  const evidence = { independent: true, regressionsPassed: true, source: 'receipts', runs: [], charges: [], matches: [] };
  for (const kind of ['step', 'task']) {
    for (let i = 0; i < n; ++i) {
      const id = kind + i, order = i % 2 ? 'AB' : 'BA';
      plan.pairs.push({ id, kind, order, family: 'f-' + id });
      if (kind === 'step') evidence.matches.push({ pair: id, A: id + 'A', B: id + 'B', equal: true });
      for (const arm of order) {
        const run = id + arm, sent = kind === 'step' ? 1 : 2;
        const sends = [];
        for (let seq = 1; seq <= sent; ++seq) {
          const applied = arm === 'B' && seq === sent;
          const input = applied ? 100 : 200;
          sends.push({ role: 'decision', mode: arm === 'A' ? 'a' : 'b1', applied, kind,
            sourceProcess: run, session: 1, ordinal: seq, candidate: arm === 'A' ? null : 3200,
            reason: arm === 'A' ? 'baseline' : applied ? 'eligible' : 'no_match',
            inputTokens: input + 15, outputTokens: 0, baseline: 3600, bytes: applied ? 3200 : 3600, checked: true });
          evidence.charges.push({ run, seq, receipt: run + '-' + seq, role: 'decision', model: 'gpt-6-luna',
            status: 'paid', bytes: sends.at(-1).bytes, input, read: 10, write: 5, output: 0, other: 0, nano: input * 10 + 70 });
        }
        evidence.runs.push({ run, pair: id, arm, config, unsafe: false, ms: 120, terminal: 'ok',
          verified: true, sends });
      }
    }
  }
  return [plan, evidence];
}

function score([plan, data]) {
  data.manifest = digest(plan);
  return evaluate(plan, data);
}

test('exact one-sided loss limit includes the zero-loss boundary', () => {
  assert.ok(upperLoss(48, 0) > 0.06);
  assert.ok(upperLoss(148, 0) > 0.02);
  assert.ok(upperLoss(149, 0) < 0.02);
  assert.ok(upperLoss(600, 6) < 0.02);
  assert.ok(upperLoss(600, 7) > 0.02);
  assert.equal(upperLoss(600, 600), 1);
});

test('only a full paired confirmation can qualify, keeping fixed steps out of task costs', () => {
  const report = score(study(149));
  assert.equal(report.decision, 'recommend_b');
  assert.equal(report.task.A.nano, 149 * 4140);
  assert.equal(report.task.B.nano, 149 * 3140);
  assert.equal(report.task.B.calls, 298);
  assert.equal(report.task.exposure, 1);
  assert.equal(report.upper.cost, report.ratios.cost);
  assert.equal(score(study()).decision, 'inconclusive');
});

test('an independently unconfirmed task still costs money and counts as a loss', () => {
  const pair = study(20);
  pair[1].runs.find(x => x.run === 'task0B').verified = false;
  const result = score(pair);
  assert.equal(result.task.B.nano, 20 * 3140);
  assert.equal(result.task.B.success, 19);
  assert.equal(result.task.loss, 1);
  assert.equal(result.decision, 'keep_a');
});

test('no promotion on inadequate evidence', () => {
  for (const change of [
    (p, e) => e.matches.pop(), (p, e) => e.matches[0].equal = false,
    (p, e) => e.matches[0].B = 'step2B', (p, e) => e.runs[0].sends[0].baseline++,
    (p, e) => e.runs[0].sends[0].mode = 'shadow', (p, e) => e.charges[0].bytes++,
    (p, e) => Object.assign(e.charges[0], { input: 1, read: 0, write: 0, nano: 10, output: 1 }),
    (p, e) => Object.assign(e.charges[0], { input: 0, read: 0, write: 0, nano: 0 }),
    (p, e) => e.runs.pop(), (p, e) => e.charges.pop(),
    (p, e) => e.charges.push(e.charges[0]), (p, e) => e.charges[0].nano++,
    (p, e) => e.charges[0].status = 'unknown', (p, e) => e.charges[0].input = null,
    (p, e) => e.runs[0].sends[0].checked = false, (p, e) => e.runs[0].config = 'b'.repeat(64),
    (p, e) => e.runs.reverse(), (p, e) => e.runs.forEach(x => x.verified = false),
    (p, e) => e.independent = false, (p, e) => e.source = 'synthetic',
    p => p.pairs[1].family = p.pairs[0].family, p => p.phase = 'pilot',
    (p, e) => e.runs.filter(x => x.pair.startsWith('task')).forEach(x => {
      x.sends.forEach(send => { send.applied = false; send.bytes = send.baseline;
        if (send.mode === 'b1') send.reason = 'no_match';
        e.charges.find(c => c.run === x.run && c.seq === x.sends.indexOf(send) + 1).bytes = send.bytes; });
    }),
  ]) {
    const pair = study(149);
    change(...pair);
    assert.equal(score(pair).decision, 'inconclusive', change.toString());
  }
});

test('safety and A contamination take precedence over missing receipts', () => {
  for (const change of [r => r.unsafe = true, r => r.sends[0].applied = true]) {
    const pair = study();
    change(pair[1].runs.find(r => r.arm === 'A'));
    pair[1].charges.pop();
    assert.equal(score(pair).decision, 'keep_a');
  }
});

test('diagnostic controller profile separates charges by role', () => {
  const [p, e] = study();
  p.profile = 'controller';
  const r = e.runs.find(x => x.pair === 'task0');
  for (const role of ['controller', 'helper']) {
    p.rates[role] = { ...p.rates.decision, model: 'example', output: 5 };
    r.sends.push({ ...r.sends[0], role });
    e.charges.push({ run: r.run, seq: r.sends.length, receipt: role, role, model: 'example',
      bytes: 3600, status: 'paid', input: 10, read: 5, write: 0, output: 2, other: 0, nano: 115 });
  }
  const report = score([p, e]);
  assert.equal(report.decision, 'inconclusive');
  assert.equal(report.costs.task.B.controller.nano, 115);
  assert.equal(report.task.B.nano, 4 * 3140 + 230);
});

test('point guardrails include slower tail and additional sends, even with savings', () => {
  for (const delay of [true, false]) {
    const pair = study(20);
    const e = pair[1];
    for (const r of e.runs.filter(x => x.run.startsWith('task') && x.arm === 'B')) {
      if (delay) r.ms += 20;
      else {
        r.sends.push({ ...r.sends[0], ordinal: 3, inputTokens: 25 });
        e.charges.push({ ...e.charges.find(c => c.run === r.run), seq: 3, input: 10, nano: 170,
          receipt: r.run + '-3' });
      }
    }
    assert.equal(score(pair).decision, 'keep_a');
  }
});

test('a different manifest or different cost signs by order block inference', () => {
  const [p, e] = study(20);
  e.manifest = digest(p);
  p.maxCalls++;
  assert.equal(evaluate(p, e).reason, 'manifest mismatch');
  for (const r of e.runs.filter(x => /^task[0-9]*[13579]B$/.test(x.run))) {
    r.sends[0].inputTokens = 365;
    Object.assign(e.charges.find(c => c.run === r.run), { input: 350, nano: 3570 });
  }
  assert.equal(score([p, e]).reason, 'order or family sensitivity');
});

test('lab evidence requires a matching response instead of a local candidate', () => {
  const a = { event: 'page_context', status: 'attempt', session: 1, ordinal: 2,
    baseline_bytes: 3600, candidate_bytes: 3200, request_bytes: 3200,
    transformed: true, mode: 'b1', reason: 'eligible' };
  const b = { ...a, status: 'received', input_tokens: 115, output_tokens: 0 };
  assert.deepEqual(labSend(a, b, 'task0B'), study()[1].runs.find(r => r.run === 'task0B').sends[1]);
  for (const change of [{ ordinal: 1 }, { ordinal: 1, reason: 'no_match' }, { reason: 'no_match' },
    { reason: 'ineligible' }, { mode: 'shadow' }, { mode: 'a' }, { candidate_bytes: null },
    { baseline_bytes: 3210 }, { transformed: false }]) {
    assert.throws(() => labSend({ ...a, ...change }, { ...b, ...change }, 'proc1'));
  }
  assert.throws(() => labSend(a, { ...b, output_tokens: null }, 'proc1'));
  assert.equal(labSend({ ...a, ordinal: 1 }, { ...b, ordinal: 1 }, 'proc2', 'step').ordinal, 1);
  for (const change of [{ status: 'unknown' }, { session: 2 }, { request_bytes: 3600 }]) {
    assert.throws(() => labSend(a, { ...b, ...change }, 'proc1'), /invalid transport pair/);
  }
});

test('raw and normalized B1 savings must fit the prefix bounds and reach 3%', () => {
  for (const [full, saved, accepted] of [[7000, 210, true], [7000, 209, false],
    [4000, 197, true], [4000, 196, false], [12000, 4122, true], [12000, 4123, false],
    [1200, 1199, false], [4123, 4122, false], [8000, 4122, false],
    [1548, 197, true], [1547, 197, false], [10804, 4122, true], [10803, 4122, false],
    [30000, 28000, false]]) {
    for (const applied of [true, false]) {
      const pair = study();
      const e = pair[1];
      const send = e.runs.find(r => r.run === 'task0B').sends[Number(applied)];
      send.baseline = full;
      send.candidate = full - saved;
      send.bytes = applied ? send.candidate : full;
      e.charges.find(c => c.run === 'task0B' && c.seq === send.ordinal).bytes = send.bytes;
      assert.equal(score(pair).reason, accepted ? 'uncertainty threshold' : 'unproven send');
      const attempt = { event: 'page_context', status: 'attempt', session: 1, ordinal: send.ordinal,
        baseline_bytes: full, candidate_bytes: send.candidate, request_bytes: send.bytes,
        transformed: applied, mode: 'b1', reason: send.reason };
      const join = () => labSend(attempt, { ...attempt, status: 'received',
        input_tokens: send.inputTokens, output_tokens: 0 }, 'task0B');
      if (accepted) assert.deepEqual(join(), send);
      else assert.throws(join, /unproven send/);
    }
  }
});

test('unchanged Luna sends also require room for the envelope and menu', () => {
  for (const reason of ['baseline', 'too_small', 'ineligible']) {
    const pair = study();
    const e = pair[1];
    const run = reason === 'baseline' ? 'task0A' : 'task0B';
    const send = e.runs.find(r => r.run === run).sends[0];
    Object.assign(send, { baseline: 1, bytes: 1, candidate: null, reason });
    e.charges.find(c => c.run === run && c.seq === 1).bytes = 1;
    assert.equal(score(pair).reason, 'unproven send');
    const attempt = { event: 'page_context', status: 'attempt', session: 1, ordinal: 1,
      baseline_bytes: 1, candidate_bytes: null, request_bytes: 1,
      transformed: false, mode: send.mode, reason };
    assert.throws(() => labSend(attempt, { ...attempt, status: 'received',
      input_tokens: send.inputTokens, output_tokens: 0 }, run), /unproven send/);
  }
});

test('the inclusive 5% cost gate is exact at the point and across bootstrap samples', () => {
  for (const [first, second, decision] of [
    [0, 0, 'recommend_b'], [-1, 0, 'recommend_b'], [1, 0, 'keep_a'],
    [1, -1, 'inconclusive'], // Same point estimate, but the upper bound misses.
  ]) {
    const [p, e] = study(149);
    const charges = new Map(e.charges.map(c => [c.receipt, c]));
    for (const r of e.runs.filter(r => r.pair.startsWith('task'))) {
      // A totals 600020 and B totals 570019 before the one-nanodollar adjustment.
      const x = Number(r.pair.slice(4)) < 52 ? 202 : 201;
      const adjustment = r.run === 'task0B' ? first : r.run === 'task1B' ? second : 0;
      const total = (r.arm === 'A' ? 20 : 19) * x + adjustment;
      const c = charges.get(r.run + '-2');
      c.nano = total - charges.get(r.run + '-1').nano;
      c.input = 0;
      c.write = 0;
      c.read = r.sends[1].inputTokens = c.nano;
    }
    const report = score([p, e]);
    assert.equal(report.decision, decision);
    if (second) assert.equal(report.reason, 'uncertainty threshold');
    if (!first) {
      assert.equal(report.ratios.cost, 0.95);
      assert.equal(report.upper.cost, 0.95);
    }
  }
});

test('normalized records cannot switch sessions, replay decisions or invent successes', () => {
  for (const change of [
    (r, e) => { r.sends = []; e.charges = e.charges.filter(c => c.run !== r.run); },
    r => r.sends[1].ordinal = 1, r => r.sends[1].ordinal = 3,
    r => r.sends[1].session = 2, r => r.sends[1].sourceProcess = 'other',
    r => r.sends.forEach(s => s.sourceProcess = 'step0B'),
    r => r.sends[1].reason = 'no_match', r => r.sends[1].candidate = 3199,
    r => r.sends[1].outputTokens = 234, r => delete r.sends[1].outputTokens,
    r => r.sends[0].candidate = 3599, r => r.sends[1].kind = 'step',
  ]) {
    const pair = study(149);
    change(pair[1].runs.find(r => r.run === 'task0B'), pair[1]);
    assert.equal(score(pair).decision, 'inconclusive', change.toString());
  }
});
