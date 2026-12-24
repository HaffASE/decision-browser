// Offline checks for the saved WebMCP A/B/C experiment. Node.js 20+, no dependencies.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';

const models = ['jev-1.16.0', 'gpt-6-luna', 'gemini-decision-2'];
const arms = ['A', 'B', 'C'];
const rounds = [1, 2, 3];
const attemptHeader = 'id,model,task,round,arm,position,order,success,status,terminal,seconds,provider_seconds,calls,input_tokens,output_tokens,cache_read,cache_write,nano_usd,steps,plans,webmcp,events,oracle,page_checks,cleanup,false_success,first_mismatch';
const callHeader = 'id,call,http,seconds,input_tokens,output_tokens,cache_read,cache_write,nano_usd,go_allowance,go_balance_charge,menu_sha256,input_sha256';
const tokenFields = ['input_tokens', 'output_tokens', 'cache_read', 'cache_write'];
const flags = ['success', 'oracle', 'page_checks', 'cleanup', 'false_success'];
const sum = (rows, fn) => rows.reduce((total, row) => total + fn(row), 0);
const good = row => row.success === '1';
const triple = row => [row.model, row.task, row.round].join('/');
const usd = nano => (nano / 1e9).toFixed(9);

function csv(file, header, label) {
  const text = readFileSync(file, 'utf8');
  assert(!text.includes('"'), `${label}: quoted fields are outside this format`);
  const lines = text.trimEnd().split(/\r?\n/);
  assert.equal(lines.shift(), header, `${label}: header differs`);
  const fields = header.split(',');
  return lines.map((line, index) => {
    assert(line && !line.includes('\r'), `${label}:${index + 2}: malformed line`);
    const values = line.split(',');
    assert.equal(values.length, fields.length, `${label}:${index + 2}: field count`);
    return Object.fromEntries(fields.map((name, i) => [name, values[i]]));
  });
}

function number(value, label) {
  assert(/^\d+(?:\.\d+)?$/.test(value), `${label}: nonnegative decimal required`);
  const result = Number(value);
  assert(Number.isFinite(result), `${label}: finite number required`);
  return result;
}

function integer(value, label) {
  assert(/^\d+$/.test(value), `${label}: integer required`);
  const result = Number(value);
  assert(Number.isSafeInteger(result), `${label}: safe integer required`);
  return result;
}

function median(values) {
  const ordered = values.slice().sort((a, b) => a - b);
  const middle = ordered.length >> 1;
  return ordered.length ? ordered.length % 2 ? ordered[middle] : (ordered[middle - 1] + ordered[middle]) / 2 : null;
}

function price(model, row) {
  const [input, , cached, written] = tokenFields.map(field => integer(row[field], `${row.id}/${field}`));
  assert(cached + written <= input, `${row.id}: cache tokens exceed input`);
  const cost = model === models[0] ? input * 21
    : model === models[1] ? (input - cached - written) * 100 + cached * 10 + written * 125
    : input * 100;
  assert(Number.isSafeInteger(cost), `${row.id}: unsafe cost`);
  assert.equal(integer(row.nano_usd, `${row.id}/nano_usd`), cost, `${row.id}: token price differs`);
  return cost;
}

function delta(ratio) {
  return ratio === null ? 'n/a' : `${ratio >= 1 ? '+' : ''}${((ratio - 1) * 100).toFixed(1)}%`;
}

