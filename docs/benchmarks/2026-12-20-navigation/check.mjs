// Offline only; run from any directory with Node.js 18 or later.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const read = name => readFileSync(new URL(name, import.meta.url), 'utf8');
// Handles quoted commas, escaped quotes and embedded newlines without dependencies.
function csv(text) {
  const rows = [];
  let row = [], field = '', quoted = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === '"') {
      if (quoted && text[i + 1] === '"') { field += '"'; i++; }
      else quoted = !quoted;
    } else if (!quoted && (c === ',' || c === '\n')) {
      row.push(field); field = '';
      if (c === '\n') { rows.push(row); row = []; }
    } else if (c !== '\r' || quoted) field += c;
  }
  assert.ok(!quoted, 'unterminated CSV quote');
  if (field || row.length) rows.push([...row, field]);
  const header = rows.shift();
  assert.equal(new Set(header).size, header.length);
  return rows.map(values => {
    assert.equal(values.length, header.length, 'CSV column count');
    return Object.fromEntries(header.map((key, i) => [key, values[i]]));
  });
}
const models = ['jev-1.16.0', 'gpt-6-luna', 'gemini-decision-2'];
const names = ['Python', 'Rust', 'Books', 'MDN', 'GitHub', 'W3C'];
const tasks = JSON.parse(read('tasks.json'));
assert.equal(tasks.length, names.length);
const goals = new Map(names.map((name, i) => [name, tasks[i]]));
const key = r => JSON.stringify([r.series, r.model, r.task, String(r.repeat), r.tool]);
const rows = csv(read('attempts.csv'));
const observations = csv(read('observations.csv'));
assert.equal(rows.length, 276);
assert.equal(new Set(rows.map(key)).size, rows.length, 'duplicate attempt');
assert.equal(observations.length, 192);
const observed = new Map(observations.map(r => [key(r), r]));
assert.equal(observed.size, observations.length, 'duplicate observation');
const sum = (data, field) => data.reduce((n, r) => n + r[field], 0);
const median = values => {
  const a = values.sort((a, b) => a - b);
  assert.ok(a.length, 'empty timing sample');
  return (a[(a.length - 1) >> 1] + a[a.length >> 1]) / 2;
};
// Current titles contain only the numeric entity &#39;. Reject unsupported
// named entities rather than silently treating a partially decoded title as proof.
function decodeTitle(title) {
  const named = { amp: '&', quot: '"', apos: "'", lt: '<', gt: '>', nbsp: '\u00a0' };
  return title.replace(/&(#x[0-9a-f]+|#\d+|[a-z][a-z\d]+);/gi, (_, entity) => {
    if (entity.startsWith('#')) return String.fromCodePoint(
      entity[1].toLowerCase() === 'x' ? parseInt(entity.slice(2), 16) : Number(entity.slice(1)));
    assert.ok(Object.hasOwn(named, entity), `unsupported HTML entity: ${entity}`);
    return named[entity];
  });
}
for (const r of rows) {
  assert.ok(models.includes(r.model));
  assert.ok(['matched', 'legacy', 'matrix', 'assisted'].includes(r.series));
  assert.ok(['db', 'ra'].includes(r.tool));
  for (const field of ['repeat', 'calls', 'input_tokens', 'cache_read', 'cache_write']) {
    assert.match(r[field], /^\d+$/);
    r[field] = Number(r[field]);
  }
  assert.ok(r.repeat >= 1 && r.repeat <= 4);
  for (const field of ['seconds', 'startup_seconds', 'before', 'api', 'gaps', 'after']) {
    if (r[field] === '') continue;
    r[field] = Number(r[field]);
    assert.ok(Number.isFinite(r[field]) && r[field] >= 0, field);
  }
  assert.match(r.api_usd, /^\d+\.\d{9}$/);
  r.nano = Number(r.api_usd.replace('.', ''));
  assert.ok(r.cache_read + r.cache_write <= r.input_tokens);
  const expectedCost = r.model === 'gpt-6-luna'
    ? (r.input_tokens - r.cache_read - r.cache_write) * 100 + r.cache_read * 10 + r.cache_write * 125
    : r.input_tokens * (r.model === 'jev-1.16.0' ? 21 : 100);
  assert.equal(r.nano, expectedCost, `token cost: ${key(r)}`);
  if (['matched', 'legacy'].includes(r.series)) {
    assert.ok(goals.has(r.task));
    const obs = observed.get(key(r));
    assert.ok(obs, `missing observation: ${key(r)}`);
    const url = new URL(obs.final_url);
    assert.ok(url.protocol === 'https:' && !url.username && !url.password && !url.search);
    assert.match(obs.execution_error, /^[01]$/);
    const [, , , expectedURL, title] = goals.get(r.task);
    assert.match(title, /^[\x20-\x7e]+$/, 'ASCII title matching assumption');
    const reached = obs.final_url.split('#')[0] === expectedURL &&
      decodeTitle(obs.final_title).toLowerCase().includes(title.toLowerCase()) && obs.execution_error === '0';
    assert.equal(r.page_reached, String(Number(reached)), `page check: ${key(r)}`);
    const normal = reached && (r.tool === 'db'
      ? ['completed_unverified', 'verified'].includes(r.status) : r.status === 'done');
    assert.equal(r.normal_finish, String(Number(normal)), `finish check: ${key(r)}`);
    assert.equal(r.verified, '');
    assert.ok(r.calls <= 6);
    assert.ok(Math.abs(r.seconds - r.before - r.api - r.gaps - r.after) <= 0.0021, 'rounded timing split');
  } else {
    assert.equal(r.tool, 'db');
    assert.match(r.verified, /^[01]$/);
    assert.equal(r.page_reached, '');
    assert.equal(r.normal_finish, '');
    assert.equal(r.repeat, 1);
    assert.equal(r.verified, String(Number(r.status === 'verified')));
    if (r.status === 'blocked') assert.equal(r.reason, 'no_supported_human_grant_channel');
  }
}
const matched = rows.filter(r => r.series === 'matched');
function paired(data, metric, cold = false) {
  const ratios = [];
  for (const db of data.filter(r => r.tool === 'db')) {
    const ra = data.find(r => r.tool === 'ra' && r.model === db.model && r.task === db.task && r.repeat === db.repeat);
    assert.ok(ra, `missing paired arm: ${key(db)}`);
    if (db[metric] !== '1' || ra[metric] !== '1') continue;
    const time = r => r.seconds + (cold ? r.startup_seconds : 0);
    assert.ok(time(ra) > 0);
    ratios.push(time(db) / time(ra));
  }
  return [ratios.length, median(ratios).toFixed(3)];
}
const result = data => ({
  reached: ['db', 'ra'].map(tool => data.filter(r => r.tool === tool && r.page_reached === '1').length),
  finished: ['db', 'ra'].map(tool => data.filter(r => r.tool === tool && r.normal_finish === '1').length),
  paired: paired(data, 'page_reached'), normalPaired: paired(data, 'normal_finish'),
  calls: ['db', 'ra'].map(tool => sum(data.filter(r => r.tool === tool), 'calls')),
  nano: ['db', 'ra'].map(tool => sum(data.filter(r => r.tool === tool), 'nano')),
});
const expected = [
  [[23, 20], [23, 20], [20, '1.094'], [20, '1.094']],
  [[24, 24], [24, 8], [24, '0.959'], [8, '1.093']],
  [[24, 20], [23, 20], [20, '0.922'], [20, '0.922']],
];
const table = models.map((model, i) => {
  const data = matched.filter(r => r.model === model);
  assert.equal(data.length, 48);
  for (const task of names) for (let repeat = 1; repeat <= 4; repeat++) for (const tool of ['db', 'ra'])
    assert.equal(data.filter(r => r.task === task && r.repeat === repeat && r.tool === tool).length, 1);
  const s = result(data);
  assert.deepEqual([s.reached, s.finished, s.paired, s.normalPaired], expected[i]);
  return { model, ...s };
});
const total = result(matched);
assert.deepEqual(total, { reached: [71, 64], finished: [70, 48], paired: [64, '0.985'],
  normalPaired: [48, '1.051'], calls: [200, 243], nano: [28164572, 54495612] });
