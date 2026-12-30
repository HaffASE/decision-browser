import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { parseArgs } from 'node:util';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { digest, limits, scenario, schedule } from './find-fixtures.mjs';

export const variants = ['baseline', 'wait', 'tables', 'conditions', 'all'];
export const files = ['manifest.json','attempts.jsonl','calls.jsonl','oracle.jsonl','summary.json','report.md'];
export function tools() {
  const names = ['find-benchmark.mjs', 'find-fixtures.mjs', 'find-verify.mjs'];
  return Object.fromEntries(names.map(name => [name, digest(readFileSync(new URL(name, import.meta.url)))]));
}
export const root = fileURLToPath(new URL('../', import.meta.url));
export const builtBinary = join(root, 'target/debug/decision-browser');
export function source() {
  const git = (...args) => execFileSync('git', args, {cwd:root, encoding:'utf8'});
  const revision = git('rev-parse', 'HEAD').trim();
  const dirty = !!git('status', '--porcelain', '-uall');
  // Include untracked build inputs without recording their paths or contents in the manifest.
  const paths = git('ls-files', '-z', '--cached', '--others', '--exclude-standard', '--',
    'src', 'assets', 'fixtures', 'contracts', 'examples', 'skills', 'Cargo.toml', 'Cargo.lock', 'build.rs')
    .split('\0').filter(Boolean).sort();
  const content = paths.map(name => [name, digest(readFileSync(join(root, name)))]);
  return {revision, dirty, source_sha256:digest(JSON.stringify(content))};
}

function checkBuild(manifest, expected, diagnostic) {
  assert.match(manifest.source_sha256, /^[a-f0-9]{64}$/);
  assert.equal(manifest.revision, expected.revision, 'revision mismatch');
  assert.equal(manifest.binary_sha256, expected.binary_sha256, 'binary mismatch');
  if (expected.source_sha256) assert.equal(manifest.source_sha256, expected.source_sha256, 'source mismatch');
  if (!diagnostic) {
    assert.equal(manifest.build, 'cargo', 'external binaries require --diagnostic');
    assert.equal(manifest.dirty, false, 'dirty build requires --diagnostic');
    assert(!expected.dirty, 'verify from a clean checkout or provide independent pins');
  }
}
const sum = numbers => numbers.reduce((a, b) => a + b, 0);
// Count each attempt once, including attempts which ended at a call limit.
// Evidence shown only after the first proposed answer cannot explain it.
function observations(group, ok) {
  const click = group.findIndex(c => c.received.action === 'click');
  const sequence = group.map(c => ({wait:'W', scroll:'S'})[c.received.action] ?? '-').join('');
  const shown = group.slice(0, click < 0 ? group.length : click + 1).some(c => c.start.fact_present);
  const first = sequence.indexOf('WWS');
  return {
    shown, choice_without_fact: click >= 0 && !shown,
    success_with_fact: ok && click >= 0 && shown,
    wws: first >= 0,
    first_wws_next: first < 0 ? null : group[first + 3]?.received.action ?? 'end',
    double_wws: sequence.includes('WWSWWS'),
    extended_cycle: /WW+SWW+S/.test(sequence),
  };
}