export function verifyBenchmark(directory = new URL('.', import.meta.url), {
  report = true,
  fixtureFile = new URL('../../../fixtures/cases.json', import.meta.url),
  budgetNano = 250_000_000,
} = {}) {
  if (!(directory instanceof URL)) directory = pathToFileURL(resolve(directory) + '/');
  const file = name => new URL(name, directory);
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

  const cases = JSON.parse(readFileSync(fixtureFile, 'utf8')).cases.filter(row => row.kind === 'long');
  assert.equal(cases.length, 5, 'expected five long scenarios');
  const corpus = new Map(cases.map(row => [row.name, row]));
  assert.equal(corpus.size, 5, 'duplicate long scenario');
  const rows = csv(file('attempts.csv'), attemptHeader, 'attempts.csv');
  const calls = csv(file('calls.csv'), callHeader, 'calls.csv');
  assert.equal(rows.length, 135, 'expected 135 attempts');
  const expected = models.flatMap(model => cases.flatMap(test => rounds.flatMap(round => arms.map(arm => `${model}/${test.name}/r${round}/${arm}`))));
  assert.deepEqual(rows.map(row => row.id).sort(), expected.sort(), 'attempt coverage differs');
  const inventory = new Map(rows.map(row => [row.id, row]));
  assert.equal(inventory.size, rows.length, 'duplicate attempt');

  const orders = new Map();
  for (const row of rows) {
    assert.equal(row.id, `${row.model}/${row.task}/r${row.round}/${row.arm}`, `${row.id}: identity differs`);
    assert(models.includes(row.model) && arms.includes(row.arm) && corpus.has(row.task), `${row.id}: invalid identity`);
    assert(rounds.includes(integer(row.round, `${row.id}/round`)), `${row.id}: invalid round`);
    assert(/^(?:ABC|ACB|BAC|BCA|CAB|CBA)$/.test(row.order), `${row.id}: invalid arm order`);
    const position = integer(row.position, `${row.id}/position`);
    assert(position >= 1 && position <= 3 && row.order[position - 1] === row.arm, `${row.id}: position differs`);
    const previous = orders.get(triple(row));
    assert(!previous || previous === row.order, `${row.id}: paired orders differ`);
    orders.set(triple(row), row.order);
  }
  for (const model of models) for (const test of cases) for (const arm of arms) {
    const sample = rows.filter(row => row.model === model && row.task === test.name && row.arm === arm);
    assert.deepEqual(sample.map(row => +row.position).sort(), [1, 2, 3], `${model}/${test.name}/${arm}: unbalanced positions`);
  }
  const orderCounts = new Map();
  for (const order of orders.values()) orderCounts.set(order, (orderCounts.get(order) || 0) + 1);
  assert.equal(orderCounts.size, 6, 'expected all six arm orders');
  assert(Math.max(...orderCounts.values()) - Math.min(...orderCounts.values()) <= 1, 'unbalanced arm orders');

  const wires = new Map(rows.map(row => [row.id, []]));
  for (const call of calls) {
    const attempt = inventory.get(call.id);
    assert(attempt, `${call.id}: call has no attempt`);
    const callIndex = integer(call.call, `${call.id}/call`);
    assert.equal(integer(call.http, `${call.id}/${callIndex}/http`), 200, `${call.id}: unreconciled HTTP failure`);
    number(call.seconds, `${call.id}/${callIndex}/seconds`);
    const cost = price(attempt.model, call);
    assert(integer(call.input_tokens, `${call.id}/input_tokens`) <= 272_000, `${call.id}: input bound exceeded`);
    for (const field of ['menu_sha256', 'input_sha256']) assert(/^[a-f0-9]{64}$/.test(call[field]), `${call.id}/${callIndex}: invalid ${field}`);
    if (attempt.model === models[2]) {
      const allowance = number(call.go_allowance, `${call.id}/go_allowance`);
      assert.equal(number(call.go_balance_charge, `${call.id}/go_balance_charge`), 0, `${call.id}: nonzero Go balance charge`);
      assert(allowance >= 0 && Number.isFinite(cost), `${call.id}: invalid Go receipt`);
    } else {
      assert.equal(call.go_allowance, '', `${call.id}: unexpected Go allowance`);
      assert.equal(call.go_balance_charge, '', `${call.id}: unexpected Go balance charge`);
    }
    wires.get(call.id).push(call);
  }

  for (const row of rows) {
    const ws = wires.get(row.id);
    const test = corpus.get(row.task);
    for (const flag of flags) assert(['0', '1'].includes(row[flag]), `${row.id}/${flag}: expected 0 or 1`);
    assert(['verified', 'task_failure', 'incorrect_effect', 'infrastructure_error'].includes(row.status), `${row.id}: unknown classification`);
    assert(row.terminal, `${row.id}: missing terminal status`);
    const count = integer(row.calls, `${row.id}/calls`);
    assert(count <= test.max_provider_calls, `${row.id}: model-call limit exceeded`);
    assert.equal(ws.length, count, `${row.id}: call inventory differs`);
    assert.deepEqual(ws.map(call => +call.call), Array.from({length: count}, (_, index) => index), `${row.id}: call order differs`);
    assert.equal(sum(ws, call => price(row.model, call)), price(row.model, row), `${row.id}: total cost differs`);
    for (const field of tokenFields) assert.equal(sum(ws, call => +call[field]), integer(row[field], `${row.id}/${field}`), `${row.id}: total ${field} differs`);
    const seconds = number(row.seconds, `${row.id}/seconds`);
    const provider = number(row.provider_seconds, `${row.id}/provider_seconds`);
    assert(seconds > 0 && provider <= seconds + .001, `${row.id}: invalid elapsed/provider duration`);
    assert(Math.abs(provider - sum(ws, call => +call.seconds)) <= (count + 1) * .000001, `${row.id}: provider durations differ`);
    const steps = integer(row.steps, `${row.id}/steps`);
    const plans = integer(row.plans, `${row.id}/plans`);
    const native = integer(row.webmcp, `${row.id}/webmcp`);
    const events = integer(row.events, `${row.id}/events`);
    assert(steps <= test.max_steps, `${row.id}: browser-step limit exceeded`);
    assert(plans <= count && native <= plans, `${row.id}: plan/native count exceeds decisions`);
    if (row.arm === 'A') assert.equal(plans, 0, `${row.id}: baseline has compound plans`);
    if (row.arm !== 'C') assert.equal(native, 0, `${row.id}: unexpected native execution`);
    if (row.first_mismatch !== '') {
      const mismatch = integer(row.first_mismatch, `${row.id}/first_mismatch`);
      assert(mismatch >= 1 && mismatch <= Math.max(events, test.expected_events.length), `${row.id}: invalid event mismatch index`);
      assert.equal(row.oracle, '0', `${row.id}: mismatch cannot pass the oracle`);
    }
    assert.equal(row.false_success === '1', row.terminal === 'verified' && row.oracle === '0', `${row.id}: false-success flag differs`);
    const verified = row.status === 'verified' && row.terminal === 'verified' && ['oracle', 'page_checks', 'cleanup'].every(field => row[field] === '1');
    assert.equal(good(row), verified, `${row.id}: success differs from terminal and independent checks`);
    assert.equal(row.status === 'verified', good(row), `${row.id}: verified classification differs`);
    if (row.oracle === '1') {
      assert.equal(events, test.expected_events.length, `${row.id}: oracle passed with an incomplete event inventory`);
      assert.equal(row.first_mismatch, '', `${row.id}: oracle passed with an event mismatch`);
    }
    if (good(row)) {
      assert(count > 0, `${row.id}: successful task never exercised the provider`);
      assert.equal(row.false_success, '0', `${row.id}: successful task is falsely reported`);
      if (row.arm !== 'A') assert.equal(plans, test.expected_events.length, `${row.id}: successful compound task has a different plan count`);
      if (row.arm === 'C') assert.equal(native, test.expected_events.length, `${row.id}: successful native task lacks execution receipts`);
    }
  }

  const cost = sum(rows, row => price(row.model, row));
  const conservative = sum(rows, row => price(row.model, row) * (row.model === models[0] ? 2 : 1));
  assert(conservative <= budgetNano, 'conservative API-equivalent total exceeds the campaign cap');

  const hashes = [];
  for (const row of rows.filter(row => row.arm === 'B')) {
    const other = inventory.get(`${row.model}/${row.task}/r${row.round}/C`);
    assert(other, `${row.id}: missing C counterpart`);
    const left = wires.get(row.id), right = wires.get(other.id);
    hashes.push({id: triple(row), sharedSuccess: good(row) && good(other),
      equalCalls: left.length === right.length,
      equalMenus: left.length === right.length && left.every((call, index) => call.menu_sha256 === right[index].menu_sha256),
      equalInputs: left.length === right.length && left.every((call, index) => call.input_sha256 === right[index].input_sha256)});
  }

  const summaries = [];
  for (const [dimension, names] of [['all', [null]], ['model', models], ['task', cases.map(test => test.name)]]) {
    for (const name of names) for (const arm of arms) {
      const sample = rows.filter(row => row.arm === arm && (name === null || row[dimension] === name));
      const groups = new Map();
      for (const row of sample) {
        const key = `${row.model}/${row.task}`;
        groups.set(key, (groups.get(key) || 0) + Number(good(row)));
      }
      summaries.push({dimension, name: name || 'All', arm, attempts: sample.length,
        successes: sample.filter(good).length, medianSeconds: median(sample.map(row => +row.seconds)),
        calls: sum(sample, row => +row.calls), inputTokens: sum(sample, row => +row.input_tokens),
        nanoUsd: sum(sample, row => +row.nano_usd), passAllThree: [...groups.values()].filter(count => count === 3).length,
        groups: groups.size, falseSuccesses: sum(sample, row => +row.false_success)});
    }
  }
  const comparisons = [];
  for (const model of [null, ...models]) for (const [arm, baseline] of [['B', 'A'], ['C', 'A'], ['C', 'B']]) {
    const first = rows.filter(row => row.arm === arm && (!model || row.model === model));
    const pairs = first.map(row => [row, inventory.get(`${row.model}/${row.task}/r${row.round}/${baseline}`)])
      .filter(([left, right]) => good(left) && good(right));
    const base = rows.filter(row => row.arm === baseline && (!model || row.model === model));
    comparisons.push({model: model || 'All', arm, baseline, pairs: pairs.length,
      medianTimeRatio: median(pairs.map(([left, right]) => +left.seconds / +right.seconds)),
      costRatio: sum(first, row => +row.nano_usd) / sum(base, row => +row.nano_usd),
      callRatio: sum(first, row => +row.calls) / sum(base, row => +row.calls)});
  }
  if (report) {
    console.log('PASS', rows.length, 'attempts,', calls.length, 'calls, API equivalent USD', usd(cost), 'conservative USD', usd(conservative));
    for (const row of summaries) console.log(row.dimension, row.name, row.arm,
      `${row.successes}/${row.attempts} verified`, 'median s', row.medianSeconds.toFixed(3),
      'calls', row.calls, 'tokens in', row.inputTokens, 'USD', usd(row.nanoUsd),
      'pass all three', `${row.passAllThree}/${row.groups}`, 'false successes', row.falseSuccesses);
    for (const row of comparisons) console.log(row.model, `${row.arm}/${row.baseline}`,
      row.pairs, 'shared finishes, paired time', delta(row.medianTimeRatio),
      'cost all attempts', delta(row.costRatio), 'calls all attempts', delta(row.callRatio));
    console.log('B/C trace pairs', hashes.length,
      'equal call count', hashes.filter(row => row.equalCalls).length,
      'equal menus', hashes.filter(row => row.equalMenus).length,
      'equal normalized inputs', hashes.filter(row => row.equalInputs).length);
    console.log('Go allowance', sum(calls.filter(call => call.go_allowance !== ''), call => +call.go_allowance).toFixed(9),
      'Go balance charge', sum(calls.filter(call => call.go_balance_charge !== ''), call => +call.go_balance_charge).toFixed(9));
    console.log('Saved-data checks recompute arithmetic and consistency. They do not repeat live page checks or provider requests.');
  }
  return {rows, calls, wires, hashed, cost, conservative, summaries, comparisons, hashes};
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) verifyBenchmark();
