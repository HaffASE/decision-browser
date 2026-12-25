// Offline verification of the 24 Books attempts. Node.js 20+, no dependencies.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
import {verifyBenchmark} from '../2026-12-23-ultrafast/verify.mjs';

const models = ['jev-1.16.0', 'gpt-6-luna', 'gemini-decision-2'];
const tools = ['db', 'jev-ultrafast'];
const key = row => [row.suite, row.protocol, row.tool, row.model, row.task, row.round].join('/');
const triple = row => [row.model, row.task, row.round].join('/');
const good = row => row.success === '1';
const ms = seconds => Math.round(Number(seconds) * 1000);
const sum = (rows, value) => rows.reduce((total, row) => total + value(row), 0);
const usd = value => (value / 1e9).toFixed(9);
export function median(values) {
  const sorted = values.slice().sort((a, b) => a - b);
  const middle = sorted.length >> 1;
  return sorted.length ? sorted.length % 2 ? sorted[middle]
    : (sorted[middle - 1] + sorted[middle]) / 2 : null;
}
const percent = value => value === null ? 'n/a' : `${value > 1 ? '+' : ''}${((value - 1) * 100).toFixed(1)}%`;

function phases(data, row) {
  const elapsed = ms(row.seconds) - ms(row.startup_s);
  const calls = data.wires.get(key(row));
  const first = calls.length ? Math.min(ms(calls[0].at_s), elapsed) : 0;
  const last = calls.length ? Math.min(elapsed,
    Math.max(...calls.map(call => ms(call.at_s) + ms(call.api_s)))) : 0;
  const result = {elapsed, first, api: ms(row.api_s), gaps: ms(row.gaps_s), tail: elapsed - last};
  assert.equal(first + result.api + result.gaps + result.tail, elapsed,
    `${key(row)}: phases do not reconstruct time after startup`);
  return result;
}
function paired(data, model) {
  const selected = data.rows.filter(row => !model || row.model === model);
  const other = new Map(selected.filter(row => row.tool === tools[1]).map(row => [triple(row), row]));
  return selected.filter(row => row.tool === tools[0]).map(row => [row, other.get(triple(row))])
    .filter(([left, right]) => good(left) && right && good(right));
}