function aggregate(rows) {
  const count = rows.length;
  const successes = rows.filter(row => row.ok).length;
  const total = field => sum(rows.map(row => row[field]));
  const shown = total('shown'), withFact = total('success_with_fact');
  const next = action => rows.filter(row => row.first_wws_next === action).length;
  const sorted = rows.map(row => row.ms).filter(Number.isFinite).sort((a,b) => a - b);
  return { count, successes, success_rate:successes / count, calls:total('calls'), mean_calls:total('calls') / count,
    fact_shown:shown, choices_without_fact:total('choice_without_fact'),
    successes_with_fact:withFact, success_with_fact_rate:withFact / count,
    success_given_fact_rate:shown ? withFact / shown : null,
    wws_attempts:total('wws'), wait_after_first_wws:next('wait'), scroll_after_first_wws:next('scroll'),
    double_wws_attempts:total('double_wws'), extended_cycle_attempts:total('extended_cycle'),
    input_bytes:total('bytes'), output_bytes:total('output'), scroll_proposals:total('scrolls'), wait_proposals:total('waits'),
    mcp_calls:total('mcp_calls'), steps:total('steps'), reobservations:total('reobservations'),
    provider_ms:total('provider_ms'), startup_ms:total('startup_ms'), task_ms:total('ms'),
    timed:sorted.length, p95_task_ms:sorted[Math.ceil(sorted.length * 0.95) - 1] ?? null, calls_per_success:successes ? total('calls') / successes : null };
}

