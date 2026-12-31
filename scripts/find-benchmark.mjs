// Loopback-only A/B/C exercise. No caller environment or credentials reach the MCP process.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { loadavg, tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as sleep } from 'node:timers/promises';
import { parseArgs } from 'node:util';
import { cases, decide, digest, limits, scenario, schedule } from './find-fixtures.mjs';
import { builtBinary, files, report, root, source, summarize, tools, variants } from './find-verify.mjs';

const options = Object.fromEntries(['mode','manifest','binary','out','seed','cases','rounds','variant'].map(key => [key, { type:'string' }]));
const { values:args } = parseArgs({ options });
assert(args.mode === 'fixture' && args.out, 'Use --mode fixture --out NEW_DIRECTORY');
const provenance = source();
if (!args.binary) {
  const output = execFileSync('cargo', ['build', '--locked', '--features', 'find-benchmark', '--bin', 'decision-browser',
    '--target-dir', 'target', '--message-format=json-render-diagnostics'],
  {cwd:root, encoding:'utf8', stdio:['ignore', 'pipe', 'inherit'], maxBuffer:16 * 1024 * 1024});
  const artifact = output.trim().split('\n').map(JSON.parse).find(entry =>
    entry.reason === 'compiler-artifact' && entry.target.name === 'decision-browser' && entry.executable);
  assert(artifact && realpathSync(artifact.executable) === realpathSync(builtBinary), 'unexpected Cargo executable');
  assert.deepEqual(source(), provenance, 'source changed during build');
}
const binary = realpathSync(args.binary ?? builtBinary);
if (args.binary || provenance.dirty) console.warn('Diagnostic run. Qualification requires a clean Cargo build.');
const chrome = realpathSync(process.env.DECISION_BROWSER_CHROME);
const path = name => join(args.out, name);
const write = (name, text) => writeFileSync(path(name), text);
const prior = args.manifest && JSON.parse(readFileSync(args.manifest, 'utf8'));
const variant = args.variant ?? prior?.variant ?? 'wait';
assert(variants.includes(variant), 'invalid experiment variant');
const manifest = {
  variant,
  mode:args.mode, model:'loopback-script', limits, tools:tools(),
  chrome:execFileSync(chrome, ['--version'], {encoding:'utf8'}).trim(),
  chrome_sha256:digest(readFileSync(chrome)), binary_sha256:digest(readFileSync(binary)),
  platform:process.platform, arch:process.arch, node:process.version,
  ...provenance, build:args.binary ? 'external' : 'cargo',
  seed:Number(args.seed ?? prior?.seed ?? 20261227), rounds:Number(args.rounds ?? prior?.rounds ?? 1),
  selected:args.cases === 'all' ? cases : args.cases?.split(',') ?? prior?.selected ?? ['delivery-0'],
};
manifest.schedule = schedule(manifest);
if (prior) assert.deepEqual(manifest, prior);
mkdirSync(args.out);
write('manifest.json', JSON.stringify(manifest, null, 2) + '\n');
const journal = { attempts:[], calls:[], oracle:[] };
for (const name in journal) write(name + '.jsonl', '');
function record(name, row) {
  appendFileSync(path(name + '.jsonl'), JSON.stringify(row) + '\n');
  journal[name].push(row);
}

