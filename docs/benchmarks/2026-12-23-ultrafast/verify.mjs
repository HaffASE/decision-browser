// Offline checks for the saved navigation benchmark. Node.js 20+, no dependencies.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';

const models = ['jev-1.16.0', 'gpt-6-luna', 'gemini-decision-2'];
const tools = ['db', 'jev-ra', 'jev-ultrafast'];
const sites = ['Python', 'Rust', 'Books', 'MDN', 'GitHub', 'W3C'];
const tokenFields = ['input_tokens', 'cache_read', 'cache_write', 'output_tokens'];
const tolerance = .0031;
const sum = (rows, fn) => rows.reduce((total, row) => total + fn(row), 0);
const key = row => [row.suite, row.protocol, row.tool, row.model, row.task, row.round].join('/');
const triple = row => [row.model, row.task, row.round].join('/');
const good = row => row.success === '1';

function csv(file, name, required) {
  const lines = readFileSync(file(name), 'utf8').trimEnd().split(/\r?\n/);
  const fields = lines.shift().split(',');
  assert.equal(new Set(fields).size, fields.length, `${name}: duplicate header`);
  for (const field of required) assert(fields.includes(field), `${name}: missing ${field}`);
  return lines.map((line, index) => {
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
    assert(!quoted, `${name}:${index + 2}: unclosed quote`);
    values.push(value);
    assert.equal(values.length, fields.length, `${name}:${index + 2}: field count`);
    return Object.fromEntries(fields.map((field, i) => [field, values[i]]));
  });
}

function number(value, label) {
  assert(/^\d+(?:\.\d+)?$/.test(value), `${label}: explicit nonnegative number required`);
  const result = Number(value);
  assert(Number.isFinite(result), `${label}: nonfinite value`);
  return result;
}

function integer(value, label) {
  assert(/^\d+$/.test(value), `${label}: explicit integer required`);
  const result = number(value, label);
  assert(Number.isSafeInteger(result), `${label}: unsafe integer`);
  return result;
}

function nano(value, label) {
  const raw = number(value, label) * 1e9;
  const rounded = Math.round(raw);
  assert(Number.isSafeInteger(rounded) && Math.abs(raw - rounded) < .00001,
    `${label}: cost must resolve to whole nano dollars`);
  return rounded;
}

function price(row) {
  const label = key(row) + (row.call ? `/call-${row.call}` : '');
  const [input, cached, written] = tokenFields.map(field => integer(row[field], `${label}/${field}`));
  assert(cached + written <= input, `${label}: cache exceeds input`);
  const cost = row.model === models[0] ? input * 21
    : row.model === models[1] ? (input - cached - written) * 100 + cached * 10 + written * 125
    : input * 100;
  assert.equal(nano(row.usd, `${label}/usd`), cost, `${label}: token price differs`);
  return cost;
}

function near(actual, expected, label) {
  assert(Math.abs(actual - expected) <= tolerance, `${label}: ${actual} differs from ${expected}`);
}

function median(values) {
  values = values.slice().sort((a, b) => a - b);
  const middle = values.length >> 1;
  return values.length ? values.length % 2 ? values[middle] : (values[middle - 1] + values[middle]) / 2 : null;
}