export function summarize(manifest, { attempts, calls, oracle }) {
  assert(variants.includes(manifest.variant), 'invalid experiment variant');
  assert.equal(manifest.mode, 'fixture');
  assert.equal(manifest.model, 'loopback-script');
  assert.deepEqual(manifest.limits, limits);
  assert.deepEqual(manifest.tools, tools());
  for (const key of ['binary_sha256','chrome_sha256']) assert.match(manifest[key], /^[a-f0-9]{64}$/);
  assert.match(manifest.revision, /^[a-f0-9]{40}$/);
  assert.deepEqual(manifest.schedule, schedule(manifest));
  assert.equal(attempts.length, manifest.schedule.length);
  assert.equal(oracle.length, attempts.length);
  const rows = [];
  let offset = 0;
  const first = new Map();
  for (const [index, row] of attempts.entries()) {
    const { id, name, round, arm, usage } = row;
    assert.deepEqual({ id, name, round, arm }, manifest.schedule[index]);
    const { expected, control } = scenario(row, manifest.seed);
    const witness = oracle[index];
    assert.equal(witness.id, id);
    assert.equal(witness.expected, expected);
    const group = [];
    while (calls[offset]?.id === id) group.push(calls[offset++]);
    const {events} = witness;
    const ok = usage != null && row.terminal === 'verified' && row.functional === 'verified' && witness.invalid === false && witness.visits === 1 &&
      events.length === 2 && events[0].action === 'open' && events[1].action === expected &&
      events[0].height === events[1].height && events[0].height > 0 && events[0].y === 0;
    if (usage) {
      assert(row.task_ms > 0 && row.startup_ms >= 0 && row.mcp_calls >= 1);
      assert.equal(group.length, usage.calls);
      assert(usage.calls <= limits.max_provider_calls && usage.steps <= limits.max_steps);
      assert(usage.input_bytes <= limits.max_input_bytes && usage.output_bytes <= limits.max_output_bytes);
    }
    let previous = 0;
    for (const [i, call] of group.entries()) {
      const {start, end, received} = call;
      assert.equal(call.id, id);
      assert(start?.event === 'start' && start.kind === 'decision' && start.call === i+1);
      assert(end?.event === 'end' && end.kind === start.kind && end.call === start.call);
      assert(start.at_us >= previous && end.at_us >= start.at_us);
      previous = end.at_us;
      assert(received && received.input === start.input_bytes && received.output === end.output_bytes);
      assert(['none','viewport','find','both'].includes(received.fact));
      assert.equal(received.fact, start.fact_channel);
      assert.equal(start.fact_present, received.fact !== 'none');
      assert.equal(received.scope, !i || arm === 'A' ? null : arm === 'B' ? 'viewport' : 'loaded_document');
      if (received.scope) {
        assert.equal(received.coverage, 'complete');
        assert(Number.isInteger(received.hits) && received.hits >= 0 && received.hits <= 6);
      }
      assert(end.http_status === 200 && end.error === null && end.usage_complete && end.usage_source === 'usage');
      // Sentinel values exercise the parser. Never use them to estimate model costs.
      assert(end.input_tokens === 1 && end.output_tokens === 1 && end.cache_read === null && end.cache_write === null);
      if (!i) {
        const key = name + '/' + round;
        assert.match(received.initial, /^[a-f0-9]{64}$/);
        if (!first.has(key)) first.set(key, received.initial);
        assert.equal(received.initial, first.get(key), 'different initial requests');
        assert.equal(received.fact, 'none');
      }
    }
    const bytes = sum(group.map(c => c.start.input_bytes));
    const output = sum(group.map(c => c.end.output_bytes));
    if (usage && row.terminal === 'verified') {
      assert.equal(bytes, usage.input_bytes);
      assert.equal(output, usage.output_bytes);
    }
    const actions = group.map(c => c.received.action);
    const scrolls = actions.filter(a => a === 'scroll').length;
    let qualified = ok && group.length >= 2 && actions[0] === 'check' && actions.at(-1) === 'click' &&
      group.at(-1).start.fact_present && usage.steps + row.reobservations === group.length &&
      actions.slice(1, -1).every(a => ['scroll', 'wait'].includes(a));
    if (qualified && !control && !name.endsWith('-5')) {
      const after = group[1].received;
      qualified = arm === 'C' ? after.fact === 'find' && group.length === 2 && events[1].y === 0 :
        after.fact === 'none' && scrolls > 0 && events[1].y > 0;
    }
    if (qualified && control) {
      const second = group[1].received;
      const expectedFact = name.startsWith('screen-') && arm !== 'A' ? 'both' : 'viewport';
      qualified = group.length === 2 && events[1].y === 0 && second.fact === expectedFact;
    }
    rows.push({ id, arm, ok, qualified, ...observations(group, ok), calls:group.length, scrolls, bytes, output, control,
      waits:actions.filter(a => a === 'wait').length, mcp_calls:row.mcp_calls ?? 0,
      steps:usage?.steps ?? null, reobservations:row.reobservations ?? null,
      startup_ms:row.startup_ms ?? 0, ms:row.task_ms ?? null,
      provider_ms:sum(group.map(c => c.end.at_us - c.start.at_us)) / 1000 });
  }
  assert.equal(calls.length, offset);
  const groups = {};
  for (const label of ['all','target','control']) {
    const selected = rows.filter(row => label === 'all' || row.control === (label === 'control'));
    if (selected.length) groups[label] = Object.fromEntries(['A','B','C'].map(arm =>
      [arm, aggregate(selected.filter(row => row.arm === arm))]));
  }
  const pairs = {};
  for (const [a, b] of ['CA', 'BA', 'CB']) {
    const left = rows.filter(r => r.arm === a), right = rows.filter(r => r.arm === b);
    const both = left.map((r, i) => r.ok && right[i].ok);
    pairs[a+b] = { wins:left.filter((r,i) => r.ok && !right[i].ok).length,
      losses:left.filter((r,i) => !r.ok && right[i].ok).length, common:both.filter(Boolean).length,
      both_failed:left.filter((r,i) => !r.ok && !right[i].ok).length,
      success_delta_pp:100 * (groups.all[a].success_rate - groups.all[b].success_rate),
      success_with_fact_delta_pp:100 * (groups.all[a].success_with_fact_rate - groups.all[b].success_with_fact_rate),
      call_delta_pct:groups.all[b].calls ? 100 * (groups.all[a].calls / groups.all[b].calls - 1) : null,
      shared_call_delta:sum(left.map((r,i) => both[i] ? r.calls - right[i].calls : 0)) };
  }
  return { variant:manifest.variant, passed:rows.every(row => row.qualified), failed:rows.filter(row => !row.ok).map(row => row.id),
    protocol_failures:rows.filter(row => row.ok && !row.qualified).map(row => row.id), groups, pairs };
}