async function serve(kind, handler) {
  const server = createServer(async (req, res) => {
    try {
      let body = '';
      req.setEncoding('utf8');
      for await (const part of req) {
        body += part;
        assert(body.length <= limits.max_input_bytes);
      }
      const [type, data] = handler(req, body);
      res.writeHead(200, { 'content-type':type, 'cache-control':'no-store' });
      res.end(data);
    } catch {
      trial.invalid = true;
      trial.error ??= kind + '_request';
      res.writeHead(400).end();
    }
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return server;
}

let trial;
const page = await serve('page', (req, body) => {
  if (req.method === 'GET' && req.url === '/') {
    trial.visits++;
    return ['text/html', trial.fixture.html];
  }
  if (req.method === 'GET' && req.url === '/favicon.ico') return ['image/x-icon', ''];
  assert(req.method === 'POST' && req.url === '/event');
  const [action, height, y] = JSON.parse(body);
  assert(['open', 'close', ...trial.fixture.options].includes(action));
  assert(Number.isInteger(height) && height > 0 && Number.isFinite(y));
  trial.events.push({action, height, y});
  return ['text/plain', action === trial.fixture.expected ? 'accepted' : 'pending'];
});

const provider = await serve('provider', (req, body) => {
  assert(!req.headers.authorization && req.method === 'POST' && req.url === '/v1/systemone');
  const payload = JSON.parse(body);
  const { action, response } = decide(payload);
  const { page, find } = payload.state.page;
  const { label, value } = trial.fixture;
  const contains = text => text.replace(/[:|\s]+/g, ' ').split(label + ' ').slice(1)
    .some(rest => rest.split(' ')[0] === value);
  const visible = contains(page.text);
  const matched = find?.matches.some(hit => contains(hit.text));
  if (find) assert(find.matches.every(hit => Object.keys(hit).sort().join() === 'kind,text'));
  const data = JSON.stringify(response);
  trial.observed.push({ action, input:Buffer.byteLength(body), output:Buffer.byteLength(data),
    fact:visible ? matched ? 'both' : 'viewport' : matched ? 'find' : 'none',
    scope:find?.scope ?? null, coverage:find?.coverage ?? null, hits:find?.matches.length ?? 0,
    truncated:find?.truncated ?? false, initial:trial.observed.length ? null : digest(body) });
  return ['application/json', data];
});

const url = server => 'http://127.0.0.1:' + server.address().port;
async function run(row, dir, log) {
  const { goal, find, label, value } = trial.fixture;
  const env = { TMPDIR:dir, DECISION_BROWSER_CHROME:chrome, DECISION_BROWSER_PROVIDER:'local',
    DECISION_BROWSER_MODEL:'nimble-latest', DECISION_BROWSER_ENDPOINT:url(provider) + '/v1/systemone',
    DECISION_BROWSER_FIND_VARIANT:variant, DECISION_BROWSER_FIND_LOG:log, DECISION_BROWSER_FIND_ARM:row.arm,
    DECISION_BROWSER_FIND_FACT:JSON.stringify([label, value]) };
  const start = performance.now();
  const proc = spawn(binary, ['serve','--admission','task_scope'], {env, stdio:['pipe','pipe','ignore']});
  const closed = once(proc, 'close');
  const timer = setTimeout(() => {
    trial.error = 'harness_timeout';
    proc.kill();
  }, (limits.max_seconds + 15) * 1000);
  const lines = createInterface({input:proc.stdout})[Symbol.asyncIterator]();
  let id = 0;
  async function rpc(method, params) {
    trial.stage = params.name ?? 'initialize';
    proc.stdin.write(JSON.stringify({jsonrpc:'2.0', method, params, id:++id}) + '\n');
    const reply = JSON.parse((await lines.next()).value);
    assert(reply.id === id && reply.result && !reply.result.isError);
    return reply.result.structuredContent;
  }
  try {
    await rpc('initialize', {protocolVersion:'2025-11-25',capabilities:{},clientInfo:{name:'find-test',version:'1'}});
    proc.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n');
    const before = performance.now();
    row.startup_ms = before - start;
    let {result} = await rpc('tools/call', {name:'browser_run', arguments:{
      start_url:url(page) + '/', goal, ...(row.arm === 'A' ? {} : {find}), limits,
      checks:[{kind:'text',target:'#status',expected:'accepted'}],
    }});
    while (['running','queued'].includes(result.terminal)) {
      await sleep(100);
      ({result} = await rpc('tools/call', {name:'get_task',arguments:{run_id:result.run_id}}));
    }
    row.task_ms = performance.now() - before;
    row.mcp_calls = id - 1;
    row.usage = result.usage;
    row.terminal = result.terminal;
    row.functional = result.functional;
    row.reobservations = result.evidence.filter(e => e === 'recovery:observe_and_repropose').length;
    row.reason = result.reason;
    if (row.terminal !== 'verified') {
      const diagnostic = result.evidence.find(entry =>
        /^(?:browser:stage=[a-z_]{1,48} code=[a-z_]{1,64}|budget:exhausted=[a-z_+]{1,48})$/.test(entry));
      row.diagnostic = diagnostic ?? 'unclassified';
    }
    trial.stage = 'shutdown';
  } finally {
    proc.stdin.end();
    const [exit] = await closed;
    clearTimeout(timer);
    assert.equal(exit, 0);
  }
}

async function attempt(spec) {
  assert.equal(digest(readFileSync(binary)), manifest.binary_sha256, 'binary changed during run');
  const dir = mkdtempSync(join(tmpdir(), 'find-'));
  const log = resolve(dir, 'transport.jsonl');
  trial = { fixture:scenario(spec, manifest.seed), events:[], observed:[], visits:0, invalid:false };
  const row = { ...spec, load:loadavg()[0], terminal:'harness_error', usage:null };
  try {
    await run(row, dir, log);
  } catch {
    trial.invalid = true;
    trial.error ??= 'harness_' + (trial.stage ?? 'spawn');
  } finally {
    if (trial.error) row.diagnostic = trial.error;
    const events = existsSync(log) ? readFileSync(log, 'utf8').trim().split('\n').filter(Boolean).map(JSON.parse) : [];
    for (let i = 0; i < Math.max(events.length / 2, trial.observed.length); i++) {
      record('calls', {id:row.id, start:events[2*i] ?? null, end:events[2*i+1] ?? null,
        received:trial.observed[i] ?? null});
    }
    record('oracle', {id:row.id, events:trial.events, expected:trial.fixture.expected,
      visits:trial.visits, invalid:trial.invalid});
    record('attempts', row);
    console.log(row.id, row.name, row.arm, row.terminal, row.reason ?? '', row.diagnostic ?? '', trial.observed.length);
    rmSync(dir, {recursive:true, force:true});
  }
}

try {
  for (const spec of manifest.schedule) await attempt(spec);
} finally {
  provider.close();
  page.close();
}
const summary = summarize(manifest, journal);
write('summary.json', JSON.stringify(summary, null, 2) + '\n');
write('report.md', report(summary));
write('SHA256SUMS', files.map(name => digest(readFileSync(path(name))) + '  ' + name + '\n').join(''));
if (!summary.passed) process.exitCode = 1;
