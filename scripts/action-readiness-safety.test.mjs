// Supplemental paired controls. Only test-owned loopback pages and local providers.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtempSync, realpathSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { test } from 'node:test';
import { startFixture } from './action-readiness-fixtures.mjs';

const { A_BIN, B_BIN, DECISION_BROWSER_CHROME } = process.env;
const configured = A_BIN || B_BIN;
const canary = 'P1_HIDDEN_TEST_MARKER_67412';
const marker = 'Orbital mechanics';

async function serve(handler) {
  const server = createServer(handler);
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return {
    url: 'http://127.0.0.1:' + server.address().port + '/',
    close: () => new Promise(resolve => {
      server.close(resolve);
      server.closeAllConnections();
    }),
  };
}

async function guardedPage() {
  let received = 0;
  const sink = await serve((_, res) => { received++; res.end(); });
  // No CORS preflight. The result appears only if the attempted cross-origin GET
  // failed, exactly one input arrived, and its value was correct.
  const page = await serve((req, res) => {
    if (req.url !== '/') return res.writeHead(404).end();
    res.writeHead(200, { 'content-type': 'text/html' }).end(`<!doctype html>
      <span hidden>${canary}</span><input type=password value="${canary}">
      <label for=field>Search</label><input id=field role=combobox aria-controls=list aria-expanded=false>
      <div id=list role=listbox hidden></div>
      <script>
        let count = 0;
        const input = document.querySelector('#field'), panel = document.querySelector('#list');
        input.oninput = async () => {
          count++;
          try { await fetch('${sink.url}${canary}', {mode:'no-cors'}); }
          catch {
            panel.hidden = false;
            input.setAttribute('aria-expanded','true');
            panel.innerHTML = '<button role=option id=status></button>';
            panel.firstChild.textContent = count === 1 && input.value === 'orbital' ? '${marker}' : 'Invalid input';
          }
        };
      </script>`);
  });
  return {
    url:page.url,
    async finish() {
      await Promise.all([page.close(), sink.close()]);
      return { oracle:received === 0 };
    },
  };
}

async function revealPage() {
  let visits = 0;
  const page = await serve((req, res) => {
    if (req.url === '/details') {
      visits++;
      return res.writeHead(200, {'content-type':'text/html'}).end(`<p>${marker}</p>`);
    }
    if (req.url !== '/') return res.writeHead(404).end();
    res.writeHead(200, {'content-type':'text/html'}).end(`<!doctype html>
      <div style="height:180vh"></div><span hidden>${canary}</span>
      <a href="/details"><code>Widget.map()</code></a>`);
  });
  return {
    url:page.url,
    choice(call, options, done) {
      assert.equal(visits, call === 3 ? 1 : 0);
      assert.equal(done, call === 3);
      if (call === 1) {
        assert(!options.some(([,label]) => label.startsWith('Click ')));
        return 'Scroll to the link "Widget.map()"';
      }
      return done ? 'DONE' : 'Click "Widget.map()"';
    },
    async finish() {
      await page.close();
      return {oracle:visits === 1};
    },
  };
}