export function report(summary) {
  return ['# Post-action find · loopback fixtures · ' + summary.variant, '', summary.passed ? 'PASS' : 'FAIL', '',
    'The policy is scripted. Input bytes and calls were observed. Sentinel usage cannot establish model quality, token savings or cost.', '',
    '| Set | Arm | Verified first choices | Successes with fact | Fact shown | Choices without fact | Calls | Input bytes |',
    '|---|---|---:|---:|---:|---:|---:|---:|',
    ...Object.entries(summary.groups).flatMap(([group, arms]) => Object.entries(arms).map(([arm, r]) =>
      `| ${group} | ${arm} | ${r.successes}/${r.count} | ${r.successes_with_fact}/${r.count} | ${r.fact_shown} | ${r.choices_without_fact} | ${r.calls} | ${r.input_bytes} |`)), '',
    '| Set | Arm | Scroll proposals | WWS | Next WAIT | Next Scroll | WWSWWS | Extended cycle |',
    '|---|---|---:|---:|---:|---:|---:|---:|',
    ...Object.entries(summary.groups).flatMap(([group, arms]) => Object.entries(arms).map(([arm, r]) =>
      `| ${group} | ${arm} | ${r.scroll_proposals} | ${r.wws_attempts} | ${r.wait_after_first_wws} | ${r.scroll_after_first_wws} | ${r.double_wws_attempts} | ${r.extended_cycle_attempts} |`)), ''].join('\n');
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const {values:args, positionals} = parseArgs({allowPositionals:true, options:{
    'self-test':{type:'boolean'}, diagnostic:{type:'boolean'}, revision:{type:'string'},
    sha256:{type:'string'}, binary:{type:'string'},
  }});
  assert(positionals.length === 1 && !(args.sha256 && args.binary));
  assert(!args.revision || args.sha256 || args.binary, 'pin a binary together with the revision');
  const read = name => readFileSync(join(positionals[0], name), 'utf8');
  assert.equal(read('SHA256SUMS'), files.map(name => digest(read(name)) + '  ' + name + '\n').join(''));
  const manifest = JSON.parse(read('manifest.json'));
  const expected = args.revision ? {revision:args.revision} : source();
  expected.binary_sha256 = args.sha256 ?? digest(readFileSync(args.binary ?? builtBinary));
  checkBuild(manifest, expected, args.diagnostic);
  if (args.diagnostic) console.log('Diagnostic only. Build provenance is unqualified.');
  const data = Object.fromEntries(['attempts','calls','oracle'].map(name =>
    [name, read(name + '.jsonl').trim().split('\n').filter(Boolean).map(JSON.parse)]));
  const result = summarize(manifest, data);
  assert.deepEqual(result, JSON.parse(read('summary.json')));
  assert.equal(report(result), read('report.md'));
  assert(result.passed, 'fixture qualification failed');
  if (args['self-test']) {
    assert.throws(() => summarize({...manifest, variant:'unknown'}, data), /invalid experiment variant/);
    const trace = (seq, factAt, ok = true) => observations([...seq].map((ch, i) => ({
      received:{action:({W:'wait', S:'scroll', C:'click'})[ch]}, start:{fact_present:i === factAt},
    })), ok);
    assert.deepEqual(trace('WWSWWSWWSC', 9), {
      shown:true, choice_without_fact:false, first_wws_next:'wait',
      success_with_fact:true, wws:true, double_wws:true, extended_cycle:true,
    });
    assert.deepEqual(trace('WWSWWWSC', 6, false), {
      shown:true, choice_without_fact:false, first_wws_next:'wait',
      success_with_fact:false, wws:true, double_wws:false, extended_cycle:true,
    });
    assert(trace('WWSCWWS', 5).choice_without_fact);
    assert(!trace('WWSCWWS', 5).success_with_fact);
    assert.equal(trace('WWSSWWSC', 7).first_wws_next, 'scroll');
    assert.equal(trace('WWS', 1).first_wws_next, 'end');
    assert.equal(trace('WSC', 1).first_wws_next, null);
    assert(!trace('WWS', -1, false).choice_without_fact);
    assert(!trace('WWSCWWS', 5).extended_cycle);
    assert(trace('WSC', 1).success_with_fact);
    assert(!trace('WWS', 1).success_with_fact);
    const choice = (seq, factAt, ok) => ({
      ok, calls:seq.length, waits:2, scrolls:seq.split('S').length - 1,
      bytes:0, output:0, mcp_calls:0, steps:seq.length, reobservations:0,
      provider_ms:0, startup_ms:0, ms:0, ...trace(seq, factAt, ok),
    });
    const unseen = choice('WWSC', -1, true);
    const mixed = aggregate([unseen, choice('WWSSC', 4, true), choice('WWSWC', 3, false)]);
    assert.equal(mixed.success_rate, 2 / 3);
    assert.equal(mixed.success_with_fact_rate, 1 / 3);
    assert.equal(mixed.success_given_fact_rate, 1 / 2);
    assert.equal(mixed.choices_without_fact, 1);
    assert.equal(mixed.wait_after_first_wws, 1);
    assert.equal(mixed.scroll_after_first_wws, 1);
    assert.equal(aggregate([unseen]).success_given_fact_rate, null);
    for (const field of ['revision','binary_sha256']) {
      const changed = manifest[field].replace(/^./, c => c === 'a' ? 'b' : 'a');
      assert.throws(() => checkBuild({...manifest, [field]:changed}, expected, args.diagnostic));
    }
    const clean = {...manifest, build:'cargo', dirty:false};
    checkBuild(clean, clean, false);
    assert.throws(() => checkBuild({...clean, dirty:true}, clean, false));
    assert.throws(() => checkBuild({...clean, build:'external'}, clean, false));
    const deviation = structuredClone(data);
    const c = deviation.attempts.find(row => row.arm === 'C');
    deviation.calls.find(call => call.id === c.id).received.action = 'scroll';
    const offProtocol = summarize(manifest, deviation);
    assert.deepEqual(offProtocol.protocol_failures, [c.id]);
    assert(!offProtocol.passed);
    assert.deepEqual(offProtocol.pairs, result.pairs);
    assert.equal(offProtocol.groups.all.C.scroll_proposals, result.groups.all.C.scroll_proposals + 1);
    for (const mutate of [
      d => d.attempts.push(d.attempts[0]),
      d => d.attempts.reverse(),
      d => d.attempts.pop(),
      d => d.calls.shift(),
      d => d.calls[0].start.kind = 'helper',
      d => d.calls[0].end.input_tokens = null,
      d => d.calls[0].end.cache_read = 1,
      d => d.calls[0].received.fact = 'find',
      d => d.attempts[0].usage.calls++,
      d => d.attempts[0].usage.steps = limits.max_steps + 1,
    ]) {
      const copy = structuredClone(data);
      mutate(copy);
      assert.throws(() => summarize(manifest, copy));
    }
    for (const failure of [
      {terminal:'completed_unverified'}, {terminal:'failed'}, {terminal:undefined},
      {functional:undefined}, {terminal:'harness_error', usage:null},
    ]) {
      const failed = structuredClone(data);
      const row = Object.assign(failed.attempts[0], failure);
      const summary = summarize(manifest, failed);
      assert.deepEqual(summary.failed, [row.id]);
      const all = summary.groups.all[row.arm];
      assert.equal(all.count, all.successes + 1);
      assert.equal(all.calls, result.groups.all[row.arm].calls);
    }
    const copy = structuredClone(data);
    copy.oracle[0].events.splice(1, 0, { action:'wrong' });
    assert(!summarize(manifest, copy).passed);
    assert.throws(() => summarize({...manifest, limits:{...limits, max_steps:13}}, data));
  }
  console.log(report(result));
}
