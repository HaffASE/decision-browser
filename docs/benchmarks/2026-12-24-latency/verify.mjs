// Offline checks for the repeated 216-attempt comparison. Node.js 20+, no dependencies.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {verifyBenchmark} from '../2026-12-23-ultrafast/verify.mjs';

const baseline = verifyBenchmark(new URL('../2026-12-23-ultrafast/', import.meta.url), {report: false});
const current = verifyBenchmark(new URL('.', import.meta.url));
const identity = row => [row.suite, row.protocol, row.tool, row.model, row.task, row.round, row.position];
const key = row => identity(row).slice(0, -1).join('/');
const triple = row => [row.model, row.task, row.round].join('/');
const good = row => row.success === '1';
const models = ['jev-1.16.0', 'gpt-6-luna', 'gemini-decision-2'];
const comparisons = [['db', 'jev-ultrafast'], ['db', 'jev-ra']];
assert.deepEqual(current.rows.map(identity), baseline.rows.map(identity),
  'rerun must preserve all 216 attempt identities, positions and their original order');

function median(values) {
  const sorted = values.slice().sort((a, b) => a - b);
  const middle = sorted.length >> 1;
  return sorted.length ? sorted.length % 2 ? sorted[middle]
    : (sorted[middle - 1] + sorted[middle]) / 2 : null;
}

// Two local mock decisions per task. The interval is measured start to start.
assert(current.hashed.has('local.csv'), 'missing checksum for local fixtures');
const [header, ...samples] = readFileSync(new URL('local.csv', import.meta.url), 'utf8')
  .trimEnd().split(/\r?\n/);
assert.equal(header, 'fixture,pair,build,post_startup_ms,first_request_ms,request_interval_ms,after_second_request_ms');
assert.equal(samples.length, 24);
const local = samples.map((line, i) => {
  const [fixture, pair, build, ...values] = line.split(',');
  assert.equal(fixture, i % 4 < 2 ? 'parser' : 'history');
  assert.equal(pair, String(Math.floor(i / 4) + 1));
  assert.equal(build, i % 2 === Math.floor(i / 4) % 2 ? 'baseline' : 'candidate');
  assert.equal(values.length, 4);
  assert(values.every(v => /^\d+$/.test(v) && Number.isSafeInteger(Number(v))));
  const [elapsed, first, interval, tail] = values.map(Number);
  assert.equal(elapsed, first + interval + tail);
  return {fixture, build, elapsed, first, interval};
});
for (const [fixture, phase] of [['parser', 'first'], ['history', 'interval']]) {
  const sample = build => local.filter(r => r.fixture === fixture && r.build === build).map(r => r[phase]);
  const old = sample('baseline'), next = sample('candidate');
  console.log('Local', fixture, phase, 'median ms', median(old), '->', median(next),
    'median paired change ms', median(next.map((value, i) => value - old[i])));
}

const ms = seconds => Math.round(Number(seconds) * 1000);
function phases(data, row) {
  const elapsed = ms(row.seconds) - ms(row.startup_s);
  const calls = data.wires.get(key(row));
  assert(calls.length, `${key(row)}: phase comparison requires a provider request`);
  const first = Math.min(ms(calls[0].at_s), elapsed);
  const lastEnd = Math.min(elapsed,
    Math.max(...calls.map(call => ms(call.at_s) + ms(call.api_s))));
  const result = {elapsed, first, api: ms(row.api_s), gaps: ms(row.gaps_s),
    tail: Math.max(0, elapsed - lastEnd)};
  assert.equal(result.first + result.api + result.gaps + result.tail, elapsed,
    `${key(row)}: phases do not reconstruct time after startup`);
  return result;
}

const currentPhases = new Map(current.rows.filter(row => Number(row.calls) > 0)
  .map(row => [key(row), phases(current, row)]));
const baselinePhases = new Map(baseline.rows.filter(row => Number(row.calls) > 0)
  .map(row => [key(row), phases(baseline, row)]));