export function verifyBenchmark(directory = new URL('.', import.meta.url), {report = true, expectedRows = null, budgetNano = 1e9} = {}) {
  const file = name => new URL(name, directory);
  // Hash every listed file, and require coverage of both measurement tables.
  const hashed = new Set();
  for (const line of readFileSync(file('SHA256SUMS'), 'utf8').trimEnd().split(/\r?\n/)) {
    const match = /^([a-f0-9]{64})  ([a-zA-Z0-9][a-zA-Z0-9._-]*)$/.exec(line);
    assert(match, 'invalid checksum entry');
    const [, hash, name] = match;
    assert(!hashed.has(name), `duplicate checksum: ${name}`);
    hashed.add(name);
    assert.equal(createHash('sha256').update(readFileSync(file(name))).digest('hex'), hash, name);
  }
  for (const name of ['attempts.csv', 'calls.csv']) assert(hashed.has(name), `missing checksum: ${name}`);

  const identityFields = ['suite', 'protocol', 'tool', 'model', 'task', 'round'];
  const rows = csv(file, 'attempts.csv', [...identityFields, 'reached', 'success', 'status', 'reason',
    'seconds', 'startup_s', 'api_s', 'gaps_s', 'calls', ...tokenFields, 'usd',
    'position', 'viewport', 'url_match', 'title_match', 'load_1m', 'limit_rejections', 'start_offset_s',
    'diagnostic']);
  const calls = csv(file, 'calls.csv', [...identityFields, 'call', 'at_s', 'api_s', 'previous_gap_s',
    ...tokenFields, 'usd', 'http', 'tier', 'list_cost', 'go_allowance', 'balance_cost',
    'refusal_fields', 'singleton_targets']);
  assert.equal(new Set(rows.map(key)).size, rows.length, 'duplicate attempt');
  if (expectedRows) {
    assert.equal(rows.length, expectedRows.length, 'incomplete attempt inventory');
    const identity = row => [key(row), row.position];
    assert.deepEqual(rows.map(identity), expectedRows.map(identity), 'attempt order or positions differ');
  } else {
    assert.equal(rows.length, 216, 'incomplete attempt inventory');
    const expected = models.flatMap(model => tools.flatMap(tool => sites.flatMap(task =>
      [1, 2, 3, 4].map(round => ['navigation', 'matched', tool, model, task, round].join('/')))));
    assert.deepEqual(rows.map(key).sort(), expected.sort(), 'attempt coverage differs');

    const orders = new Map();
    for (let offset = 0; offset < rows.length; offset += 3) {
      const group = rows.slice(offset, offset + 3);
      const order = group.map(row => row.tool).join('/');
      orders.set(order, (orders.get(order) || 0) + 1);
      assert(group.every(row => triple(row) === triple(group[0])), 'comparison triple is not contiguous');
      assert.deepEqual(group.map(row => row.tool).sort(), tools.slice().sort(), 'triple lacks a tool');
      assert.deepEqual(group.map(row => row.position), ['1', '2', '3'], 'triple position differs from CSV order');
    }
    assert.equal(orders.size, 6, 'expected every permutation of the libraries');
    for (const [order, count] of orders) assert.equal(count, 12, `unbalanced order: ${order}`);
    for (const model of models) for (const tool of tools) for (const position of ['1', '2', '3']) {
      assert.equal(rows.filter(row => row.model === model && row.tool === tool && row.position === position).length,
        8, `${model}/${tool}: unbalanced position ${position}`);
    }
  }

  const wires = new Map(rows.map(row => [key(row), []]));
  for (const call of calls) {
    const label = key(call);
    assert(wires.has(label), `${label}: call has no attempt`);
    // An HTTP failure without usage cannot be assigned zero cost. Reconcile it first.
    assert.equal(integer(call.http, `${label}/http`), 200, `${label}: unreconciled HTTP failure`);
    integer(call.refusal_fields, `${label}/refusal_fields`);
    integer(call.singleton_targets, `${label}/singleton_targets`);
    price(call);
    wires.get(label).push(call);
    if (call.model === models[2]) {
      assert.equal(call.tier, 'go', `${label}: Gemini billing source`);
      assert.equal(nano(call.balance_cost, `${label}/balance_cost`), 0, `${label}: nonzero Go balance cost`);
      assert.equal(nano(call.list_cost, `${label}/list_cost`), price(call), `${label}: Go list cost differs`);
      number(call.go_allowance, `${label}/go_allowance`);
    }
  }

  let previousEnd = 0;
  for (const row of rows) {
    const label = key(row), ws = wires.get(label);
    for (const field of ['reached', 'success', 'url_match', 'title_match']) {
      assert(['0', '1'].includes(row[field]), `${label}/${field}: expected 0 or 1`);
    }
    if (!row.viewport) {
      assert(!ws.length && !good(row) && row.reached === '0', `${label}: missing viewport after navigation`);
    } else assert.equal(row.viewport, '1280x813', `${label}: viewport differs`);
    number(row.load_1m, `${label}/load_1m`);
    const rejected = integer(row.limit_rejections, `${label}/limit_rejections`);
    assert.equal(row.reason === 'call_limit', rejected > 0, `${label}: call cap evidence differs`);
    if (rejected) assert.equal(ws.length, 6, `${label}: premature call limit`);
    assert.equal(row.reason === '', good(row), `${label}: unexpected or missing failure reason`);
    const reached = row.url_match === '1' && row.title_match === '1';
    assert.equal(row.reached === '1', reached, `${label}: reached differs from URL/title checks`);
    const normal = (row.tool === 'db' ? ['verified', 'completed_unverified'] : ['done']).includes(row.status);
    assert.equal(good(row), reached && normal, `${label}: completion differs from status and checks`);
    const count = integer(row.calls, `${label}/calls`);
    assert(count <= 6, `${label}: model-call limit exceeded`);
    assert.equal(ws.length, count, `${label}: call inventory differs`);
    assert.deepEqual(ws.map(call => integer(call.call, `${label}/call`)),
      Array.from({length: count}, (_, index) => index + 1), `${label}: call order differs`);
    assert.equal(sum(ws, price), price(row), `${label}: total cost differs`);
    for (const field of tokenFields) {
      assert.equal(sum(ws, call => integer(call[field], `${label}/${field}`)), integer(row[field], `${label}/${field}`),
        `${label}: total ${field} differs`);
    }
    const seconds = number(row.seconds, `${label}/seconds`);
    const startup = number(row.startup_s, `${label}/startup_s`);
    const offset = number(row.start_offset_s, `${label}/start_offset_s`);
    assert(offset + tolerance >= previousEnd, `${label}: overlapping attempts`);
    previousEnd = offset + seconds;
    assert(seconds >= startup, `${label}: startup exceeds total time`);
    const limit = seconds - startup;
    let end = 0, rawEnd = 0, api = 0, gaps = 0;
    for (const [index, call] of ws.entries()) {
      const at = number(call.at_s, `${label}/at_s`);
      const duration = number(call.api_s, `${label}/api_s`);
      if (index === 0) assert.equal(call.previous_gap_s, '', `${label}: first call cannot have a previous gap`);
      else {
        assert(at >= number(ws[index - 1].at_s, `${label}/previous at_s`), `${label}: calls are out of time order`);
        near(number(call.previous_gap_s, `${label}/previous_gap_s`), Math.max(0, at - rawEnd), `${label}: call gap`);
      }
      rawEnd = Math.max(rawEnd, at + duration);
      const start = Math.min(at, limit), stop = Math.min(at + duration, limit);
      if (index) gaps += Math.max(0, start - end);
      api += Math.max(0, stop - Math.max(end, start));
      end = Math.max(end, stop);
    }
    near(number(row.api_s, `${label}/api_s`), api, `${label}: API interval union`);
    near(number(row.gaps_s, `${label}/gaps_s`), gaps, `${label}: inter-call gaps`);
  }

  const cost = sum(rows, price);
  const conservative = sum(rows, row => price(row) * (row.model === models[0] ? 2 : 1));
  assert(conservative <= budgetNano, `conservative API-equivalent total exceeds the $${budgetNano / 1e9} campaign cap`);
  const usd = value => (value / 1e9).toFixed(9);
  // The recorded times have millisecond precision. A median may land halfway between two ticks.
  const ms = seconds => Math.round(Number(seconds) * 1000);
  const duration = (sample, field = 'seconds') => {
    const middle = median(sample.map(row => ms(row[field])));
    return middle === null ? 'n/a' : (Math.round(middle) / 1000).toFixed(3);
  };
  const delta = value => value === null ? 'n/a' : `${value > 1 ? '+' : ''}${((value - 1) * 100).toFixed(1)}%`;

  if (report) {
    console.log('PASS', rows.length, 'attempts,', calls.length, 'calls, USD', usd(cost), 'conservative USD', usd(conservative));
    const incomplete = new Set(rows.filter(row => !row.viewport || row.calls === '0').map(triple));
    const unfinished = new Set(rows.filter(row => !good(row)).map(triple));
    console.log('Groups with a missing viewport or no provider call:', incomplete.size);
    for (const tool of tools) {
      const kept = rows.filter(row => row.tool === tool && !incomplete.has(triple(row)));
      const shared = rows.filter(row => row.tool === tool && !unfinished.has(triple(row)));
      console.log(tool, `${kept.filter(good).length}/${kept.length} finished in the remaining groups`,
        'shared by all three', shared.length, 'median s', duration(shared),
        'calls', sum(shared, row => +row.calls), 'USD', usd(sum(shared, price)));
    }
    for (const model of [null, ...models]) for (const tool of tools) {
      const selected = rows.filter(row => (!model || row.model === model) && row.tool === tool);
      console.log(model || 'All models', tool, `${selected.filter(good).length}/${selected.length} finished`,
        `${selected.filter(row => row.reached === '1').length} reached`,
        'median s', duration(selected), 'median startup s', duration(selected, 'startup_s'),
        'calls', sum(selected, row => +row.calls), 'tokens in', sum(selected, row => +row.input_tokens),
        'USD', usd(sum(selected, price)));
    }
    const comparisons = [['db', 'jev-ra'], ['db', 'jev-ultrafast'], ['jev-ultrafast', 'jev-ra']];
    for (const model of [null, ...models]) for (const [tool, comparator] of comparisons) {
      const selected = rows.filter(row => !model || row.model === model);
      const other = new Map(selected.filter(row => row.tool === comparator).map(row => [triple(row), row]));
      const first = selected.filter(row => row.tool === tool);
      const pairs = first.map(row => [row, other.get(triple(row))])
        .filter(([left, right]) => good(left) && good(right));
      const ratio = (sample, subtractStartup) => median(sample.map(([left, right]) => {
        const a = ms(left.seconds) - (subtractStartup ? ms(left.startup_s) : 0);
        const b = ms(right.seconds) - (subtractStartup ? ms(right.startup_s) : 0);
        assert(a > 0 && b > 0, 'shared finish must have positive duration');
        return a / b;
      }));
      console.log(model || 'All models', tool, '/', comparator, pairs.length, 'shared finishes, time',
        delta(ratio(pairs, false)), 'excluding startup', delta(ratio(pairs, true)),
        'cost (all attempts)', delta(sum(first, price) / sum([...other.values()], price)));
      if (!model) {
        const otherRounds = pairs.filter(([row]) => row.round !== '2');
        console.log('  Excluding round 2:', otherRounds.length, 'pairs, time', delta(ratio(otherRounds, false)),
          'excluding startup', delta(ratio(otherRounds, true)));
      }
    }
    console.log('Saved-data verification does not repeat live page checks or provider requests.');
  }
  return {rows, calls, wires, hashed, cost, conservative};
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  verifyBenchmark();
}