assert.deepEqual(paired(matched, 'page_reached', true), [64, '0.900']);
const sites = names.map(task => {
  const data = matched.filter(r => r.task === task);
  return { task, reached: ['db', 'ra'].map(t => data.filter(r => r.tool === t && r.page_reached === '1').length),
    finished: ['db', 'ra'].map(t => data.filter(r => r.tool === t && r.normal_finish === '1').length) };
});
assert.deepEqual(sites.map(r => [r.reached, r.finished]), [
  [[12, 12], [12, 8]], [[12, 12], [12, 8]], [[12, 12], [12, 12]],
  [[11, 4], [10, 0]], [[12, 12], [12, 8]], [[12, 12], [12, 12]],
]);
const legacy = rows.filter(r => r.series === 'legacy');
assert.equal(legacy.length, 48);
assert.ok(legacy.every(r => r.model === models[0]));
assert.deepEqual(result(legacy).reached, [24, 16]);
assert.deepEqual(result(legacy).finished, [24, 16]);
assert.deepEqual(paired(legacy, 'page_reached'), [16, '1.020']);
for (const [series, count, verified] of [['matrix', 63, 42], ['assisted', 21, 20]]) {
  const data = rows.filter(r => r.series === series);
  assert.equal(data.length, count);
  assert.equal(data.filter(r => r.verified === '1').length, verified);
  for (const model of models) assert.equal(data.filter(r => r.model === model).length, count / 3);
}
assert.equal(rows.filter(r => r.series === 'matrix' && r.status === 'blocked').length, 20);
assert.equal(sum(rows, 'nano'), 104954929);
console.log(JSON.stringify({ models: table, all: total, sites, coldPaired: paired(matched, 'page_reached', true),
  attempts: rows.length, totalUSD: (sum(rows, 'nano') / 1e9).toFixed(9) }, null, 2));
console.log('PASS: navigation observations, normal finishes, paired timing, token costs and published summary.');