export function verifyBooks(directory = new URL('.', import.meta.url), {report = true, earlier = null} = {}) {
  const previous = earlier?.current ?? verifyBenchmark(new URL('../2026-12-24-latency/', import.meta.url), {report: false});
  const expectedRows = previous.rows.filter(row => row.task === 'Books' && tools.includes(row.tool));
  assert.equal(expectedRows.length, 24, 'previous Books subset must have 24 attempts');
  const current = verifyBenchmark(directory, {report: false, expectedRows, budgetNano: 1e8});
  const prior = earlier?.cumulative ?? previous;
  const cumulative = {
    cost: prior.cost + current.cost,
    conservative: prior.conservative + current.conservative,
  };
  assert(cumulative.conservative <= 1e9, 'campaigns exceed the $1 conservative cap');
  const currentPhases = new Map(current.rows.map(row => [key(row), phases(current, row)]));
  const previousPhases = new Map(expectedRows.map(row => [key(row), phases(previous, row)]));
  const originalBooks = {...previous, rows: expectedRows};
  for (const [name, data] of [['previous', originalBooks], ['current', current]]) {
    for (const [left, right] of paired(data)) {
      assert(ms(left.seconds) > ms(left.startup_s) && ms(right.seconds) > ms(right.startup_s),
        `${name}: a shared finish must have positive time after startup`);
    }
  }
  if (report) {
    console.log('PASS', current.rows.length, 'Books attempts in the original order and positions,',
      current.calls.length, 'calls, USD', usd(current.cost), 'conservative USD', usd(current.conservative));
    console.log('Cumulative USD', usd(cumulative.cost),
      'conservative USD', usd(cumulative.conservative));
    const allowance = sum(current.calls, row => Math.round(Number(row.go_allowance || 0) * 1e9));
    console.log('Books Go allowance', usd(allowance), '(separate from API equivalent)');
    for (const tool of tools) {
      const rows = current.rows.filter(row => row.tool === tool);
      console.log(tool, `${rows.filter(good).length}/${rows.length} finished`,
        'median ms excluding startup', median(rows.map(row => currentPhases.get(key(row)).elapsed)),
        'median ms after final reply', median(rows.map(row => currentPhases.get(key(row)).tail)),
        'calls', sum(rows, row => Number(row.calls)), 'USD', usd(sum(rows, row => Math.round(Number(row.usd) * 1e9))));
    }
    function reportPairs(label, pairs, leftPhases, rightPhases, sensitivity = false) {
      const ratios = pairs.map(([left, right]) =>
        leftPhases.get(key(left)).elapsed / rightPhases.get(key(right)).elapsed);
      const ratio = median(ratios);
      if (sensitivity && ratios.length > 1) {
        const reduced = ratios.map((_, i) => median(ratios.filter((_, j) => j !== i)));
        console.log('DB finished sooner in', ratios.filter(r => r < 1).length, 'of', ratios.length,
          'pairs. Leave-one-out range', percent(Math.min(...reduced)), 'to', percent(Math.max(...reduced)));
      }
      const deltas = Object.fromEntries(['first', 'api', 'gaps', 'tail', 'elapsed'].map(phase =>
        [phase, median(pairs.map(([left, right]) =>
          leftPhases.get(key(left))[phase] - rightPhases.get(key(right))[phase]))]));
      console.log(label, pairs.length, 'pairs, time excluding startup', percent(ratio),
        'median paired phase differences in ms', JSON.stringify(deltas));
    }
    for (const model of [null, ...models]) {
      const label = model || 'All models';
      const pairs = paired(current, model);
      reportPairs(`${label} db / jev-ultrafast`, pairs, currentPhases, currentPhases, !model);
      reportPairs(`${label} db / jev-ultrafast, equal call counts`,
        pairs.filter(([left, right]) => left.calls === right.calls), currentPhases, currentPhases);
      const old = paired(originalBooks, model);
      reportPairs(`${label} previous db / jev-ultrafast`, old, previousPhases, previousPhases);
      const original = new Map(old.map(pair => [triple(pair[0]), pair]));
      const common = pairs.filter(([left]) => original.has(triple(left)));
      reportPairs(`${label} fixed intersection previous`, common.map(([left]) => original.get(triple(left))),
        previousPhases, previousPhases);
      reportPairs(`${label} fixed intersection current`, common, currentPhases, currentPhases);
      for (const tool of tools) {
        const originalRows = new Map(expectedRows.filter(row => row.tool === tool && good(row))
          .map(row => [key(row), row]));
        const shared = current.rows.filter(row => row.tool === tool && good(row)
          && (!model || row.model === model) && originalRows.has(key(row)))
          .map(row => [row, originalRows.get(key(row))]);
        reportPairs(`${label} ${tool} repeat / previous`, shared, currentPhases, previousPhases);
      }
    }
    console.log('Phase medians need not sum to the median total difference. Saved data cannot repeat live page checks or provider billing.');
  }
  return {previous, current, currentPhases, previousPhases, cumulative};
}

export function verifyLocal(current, directory, count, {withLoad = false} = {}) {
  assert(current.hashed.has('local.csv'), 'missing local sample checksum');
  const [header, ...lines] = readFileSync(new URL('local.csv', directory), 'utf8').trimEnd().split(/\r?\n/);
  const columns = 'pair,build,post_startup_ms,first_ms,mock_ms,first_gap_ms,second_gap_ms,tail_ms';
  assert.equal(header, withLoad ? columns + ',load_1m' : columns);
  assert.equal(lines.length, 2 * count);
  const samples = {baseline: [], candidate: []};
  for (const [index, line] of lines.entries()) {
    const [pair, build, ...values] = line.split(',');
    assert.equal(pair, String(1 + Math.floor(index / 2)));
    assert.equal(build, [0, 3].includes(index % 4) ? 'baseline' : 'candidate');
    if (withLoad) assert(/^\d+\.\d{2}$/.test(values.pop()), 'invalid local host load');
    assert.equal(values.length, 6);
    assert(values.every(value => /^\d+$/.test(value) && Number.isSafeInteger(Number(value))));
    const [elapsed, first, mock, a, b, tail] = values.map(Number);
    assert.equal(elapsed, first + mock + a + b + tail);
    samples[build].push({elapsed, gaps: a + b, tail});
  }
  for (const phase of ['gaps', 'tail', 'elapsed']) {
    const before = samples.baseline.map(sample => sample[phase]);
    const after = samples.candidate.map(sample => sample[phase]);
    const changes = after.map((time, i) => time - before[i]);
    console.log('Local', phase, 'median ms', median(before), '->', median(after),
      'median paired change ms', median(changes), 'shorter in', changes.filter(v => v < 0).length, 'of', count);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  verifyLocal(verifyBooks().current, new URL('.', import.meta.url), 8);
}
