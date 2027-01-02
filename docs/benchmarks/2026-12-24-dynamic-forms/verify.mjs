// Offline consistency check for the public projection. No browser or provider calls.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';

const read = file => readFileSync(new URL(file, import.meta.url), 'utf8');
const hash = file => createHash('sha256').update(read(file)).digest('hex');
assert.equal(hash('tasks.json'), 'f0884fce91feee8cc81ded95ba161e328adafd9d58a552181a1e395ee6983db2');
const tasks = JSON.parse(read('tasks.json'));
const names = JSON.parse(read('names.json'));
const sites = Object.keys(tasks);
const models = ['jev-1.16.0', 'gpt-6-luna', 'gemini-decision-2'];
const arms = 'AVWX';
assert.deepEqual(sites, Object.keys(names));
assert.equal(sites.length, 35);
assert.equal(new Set(sites.map(k => new URL(tasks[k].request.start_url).hostname)).size, 35);
assert.deepEqual(sites.slice(30), ['cron1', 'age7', 'grid5', 'xun', 'flex11']);
for (const [id, {request, rule}] of Object.entries(tasks)) {
  assert.deepEqual(request.values, {});
  assert.equal(request.mode, 'isolated');
  assert(rule.actions.every(([, caption]) => request.goal.includes(caption)));
  assert(rule.witness.length && (rule.keep.length || ['chain', 'w3more'].includes(id)));
  if (sites.indexOf(id) >= 30) {
    const fields = new Set(rule.actions.map(([index]) => index)).size;
    assert(fields >= 5 || (fields === 4 && rule.witness.length >= 2));
  }
}

const [header, ...lines] = read('attempts.csv').trimEnd().split('\n');
const keys = header.split(',');
const key = r => [r.task, r.model, r.round, r.arm].join('/');
const events = ['preview', 'preview_used', 'request', 'expanded', 'cancelled'];
const rows = lines.map((line, index) => {
  // This export uses only identifiers and unsigned integers, with no quoted fields.
  assert.match(line, /^[a-zA-Z0-9.,_-]+$/);
  const cells = line.split(',');
  assert.equal(cells.length, keys.length);
  const r = Object.fromEntries(keys.map((k, i) => {
    if (['task', 'model', 'arm', 'outcome'].includes(k)) return [k, cells[i]];
    assert.match(cells[i], /^\d+$/);
    assert(Number.isSafeInteger(Number(cells[i])));
    return [k, Number(cells[i])];
  }));
  const site = sites.indexOf(r.task), model = models.indexOf(r.model);
  assert(site >= 0 && model >= 0 && [1, 2].includes(r.round));
  const shift = (site + model) % 4;
  const order = [...(arms.slice(shift) + arms.slice(0, shift))];
  if (r.round === 2) order.reverse();
  assert.equal(order[r.position - 1], r.arm);
  assert.equal(r.serial, Number(index >= 747));
  assert.equal(r.verified, Number(r.outcome === 'verified'));
  assert(r.elapsed_us > 0 && r.calls <= 12 && r.cache_read + r.cache_write <= r.input_tokens);
  const local = key(r) === 'ohm2/jev-1.16.0/2/X';
  assert.equal(r.reported_calls, r.calls + Number(local));
  assert.equal(r.outcome === 'local_reservation', local);
  if (local) assert.equal(r.calls, 0);
  if (!r.calls) assert(!r.verified && r.input_tokens === 0);
  const adjustment = model === 1 ? 25 * r.cache_write - 90 * r.cache_read : 0;
  assert.equal(r.nano_usd, r.input_tokens * [21, 100, 100][model] + adjustment);
  assert(events.every(e => r[e] === 0 || (r[e] === 1 && r.arm === 'X' && site < 30)));
  assert(r.preview_used <= r.preview && r.expanded + r.cancelled === r.request);
  return r;
});
const index = new Map(rows.map(r => [key(r), r]));
assert.equal(rows.length, 840);
assert.equal(index.size, rows.length);
const peer = (r, arm) => index.get(key({...r, arm}));
const sum = (rs, k) => rs.reduce((n, r) => n + r[k], 0);
const median = ns => {
  ns.sort((a, b) => a - b);
  return (ns[(ns.length - 1) >> 1] + ns[ns.length >> 1]) / 2;
};
const summary = rs => [rs.length, sum(rs, 'verified'), sum(rs, 'calls'), sum(rs, 'nano_usd'),
  median(rs.map(r => r.elapsed_us))];
const group = (arm, keep = () => true) => rows.filter(r => r.arm === arm && keep(r));
for (const r of rows) assert([...arms].every(a => peer(r, a)));
const results = [...arms].map(a => summary(group(a)));
console.table(results.map(([n, ok, calls, nano, us], i) =>
  ({arm: arms[i], n, ok, calls, usd: nano / 1e9, seconds: us / 1e6})));
assert.deepEqual(results, [
  [210, 139, 501, 57319422, 5997980],
  [210, 167, 528, 44386982, 6424946],
  [210, 164, 506, 43779600, 6400627],
  [210, 174, 521, 45782377, 6371882],
]);
const scores = keep => [...arms].map(a => sum(group(a, keep), 'verified'));
assert.deepEqual(scores(r => sites.indexOf(r.task) >= 30), [12, 19, 19, 20]);
assert.deepEqual(scores(r => ['chain', 'mechanics', 'canopy'].includes(r.task)), [6, 5, 2, 10]);
const matched = r => [...arms].every(a => peer(r, a).calls > 0);
assert.equal(group('X', matched).length, 192);
assert.deepEqual(scores(matched), [136, 161, 161, 170]);
assert.deepEqual(events.map(e => sum(rows, e)), [12, 4, 3, 3, 0]);
assert.equal(new Set(rows.filter(r => r.calls).map(r => r.task)).size, 33);
assert.equal(sum(rows, 'reported_calls'), 2057);
for (const arm of 'AVW') {
  const both = group('X', r => r.verified && peer(r, arm).verified);
  console.log('Paired successes with', arm, both.length, 'median B8/control',
    median(both.map(r => r.elapsed_us / peer(r, arm).elapsed_us)).toFixed(4));
}

// Compare literal dashboard data without evaluating embedded HTML or JavaScript.
const [, data, labels] = read('dashboard.html').match(/^const data=(.*), names=(.*);$/m);
assert.deepEqual(JSON.parse(labels), names);
const seen = new Set();
for (const entry of JSON.parse(data)) {
  const k = key(entry), r = index.get(k);
  assert(r && !seen.has(k));
  seen.add(k);
  assert.equal(entry.cohort, sites.indexOf(r.task) < 30 ? 'old' : 'new');
  assert.deepEqual([entry.ok, entry.calls, entry.cost, Math.round(entry.time * 1e6)],
    [r.verified, r.calls, r.nano_usd, r.elapsed_us]);
  for (const event of events) assert.equal(entry.events.includes('b8:' + event), !!r[event]);
}
assert.equal(seen.size, rows.length);
console.log('Verified 840 distinct attempts, matched cohorts, prices and dashboard data.');