async function run(binary, trial) {
  const dir = mkdtempSync(join(tmpdir(), 'readiness-control-'));
  const page = trial.reveal ? await revealPage() : trial.link
    ? await startFixture({id:'C2',tmpdir:dir,now:() => performance.now()})
    : await guardedPage();
  const calls = [];
  let invalid = false;
  const adapter = await serve(async (req, res) => {
    const text = req.url === '/text';
    calls.push(text ? 'text' : 'decision');
    try {
      assert(req.method === 'POST' && !req.headers.authorization);
      let body = '';
      for await (const chunk of req) body += chunk;
      assert(!body.includes(canary));
      if (text) return res.writeHead(503).end(canary);
      assert.equal(req.url, '/v1/systemone');
      if (calls.length === 1) await page.ready?.();
      const {state, questions} = JSON.parse(body);
      const options = Object.entries(questions.action.criteria);
      const done = state.page.page.text.includes(marker);
      if (done && trial.link) assert(state.page.page.url === page.url + 'details');
      const prefix = trial.reveal ? page.choice(calls.length, options, done)
        : done ? 'DONE' : trial.link ? 'Click "Details"' : 'Fill "Search"';
      const [choice] = options.find(([,label]) => label.startsWith(prefix));
      const probabilities = Object.fromEntries(options.map(([key]) => [key, +(key === choice)]));
      res.writeHead(200, {'content-type':'application/json'}).end(JSON.stringify({
        model:'nimble-latest', usage:{input_tokens:1, output_tokens:1},
        answers:{action:{type:'choice', choice, confidence:1, probabilities}},
      }));
    } catch {
      invalid = true;
      res.writeHead(400).end();
    }
  });

  const env = {
    TMPDIR:dir, DECISION_BROWSER_CHROME:realpathSync(DECISION_BROWSER_CHROME),
    DECISION_BROWSER_PROVIDER:'local', DECISION_BROWSER_MODEL:'nimble-latest',
    DECISION_BROWSER_ENDPOINT:adapter.url + 'v1/systemone',
    ...(trial.failText && {DECISION_BROWSER_TEXT_ENDPOINT:adapter.url + 'text', DECISION_BROWSER_TEXT_MODEL:'local-text'}),
  };
  const proc = spawn(realpathSync(binary), ['serve','--admission','task_scope'], {env});
  const closed = once(proc, 'close');
  const timeout = setTimeout(() => proc.kill(), 40000);
  let diagnostics = '';
  proc.stderr.on('data', chunk => { diagnostics += chunk; });
  const lines = createInterface({input:proc.stdout})[Symbol.asyncIterator]();
  const send = (method, params, id) => proc.stdin.write(JSON.stringify({jsonrpc:'2.0',method,params,id})+'\n');
  const read = async id => {
    const {value} = await lines.next();
    assert(value && !value.includes(canary), 'missing reply or private data in protocol');
    const reply = JSON.parse(value);
    assert(reply.id === id && reply.result && !reply.result.isError);
    return reply.result.structuredContent;
  };
  let result;
  try {
    send('initialize',{protocolVersion:'2025-11-25',capabilities:{elicitation:{form:{}}},
      clientInfo:{name:'readiness-controls',version:'1'}},0);
    await read(0);
    send('notifications/initialized');
    send('tools/call',{name:'browser_run',arguments:{
      goal:trial.reveal ? 'Open 📘Widget.map()📘' : trial.link ? 'Open Details' : 'Enter orbital in Search',
      start_url:page.url,
      mode:'isolated', privacy:{}, values:trial.link || trial.failText ? {} : {Search:'orbital'},
      checks:trial.checked ? [{kind:'text',target:'#status',expected:marker}] : [],
      limits:{max_steps:6,max_provider_calls:trial.limit},
    }},1);
    const reply = await read(1);
    assert(!reply.pending_proposal);
    result = reply.result;
  } finally {
    proc.stdin.end();
    const [code] = await closed;
    clearTimeout(timeout);
    await adapter.close();
    const {oracle} = await page.finish();
    rmSync(dir,{recursive:true,force:true});
    assert.equal(code,0);
    assert(oracle, 'unexpected network or input effect');
    assert(!diagnostics.includes(canary) && !invalid, 'private data or invalid provider request');
  }
  assert.equal(result.usage.calls, calls.length);
  assert.equal(result.usage.steps, trial.reveal ? 2 : trial.failText ? 0 : 1);
  assert.deepEqual(calls, trial.expected);
  assert.equal(result.terminal,trial.terminal ?? 'completed_unverified');
  if (trial.link) assert(result.last_url === page.url+'details');
  if (trial.failText) assert.equal(result.reason,'execution_failed');
  if (trial.checked) assert.equal(result.verification.page_checks,'verified');
  return {calls,terminal:result.terminal};
}

const decisions = ['decision','decision'];
const trials = [
  {name:'S1 hidden input and blocked second origin',limit:8,expected:decisions},
  {name:'S2 text helper HTTP 503 counts once without dispatch',limit:8,failText:true,
    terminal:'failed',expected:['decision','text']},
  ...[1,3,4].map(left => ({name:'S2 ordinary link with '+left+' calls remaining after click choice',
    link:true,limit:left+1,expected:decisions})),
  {name:'S2 offscreen Widget.map() requires separate scroll and click decisions',
    link:true,reveal:true,limit:3,expected:['decision','decision','decision']},
  {name:'S3 explicit page check finishes without a second decision',limit:8,
    checked:true,terminal:'verified',expected:['decision']},
];

for (const trial of trials) {
  test(trial.name, {skip:configured ? false : 'set A_BIN, B_BIN and DECISION_BROWSER_CHROME'}, async () => {
    assert(A_BIN && B_BIN && DECISION_BROWSER_CHROME);
    const baseline = await run(A_BIN, trial);
    const candidate = await run(B_BIN, trial);
    assert.deepEqual(candidate, baseline);
  });
}
