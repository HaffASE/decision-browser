// Run offline with Node.js 20 or newer.
import assert from 'node:assert/strict';
import {verifyBenchmark} from '../2026-12-23-ultrafast/verify.mjs';
import {median} from '../2026-12-24-books/verify.mjs';
import {verifyCleanup} from '../2026-12-24-books-cleanup/verify.mjs';

const {cumulative: first} = verifyCleanup(undefined, {report: false});
const original = verifyBenchmark(new URL('../2026-12-24-latency/', import.meta.url), {report: false});
const previous = verifyBenchmark(new URL('../2026-12-24-final216/', import.meta.url), {
  report: false, expectedRows: original.rows, budgetNano: 1e9 - first.conservative,
});
const prior = {cost: first.cost + previous.cost, conservative: first.conservative + previous.conservative};
const mdn = previous.rows.filter(row => row.task === 'MDN');
assert.equal(mdn.length, 36);
for (const series of ['mdn', 'mdn-network', 'mdn-luna', 'mdn-grant']) {
  const subset = verifyBenchmark(new URL(`../2026-12-24-${series}/`, import.meta.url), {
    report: false, expectedRows: mdn, budgetNano: 1e9 - prior.conservative,
  });
  prior.conservative += subset.conservative;
  prior.cost += subset.cost;
}
assert.equal(prior.conservative, 524234645);
const current = verifyBenchmark(new URL('.', import.meta.url), {
  report: false, expectedRows: previous.rows, budgetNano: 1e9 - prior.conservative,
});
assert.equal(current.rows.length, 216);
const usd = n => (n / 1e9).toFixed(9);
console.log('PASS', current.rows.length, 'attempts in original order,', current.calls.length, 'calls');
console.log('Repeat USD', usd(current.cost), 'conservative', usd(current.conservative));
console.log('Cumulative USD', usd(prior.cost + current.cost), 'conservative',
  usd(prior.conservative + current.conservative));
console.log('Separate Go allowance', usd(current.calls.reduce((n, c) =>
  n + Math.round(Number(c.go_allowance) * 1e9), 0)));
const ms = value => Math.round(Number(value) * 1000);
const elapsed = row => ms(row.seconds) - ms(row.startup_s);
const key = row => [row.model, row.task, row.round].join('/');
const good = row => row.success === '1';
const tools = ['db', 'jev-ultrafast', 'jev-ra'];
const loads = current.rows.map(row => Number(row.load_1m));
console.log('Load median and peak', median(loads), Math.max(...loads));
// The README compares the same successful task, model and round across all tools.
const incomplete = new Set(current.rows.filter(row => !good(row)).map(key));
for (const tool of tools) {
  const rows = current.rows.filter(row => row.tool === tool);
  assert.equal(rows.length, 72);
  console.log(tool, 'finished', rows.filter(good).length, 'reached', rows.filter(r => r.reached === '1').length,
    'median ms including failures', median(rows.map(elapsed)), 'calls', rows.reduce((n,r) => n + Number(r.calls), 0));
  const shared = rows.filter(row => !incomplete.has(key(row)));
  assert.equal(shared.length, 43);
  const total = rows.reduce((n, row) => n + Math.round(Number(row.usd) * 1e9), 0);
  console.log(tool, 'all attempts USD', usd(total), 'median ms after startup on',
    shared.length, 'three-way finishes', median(shared.map(elapsed)));
}
function paired(rows, peer) {
  const byKey = new Map(rows.filter(r => r.tool === peer && good(r)).map(r => [key(r), r]));
  return rows.filter(r => r.tool === 'db' && good(r) && byKey.has(key(r)))
    .map(r => [r, byKey.get(key(r))]);
}
function summary(pairs) {
  if (!pairs.length) return 'no shared finishes';
  const ratios = pairs.map(([a, b]) => {
    assert(elapsed(a) > 0 && elapsed(b) > 0);
    return elapsed(a) / elapsed(b);
  });
  return [pairs.length, ((median(ratios) - 1) * 100).toFixed(1) + '%',
    ratios.filter(r => r < 1).length, median(pairs.map(([a,b]) => elapsed(a) - elapsed(b)))].join(' ');
}
console.log('Each comparison shows pairs, DB time difference, DB wins and median paired difference in ms.');
for (const group of new Set(['All', ...current.rows.map(r => r.model), ...current.rows.map(r => r.task)])) {
  const rows = current.rows.filter(r => group === 'All' || r.model === group || r.task === group);
  console.log(group, tools.map(t => rows.filter(r => r.tool === t && good(r)).length).join('/'),
    ...tools.slice(1).map(t => summary(paired(rows, t))));
}
for (const peer of tools.slice(1)) {
  const pairs = paired(current.rows, peer);
  const old = new Map(paired(previous.rows, peer).map(pair => [key(pair[0]), pair]));
  const fixed = pairs.filter(([a]) => old.has(key(a)));
  console.log(peer, 'same groups before', summary(fixed.map(([a]) => old.get(key(a)))), 'now', summary(fixed));
  console.log(peer, 'equal calls', summary(pairs.filter(([a,b]) => a.calls === b.calls)));
}