const percent = ratio => ratio === null ? 'n/a' : `${ratio > 1 ? '+' : ''}${((ratio - 1) * 100).toFixed(1)}%`;
const signed = value => value === null ? 'n/a' : `${value > 0 ? '+' : ''}${value}`;
const ratio = (pairs, leftPhases, rightPhases) => median(pairs.map(([left, right]) =>
  leftPhases.get(key(left)).elapsed / rightPhases.get(key(right)).elapsed));

function phaseDeltas(pairs, leftPhases, rightPhases) {
  return ['first', 'api', 'gaps', 'tail'].map(phase => `${phase} ${signed(median(pairs.map(([left, right]) =>
    leftPhases.get(key(left))[phase] - rightPhases.get(key(right))[phase])))}`).join(', ');
}

function pairs(data, tool, comparator, model) {
  const selected = data.rows.filter(row => !model || row.model === model);
  const other = new Map(selected.filter(row => row.tool === comparator).map(row => [triple(row), row]));
  return selected.filter(row => row.tool === tool).map(row => [row, other.get(triple(row))])
    .filter(([left, right]) => good(left) && good(right));
}

function reportPairs(label, selected, leftPhases, rightPhases) {
  console.log(label, selected.length, 'pairs, time after startup', percent(ratio(selected, leftPhases, rightPhases)),
    'median paired phase differences in ms', phaseDeltas(selected, leftPhases, rightPhases));
}

console.log('PASS identical order and positions for all 216 attempts. Phase differences use left minus right.');
const loads = current.rows.map(row => Number(row.load_1m));
const allowance = current.calls.reduce((sum, call) => sum + Math.round(Number(call.go_allowance) * 1e9), 0);
console.log('One-minute host load, median', median(loads).toFixed(3), 'peak', Math.max(...loads),
  'Go allowance', (allowance / 1e9).toFixed(9));
for (const tool of ['db', 'jev-ultrafast', 'jev-ra']) {
  const elapsed = current.rows.filter(row => row.tool === tool).map(row => ms(row.seconds) - ms(row.startup_s));
  console.log(tool, 'median after startup in ms, including failures', median(elapsed));
  const previous = new Map(baseline.rows.filter(row => row.tool === tool && good(row)).map(row => [key(row), row]));
  const shared = current.rows.filter(row => good(row) && previous.has(key(row)))
    .map(row => [row, previous.get(key(row))]);
  reportPairs(`${tool} rerun / baseline`, shared, currentPhases, baselinePhases);
}
for (const model of [null, ...models]) for (const [tool, comparator] of comparisons) {
  const label = `${model || 'All models'} ${tool} / ${comparator}`;
  const matched = pairs(current, tool, comparator, model);
  reportPairs(label, matched, currentPhases, currentPhases);
  reportPairs(`${label}, equal call counts`, matched.filter(([left, right]) => left.calls === right.calls),
    currentPhases, currentPhases);

  // Use the same task/model/round groups for the old and new comparison.
  const original = pairs(baseline, tool, comparator, model);
  if (!model) reportPairs(`${label}, original`, original, baselinePhases, baselinePhases);
  if (!model) for (const site of new Set(current.rows.map(row => row.task))) {
    reportPairs(`${label}, ${site}`, matched.filter(([row]) => row.task === site), currentPhases, currentPhases);
  }
  const prior = new Map(original.map(pair => [triple(pair[0]), pair]));
  const fixed = matched.filter(([row]) => prior.has(triple(row)));
  const fixedPrior = fixed.map(([row]) => prior.get(triple(row)));
  reportPairs(`${label}, fixed intersection baseline`, fixedPrior, baselinePhases, baselinePhases);
  reportPairs(`${label}, fixed intersection rerun`, fixed, currentPhases, currentPhases);
  const temporal = fixed.map(([row]) => [row, prior.get(triple(row))[0]]);
  reportPairs(`${model || 'All models'} ${tool} rerun / baseline on ${comparator} fixed intersection`,
    temporal, currentPhases, baselinePhases);
  reportPairs(`${model || 'All models'} ${tool} rerun / baseline, equal call counts on ${comparator} fixed intersection`,
    temporal.filter(([left, right]) => left.calls === right.calls), currentPhases, baselinePhases);
}
console.log('Phase medians need not add to the median total difference. Live sites, provider latency and host load can change between campaigns.');
