// Loopback-only P1 comparison. The stub acts on the actual choices and public page
// state offered by the binary. Only fixed labels, counters and timings leave memory.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { appendFileSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { parseArgs } from 'node:util';
import { cases, startFixture } from './action-readiness-fixtures.mjs';
import { summarize } from './verify-action-readiness.mjs';

const baseline = '34b1315430dcac6f2e4060bf8ddf06321b2eb8b7';
const options = Object.fromEntries(['manifest','mode','baseline','candidate','revision','pairs','cases','out']
  .map(key => [key, { type: 'string' }]));
const { values: args } = parseArgs({ options });
const binaries = { A: realpathSync(args.baseline), B: realpathSync(args.candidate) };
const chrome = realpathSync(process.env.DECISION_BROWSER_CHROME);
const digest = path => createHash('sha256').update(readFileSync(path)).digest('hex');
const version = file => execFileSync(file, ['--version'], { encoding: 'utf8' }).trim().split('\n')[0];

function freezeManifest() {
  const supplied = args.manifest && JSON.parse(readFileSync(args.manifest, 'utf8'));
  const mode = supplied?.mode ?? args.mode;
  const control = ['aa','pilot','overhead'].includes(mode);
  assert(control || ['ab','smoke'].includes(mode));
  const selected = { aa:['F1','F2-120','G1','N1','C1'], overhead:['F1','G1'] };
  const rounds = { aa:4, pilot:1, overhead:4, ab:20 };
  const manifest = {
    mode,
    cases: mode === 'smoke' ? supplied?.cases ?? args.cases?.split(',') ?? cases : selected[mode] ?? cases,
    pairs: rounds[mode] ?? Number(supplied?.pairs ?? args.pairs ?? 1),
    platform: process.platform, arch: process.arch, node: process.version,
    chrome: version(chrome), rust: version(process.env.RUSTC ?? 'rustc'),
    sha256: {
      A: digest(binaries.A), B: digest(binaries.B), driver: digest(new URL(import.meta.url)),
      fixtures: digest(new URL('./action-readiness-fixtures.mjs', import.meta.url)),
      verifier: digest(new URL('./verify-action-readiness.mjs', import.meta.url)), chrome: digest(chrome),
    },
    limits: { max_provider_calls:8, max_steps:6 },
    source: { A:baseline, B:control ? baseline : supplied?.source.B ?? args.revision },
  };
  assert.match(manifest.source.B, /^[a-f0-9]{40}$/);
  assert(manifest.cases.length && manifest.cases.every(c => cases.includes(c)));
  assert(Number.isSafeInteger(manifest.pairs) && manifest.pairs >= 1 && manifest.pairs <= 100);
  if (control) assert.equal(manifest.sha256.A, manifest.sha256.B);
  if (mode === 'ab') assert.notEqual(manifest.sha256.A, manifest.sha256.B);
  if (supplied) assert.deepEqual(manifest, supplied);
  return manifest;
}

function decide(name, payload) {
  const choices = Object.entries(payload.questions.action.criteria);
  const find = prefix => choices.find(([, label]) => label.startsWith(prefix))?.[0];
  const marker = name === 'N3' ? 'Local choices' : 'Orbital mechanics';
  const useful = name === 'N1' ? !find('Fill ') : payload.state.page.page.text.includes(marker);
  const controls = name === 'F3' ? ['select','Select "Science"'] :
    name.startsWith('C2') ? ['click','Click "Details"'] : ['fill','Fill "Search"'];
  const [choice, key] = (useful ? [['done','DONE']] : [controls, ['wait','Wait '], ['unable','UNABLE']])
    .map(([type, prefix]) => [type, find(prefix)]).find(([, id]) => id);
  const probabilities = Object.fromEntries(choices.map(([id]) => [id, +(id === key)]));
  return { choice, useful, response: {
    model:'nimble-latest', usage:{input_tokens:1,output_tokens:1},
    answers:{action:{type:'choice',choice:key,confidence:1,probabilities}},
  }};
}

