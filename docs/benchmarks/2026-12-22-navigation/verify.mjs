// Offline arithmetic checks. Node.js 20+, no dependencies or model calls.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
const file = name => new URL(name, import.meta.url);
function read(name) {
  const lines = readFileSync(file(name), 'utf8').trimEnd().split(/\r?\n/);
  const fields = lines.shift().split(',');
  return lines.map(line => {
    const values = [];
    let quoted = false, value = '';
    for (let i = 0; i < line.length; i++) {
      const c = line[i];
      if (c === '"') {
        if (quoted && line[i + 1] === '"') { value += '"'; i++; }
        else quoted = !quoted;
      } else if (c === ',' && !quoted) { values.push(value); value = ''; }
      else value += c;
    }
    assert(!quoted);
    values.push(value);
    assert.equal(fields.length, values.length);
    return Object.fromEntries(fields.map((f, i) => [f, values[i]]));
  });
}
const models = ['jev-1.16.0', 'gpt-6-luna', 'gemini-decision-2'];
const terra = 'gpt-6.1-terra';
const sites = ['Python', 'Rust', 'Books', 'MDN', 'GitHub', 'W3C'];
const forms = new Set(['hotel', 'autocomplete', 'calendar', 'consent', 'delayed_menu', 'below_fold', 'article']);
const key = r => [r.suite, r.protocol, r.tool, r.model, r.task, r.round].join('/');
const id = r => [r.model, r.task, r.round].join('/');
const sum = (rs, fn) => rs.reduce((total, r) => total + fn(r), 0);
const median = xs => {
  xs = xs.slice().sort((a, b) => a - b);
  const mid = xs.length >> 1;
  return xs.length ? xs.length % 2 ? xs[mid] : (xs[mid - 1] + xs[mid]) / 2 : null;
};
const good = r => r.success === '1';
const change = ratio => `${ratio >= 1 ? '+' : ''}${((ratio - 1) * 100).toFixed(1)}%`;
const usd = nano => (nano / 1e9).toFixed(9);
function price(r) {
  const [i, c, w, o] = ['input_tokens', 'cache_read', 'cache_write', 'output_tokens'].map(k => +(r[k] || 0));
  assert([i, c, w, o].every(v => Number.isSafeInteger(v) && v >= 0) && c + w <= i);
  assert([...models, terra].includes(r.model));
  const nano = r.model === terra ? (i-c-w)*1000+c*50+w*1250+o*5000
    : r.model === models[0] ? i*21
    : r.model === models[1] ? (i-c-w)*100+c*10+w*125 : i*100;
  assert.equal(Math.round(+r.usd * 1e9), nano);
  return nano;
}
function pairs(rows, model) {
  const selected = rows.filter(r => r.protocol === 'matched' && (!model || r.model === model));
  const rhs = new Map(selected.filter(r => r.tool === 'jev-ra').map(r => [id(r), r]));
  return selected.filter(r => r.tool === 'db').map(r => [r, rhs.get(id(r))]).filter(([a, b]) => good(a) && good(b));
}
const ratio = (ps, warm = false) => median(ps.map(([a, b]) => (+a.seconds-(warm ? +a.startup_s : 0))/(+b.seconds-(warm ? +b.startup_s : 0))));
for (const line of readFileSync(file('SHA256SUMS'), 'utf8').trimEnd().split('\n')) {
  const [hash, name] = line.split('  ');
  assert(/^[a-zA-Z0-9.-]+$/.test(name));
  assert.equal(createHash('sha256').update(readFileSync(file(name))).digest('hex'), hash, name);
}
const rows = read('attempts.csv'), calls = read('calls.csv'), previous = read('previous-navigation.csv');
assert.equal(rows.length, 366);
assert.equal(new Set(rows.map(key)).size, 366);
assert.equal(calls.length, 1235);
assert.equal(previous.length, 144);
const counts = rows.reduce((c, r) => { c[r.protocol] = (c[r.protocol] || 0) + 1; return c; }, {});
assert.deepEqual(counts, {matched: 144, legacy: 48, plain: 63, scripted: 21, original: 45, corrected: 45});
const matched = rows.filter(r => r.protocol === 'matched');
const expected = models.flatMap(m => ['db', 'jev-ra'].flatMap(t => sites.flatMap(s => [1,2,3,4].map(n => [t,m,s,n].join('/')))));
assert.deepEqual(matched.map(r => [r.tool,r.model,r.task,r.round].join('/')).sort(), expected.sort());
assert.deepEqual(previous.map(r => [r.tool,id(r)].join('/')).sort(), matched.map(r => [r.tool,id(r)].join('/')).sort());
for (const m of models) {
  const plain = rows.filter(r => r.model === m && r.protocol === 'plain');
  const scripted = rows.filter(r => r.model === m && r.protocol === 'scripted');
  assert.equal(new Set(plain.map(r => r.task)).size, 21);
  assert.deepEqual(scripted.map(r => r.task).sort(), [...forms].sort());
  for (const protocol of ['original', 'corrected']) {
    const cases = rows.filter(r => r.protocol === protocol && r.suite === 'scenarios');
    assert.deepEqual(cases.map(r => r.task).sort(), plain.map(r => r.task).sort());
  }
}
assert.deepEqual(rows.filter(r => r.protocol === 'plain' && r.model === models[0]).map(r => r.task).sort(), rows.filter(r => r.protocol === 'plain' && r.model === models[1]).map(r => r.task).sort());
assert.deepEqual(rows.filter(r => r.protocol === 'plain' && r.model === models[0]).map(r => r.task).sort(), rows.filter(r => r.protocol === 'plain' && r.model === models[2]).map(r => r.task).sort());
const wires = new Map(rows.map(r => [key(r), []]));
for (const c of calls) {
  assert.equal(c.http, '200');
  price(c);
  assert(wires.has(key(c)));
  wires.get(key(c)).push(c);
  if (c.model === models[2]) {
    assert.equal(c.tier, 'go');
    assert.equal(+c.balance_cost, 0);
    assert.equal(Math.round(+c.list_cost * 1e9), price(c));
  }
}
for (const r of rows) {
  const ws = wires.get(key(r));
  assert.equal(ws.length, +r.calls);
  assert.deepEqual(ws.map(c => +c.call), Array.from({length: +r.calls}, (_, i) => i + 1));
  assert.equal(sum(ws, price), price(r));
  for (const f of ['input_tokens', 'cache_read', 'cache_write', 'output_tokens']) assert.equal(sum(ws, c => +(c[f] || 0)), +(r[f] || 0));
  if (good(r)) {
    assert((r.tool === 'db' ? ['verified', 'completed_unverified'] : ['done']).includes(r.status));
    if (r.suite === 'navigation') assert.equal(r.reached, '1');
  }
  if (r.protocol === 'matched' && ws.length) {
    const limit = +r.seconds - +r.startup_s;
    let end = +ws[0].at_s, api = 0, gaps = 0;
    for (const c of ws.slice().sort((a, b) => +a.at_s - +b.at_s)) {
      const start = Math.min(+c.at_s, limit), stop = Math.min(+c.at_s + +c.api_s, limit);
      gaps += Math.max(0, start - end);
      api += Math.max(0, stop - Math.max(end, start));
      end = Math.max(end, stop);
    }
    assert(Math.abs(api - +r.api_s) < .0011 && Math.abs(gaps - +r.gaps_s) < .0011);
  }
}
const cost = sum(rows, price), standard = sum(rows, r => price(r) * (r.model === models[0] ? 2 : 1));
assert.equal(cost, 624888428);
assert.equal(standard, 644856236);
assert(standard < 1e9);
console.log('PASS', rows.length, 'attempts,', calls.length, 'calls, USD', usd(cost), 'conservative USD', usd(standard));
for (const m of [null, ...models]) {
  const ps = pairs(rows, m), equal = ps.filter(([a, b]) => a.calls === b.calls);
  console.log(m || 'All models', ps.length, 'shared finishes, time', change(ratio(ps)), 'excluding MCP', change(ratio(ps, true)), 'equal calls', equal.length, change(ratio(equal, true)));
  for (const t of ['db', 'jev-ra']) {
    const rs = matched.filter(r => r.tool === t && (!m || r.model === m));
    console.log(' ', t, `${rs.filter(good).length}/${rs.length}`, 'USD', usd(sum(rs, price)));
  }
}
const old = new Map(previous.filter(r => r.tool === 'db').map(r => [id(r), r]));
const common = matched.filter(r => r.tool === 'db' && good(r) && good(old.get(id(r))));
const before = sum(common, r => +old.get(id(r)).gaps_s), after = sum(common, r => +r.gaps_s);
assert.equal(common.length, 70);
assert(Math.abs(before - 93.378) < 1e-6 && Math.abs(after - 74.271) < 1e-6);
const previousCalls = read('previous-calls.csv');
assert.equal(previousCalls.length, 196);
const previousWires = new Map(common.map(r => [id(r), []]));
for (const c of previousCalls) {
  assert(previousWires.has(id(c)), 'historical call must belong to a shared successful DB task');
  previousWires.get(id(c)).push(c);
}
function individualGaps(r, ws) {
  assert.equal(ws.length, +r.calls);
  assert(ws.length > 0);
  assert.deepEqual(ws.map(c => +c.call), Array.from({length: ws.length}, (_, i) => i + 1));
  const ms = value => {
    assert(/^\d+(?:\.\d{1,3})?$/.test(value), 'timing must be nonnegative seconds with millisecond precision');
    const n = Math.round(+value * 1000);
    assert(Number.isSafeInteger(n));
    return n;
  };
  const gaps = [];
  let end = ms(ws[0].at_s), api = 0;
  for (const [i, c] of ws.entries()) {
    const start = ms(c.at_s), duration = ms(c.api_s);
    assert(start >= end, 'DB calls in these successful tasks must be serial');
    const gap = start - end;
    if (i) { assert.equal(ms(c.previous_gap_s), gap); gaps.push(gap); }
    else assert.equal(c.previous_gap_s, '');
    api += duration;
    end = start + duration;
  }
  assert(end <= Math.round((+r.seconds - +r.startup_s) * 1000));
  assert.equal(api, ms(r.api_s));
  assert.equal(sum(gaps, n => n), ms(r.gaps_s));
  return gaps;
}
const earlierGaps = common.flatMap(r => individualGaps(old.get(id(r)), previousWires.get(id(r))));
const currentGaps = common.flatMap(r => individualGaps(r, wires.get(key(r))));
assert.equal(earlierGaps.length, 126);
assert.equal(currentGaps.length, 124);
assert.equal(median(earlierGaps), 713.5);
assert.equal(median(currentGaps), 575.5);
console.log('DB individual gaps on shared tasks', earlierGaps.length, '->', currentGaps.length,
  'intervals, median', median(earlierGaps), '->', median(currentGaps), 'ms (rounded',
  Math.round(median(earlierGaps)), '->', Math.round(median(currentGaps)), 'ms)');
for (const m of models) {
  const prevPairs = new Map(pairs(previous, m).map(ps => [id(ps[0]), ps]));
  const current = pairs(rows, m).filter(ps => prevPairs.has(id(ps[0])));
  const prior = current.map(ps => prevPairs.get(id(ps[0])));
  console.log('Same pairs across builds', m, current.length, 'excluding MCP', change(ratio(prior, true)), '->', change(ratio(current, true)));
}
console.log('DB gaps on', common.length, 'shared tasks', before.toFixed(3), '->', after.toFixed(3), 's', change(after / before));
const combined = rows.filter(r => r.tool === 'db' && r.suite === 'scenarios' && r.protocol === (forms.has(r.task) ? 'scripted' : 'plain'));
assert.equal(combined.length, 63);
assert(combined.every(good));
for (const protocol of ['original', 'corrected']) for (const suite of ['navigation', 'scenarios']) {
  const rs = rows.filter(r => r.protocol === protocol && r.suite === suite);
  console.log('Terra', protocol, suite, `${rs.filter(good).length}/${rs.length}`);
}
console.log('PASS DB scenarios 63/63. Saved-data checks do not repeat live page or provider checks.');
