// Offline checks for the MDN subset, including all previous charges.
import assert from 'node:assert/strict';
import {verifyBenchmark} from '../2026-12-23-ultrafast/verify.mjs';
import {verifyCleanup} from '../2026-12-24-books-cleanup/verify.mjs';

const {cumulative: first} = verifyCleanup(undefined, {report: false});
const original = verifyBenchmark(new URL('../2026-12-24-latency/', import.meta.url), {report: false});
const full = verifyBenchmark(new URL('../2026-12-24-final216/', import.meta.url), {
  report: false, expectedRows: original.rows, budgetNano: 1e9 - first.conservative,
});
const subset = full.rows.filter(row => row.task === 'MDN');
assert.equal(subset.length, 36);
const prior = verifyBenchmark(new URL('../2026-12-24-mdn/', import.meta.url), {
  report: false, expectedRows: subset, budgetNano: 1e9 - first.conservative - full.conservative,
});
const beforeNetwork = first.conservative + full.conservative + prior.conservative;
const network = verifyBenchmark(new URL('../2026-12-24-mdn-network/', import.meta.url), {
  report: false, expectedRows: prior.rows, budgetNano: 1e9 - beforeNetwork,
});
const previous = network.rows;
const spent = beforeNetwork + network.conservative;
const repeat = verifyBenchmark(new URL('.', import.meta.url), {
  report: false, expectedRows: previous, budgetNano: 1e9 - spent,
});
const usd = n => (n / 1e9).toFixed(9);
console.log('PASS', repeat.rows.length, 'attempts in original order,', repeat.calls.length, 'requests');
console.log('Repeat USD', usd(repeat.cost), 'conservative', usd(repeat.conservative));
console.log('Cumulative USD', usd(first.cost + full.cost + prior.cost + network.cost + repeat.cost),
  'conservative', usd(spent + repeat.conservative));
console.log('Separate Go allowance', usd(repeat.calls.reduce((n, c) =>
  n + Math.round(Number(c.go_allowance) * 1e9), 0)));
for (const [label, rows] of [['previous', previous], ['repeat', repeat.rows]]) {
  for (const tool of ['db', 'jev-ultrafast', 'jev-ra']) {
    const selected = rows.filter(row => row.tool === tool);
    assert.equal(selected.length, 12);
    console.log(label, tool, 'reached', selected.filter(r => r.reached === '1').length,
      'finished', selected.filter(r => r.success === '1').length,
      'calls', selected.reduce((n, r) => n + Number(r.calls), 0));
    if (tool === 'db') {
      for (const model of new Set(selected.map(row => row.model))) {
        const sample = selected.filter(r => r.model === model).sort((a, b) => a.round - b.round);
        assert.equal(sample.length, 4);
        console.log(model, 'calls by round', sample.map(r => r.calls).join(','),
          'finished', sample.filter(r => r.success === '1').length);
      }
    }
  }
}