async function provider(name, fixture, log, now) {
  let bad = false;
  const server = createServer(async (req, res) => {
    const requestMs = now();
    // Count even interrupted, malformed and unanswerable requests. Never persist a
    // body, header or request path, and only record a choice when ready to reply.
    const call = {kind:req.url === '/text' ? 'text' : 'decision',choice:'invalid',
      useful:false,requestMs,replyMs:requestMs};
    log.push(call);
    try {
      assert(!req.headers.authorization && req.method === 'POST');
      let data = '';
      req.setEncoding('utf8');
      for await (const chunk of req) {
        data += chunk;
        assert(data.length <= 1_000_000);
      }
      const payload = JSON.parse(data);
      const text = req.url === '/text' && name === 'C1';
      assert(text || req.url === '/v1/systemone');
      if (log.length === 1) await fixture.ready();
      const { choice, useful, response } = text ? {
        choice:'text', useful:false,
        response:{choices:[{finish_reason:'stop',message:{role:'assistant',content:'orbital'}}]},
      } : decide(name, payload);
      // Verify the outcome independently, without changing the stub's decision,
      // extending the measurement of request arrival, or storing page contents.
      if (choice === 'done' && name.startsWith('C2')) {
        if (payload.state.page.page.url !== new URL('/details', fixture.url).href) bad = true;
      }
      if (choice === 'done' && name === 'N1') {
        if (log[0]?.choice !== 'fill' || !await fixture.validateN1()) bad = true;
      }
      const body = JSON.stringify(response);
      res.writeHead(200, {'content-type':'application/json','content-length':Buffer.byteLength(body)});
      Object.assign(call,{choice,useful,replyMs:now()});
      res.end(body);
    } catch {
      bad = true;
      Object.assign(call,{choice:'invalid',useful:false,replyMs:now()});
      if (!res.headersSent) res.writeHead(400);
      res.end();
    }
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return { url:'http://127.0.0.1:' + server.address().port,
    async close() { await new Promise(resolve => server.close(resolve)); return !bad; } };
}

async function runTask(row, dir, endpoint, page, now) {
  const name = row.case;
  const text = name === 'C1';
  const link = name.startsWith('C2');
  const select = name === 'F3';
  const env = {
    TMPDIR:dir, DECISION_BROWSER_CHROME:chrome,
    DECISION_BROWSER_PROVIDER:'local', DECISION_BROWSER_MODEL:'nimble-latest',
    DECISION_BROWSER_ENDPOINT:endpoint + '/v1/systemone',
    ...(text && { DECISION_BROWSER_TEXT_ENDPOINT:endpoint + '/text', DECISION_BROWSER_TEXT_MODEL:'local-text' }),
  };
  const proc = spawn(binaries[row.side], ['serve','--admission','task_scope'], { env, stdio:['pipe','pipe','ignore'] });
  const closed = once(proc,'close');
  const timer = setTimeout(() => proc.kill(), 40_000);
  const stream = createInterface({input:proc.stdout});
  const lines = stream[Symbol.asyncIterator]();
  const send = (method, params, id) => proc.stdin.write(JSON.stringify({jsonrpc:'2.0',id,method,params})+'\n');
  const read = async id => {
    const reply = JSON.parse((await lines.next()).value);
    assert(reply.id === id && reply.result && !reply.result.isError);
    return reply.result;
  };
  try {
    send('initialize',{protocolVersion:'2025-11-25',capabilities:{elicitation:{form:{}}},
      clientInfo:{name:'action-readiness-ab',version:'1'}},0);
    await read(0);
    send('notifications/initialized');
    row.startMs = now();
    const goal = link ? 'Open Details' : select ? 'Choose Science in Category' : 'Enter orbital in Search';
    send('tools/call',{name:'browser_run',arguments:{
      goal,start_url:page,mode:'isolated',checks:[],privacy:{},limits:manifest.limits,
      values:text || link || select ? {} : { Search:'orbital' },
    }},1);
    const { result, pending_proposal } = (await read(1)).structuredContent;
    row.endMs = now();
    row.usage = result.usage.calls;
    row.steps = result.usage.steps;
    if (result.terminal !== 'completed_unverified') {
      // Print only fixed labels after the task. Never copy raw evidence, URLs or errors.
      const flags = [
        'browser:input_may_have_been_dispatched','browser:input_phase=completed',
        'browser:input_phase=before_insert_text','browser:input_phase=before_select',
        'browser:settlement:quiet_window','browser:settlement:guard_command',
        'browser:stage=cdp_ready code=endpoint_timeout',
        'browser:stage=action_dispatch code=dispatch_failed',
        'browser:stage=action_settlement code=ui_settlement_failed',
        'browser:stage=action_settlement code=network_settlement_failed',
        'browser:stage=action_settlement code=network_settlement_timeout',
        'browser:stage=action_settlement code=network_guard_failed',
        'browser:stage=action_observation code=snapshot_failed',
        'browser:stage=action_observation code=network_guard_failed',
      ].filter(label => Array.isArray(result.evidence) && result.evidence.includes(label));
      const terminal = ['failed','outcome_unknown','cancelled'].find(v=>v===result.terminal);
      const reason = ['action_outcome_unknown','execution_failed','budget_limit','cancelled']
        .find(v=>v===result.reason);
      console.error('Failure',row.id,terminal ?? 'other',reason ?? 'other',...flags);
    }
    assert(!pending_proposal && result.terminal === 'completed_unverified');
    if (link) assert.equal(result.last_url, new URL('/details', page).href);
  } finally {
    proc.stdin.end();
    const [exit] = await closed;
    clearTimeout(timer);
    row.closeMs = now();
    assert.equal(exit,0);
  }
}

async function attempt(id, name, round, side) {
  const start = performance.now();
  const now = () => performance.now() - start;
  const dir = mkdtempSync(join(tmpdir(), 'p1-'));
  const observe = manifest.mode !== 'overhead' || side === 'A';
  const row = { id,case:name,round,side,observe,oracle:false,success:false,usage:0,steps:0,
    status:'failed',startMs:0,endMs:0,closeMs:0 };
  const log = [];
  let fixture, stub, complete = false;
  try {
    fixture = await startFixture({id:name,tmpdir:dir,observe,now});
    stub = await provider(name,fixture,log,now);
    await runTask(row,dir,stub.url,fixture.url,now);
    complete = true;
  } catch {
    console.error('Task failed', id, name, side);
  } finally {
    const valid = await stub?.close();
    const evidence = await fixture?.finish();
    if (!row.endMs) row.endMs = now();
    row.closeMs = Math.max(row.endMs,row.closeMs);
    row.oracle = evidence?.oracle ?? false;
    row.success = Boolean(complete && valid && row.oracle && log.at(-1)?.choice === 'done' &&
      log.at(-1).useful && row.usage === log.length);
    if (row.success) row.status = 'ok';
    for (const call of log) record('calls', {id,...call});
    for (const {type,ms} of evidence?.events ?? []) record('events', {id,kind:type,ms});
    record('attempts',row);
    console.log(id,name,side,row.status,row.usage,Math.round(row.endMs-row.startMs));
    rmSync(dir, {recursive:true,force:true});
  }
}

const manifest = freezeManifest();
const journal = { attempts:[], calls:[], events:[] };
const path = file => join(args.out,file);
const write = (file, data) => writeFileSync(path(file),data);
function record(name,row) {
  journal[name].push(row);
  appendFileSync(path(name+'.jsonl'), JSON.stringify(row)+'\n');
}
mkdirSync(args.out);
write('manifest.json', JSON.stringify(manifest,null,2)+'\n');
for (const name of Object.keys(journal)) write(name+'.jsonl','');
let index = 0;
for (let round=1; round<=manifest.pairs; round++) {
  const order = manifest.mode === 'pilot' ? 'A' : round % 2 ? 'AB' : 'BA';
  for (const name of manifest.cases) {
    for (const side of order) await attempt(++index,name,round,side);
  }
}
const summary = summarize(manifest,journal.attempts,journal.calls,journal.events);
write('summary.json', JSON.stringify(summary,null,2)+'\n');
write('report.md', '# Action readiness · '+manifest.mode+' · '+manifest.platform+'\n\n'+
  index+' attempts, '+journal.calls.length+' local requests. '+(summary.passed ? 'PASS' : 'FAIL')+'\n\n'+
  'See [measurements](summary.json) and [manifest](manifest.json).\n');
write('SHA256SUMS', ['manifest.json','attempts.jsonl','calls.jsonl','events.jsonl','summary.json','report.md']
  .map(file => digest(path(file))+'  '+file+'\n').join(''));
if (!summary.passed) process.exitCode = 1;
