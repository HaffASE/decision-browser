#!/usr/bin/env node
'use strict';

const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');
const readline = require('node:readline');
const { spawn } = require('node:child_process');

const [binary, output, revision, suppliedUrl, suppliedTitle, suppliedText] = process.argv.slice(2);
assert([5, 7, 8].includes(process.argv.length) && binary && output && /^[a-f0-9]{40}$/.test(revision || ''),
  'Expected NATIVE OUTPUT_DIRECTORY SOURCE_REVISION [URL EXPECTED_TITLE [EXPECTED_TEXT]]');
if (suppliedUrl) {
  assert(['http:', 'https:'].includes(new URL(suppliedUrl).protocol), 'Expected an HTTP(S) URL');
  assert(suppliedTitle && suppliedText !== '', 'Expected title and any supplied text must be nonempty');
}
fs.mkdirSync(output, { recursive: true, mode: 0o700 });
assert(!fs.existsSync(path.join(output, 'report.json')), 'Use a fresh output directory');
const hash = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
const transcript = fs.createWriteStream(path.join(output, 'mcp.jsonl'), { flags: 'wx', mode: 0o600 });
const report = {
  status: 'failed',
  source_revision_supplied: revision,
  binary_sha256: hash(fs.readFileSync(binary)),
  entrypoint_sha256: hash(fs.readFileSync(path.join(__dirname, 'start-glama'))),
  verification_script_sha256: hash(fs.readFileSync(__filename)),
  platform: `${process.platform}-${process.arch}`,
  node_version: process.version,
  started_at: new Date().toISOString(),
  scope: suppliedUrl ? 'supplied HTTP page' : 'owned loopback fixture',
  mcp_processes: [],
};
const clients = [];
let fixture;

function client(admission) {
  const pending = new Map();
  let sequence = 0;
  const child = spawn(binary, ['serve', '--admission', admission], {
    env: {
      ...process.env,
      DECISION_BROWSER_PROVIDER: 'local',
      DECISION_BROWSER_CONFIG_FILE: path.join(output, 'absent-provider-profile.json'),
    },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  const closed = new Promise(resolve => child.on('close', (code, signal) => {
    const result = { admission, exit_code: code, signal };
    report.mcp_processes.push(result);
    resolve(result);
  }));
  clients.push({ child, closed });
  child.stderr.on('data', bytes => fs.appendFileSync(path.join(output, `${admission}.stderr`), bytes, { mode: 0o600 }));
  function rejectAll(error) {
    for (const request of pending.values()) {
      clearTimeout(request.timer);
      request.reject(error);
    }
    pending.clear();
  }
  child.on('error', rejectAll);
  child.stdin.on('error', rejectAll);
  child.on('exit', (code, signal) => rejectAll(new Error(`MCP process exited with code ${code}, signal ${signal}`)));
  readline.createInterface({ input: child.stdout }).on('line', line => {
    try {
      const message = JSON.parse(line);
      transcript.write(JSON.stringify({ admission, direction: 'response', message }) + '\n');
      if (message.method) {
        throw new Error(`Unexpected server request ${message.method}; human admission is outside this smoke`);
      }
      assert.equal(message.jsonrpc, '2.0', 'Invalid MCP JSON-RPC version');
      assert(Object.hasOwn(message, 'result') !== Object.hasOwn(message, 'error'), 'Expected one MCP result or error');
      const request = pending.get(message.id);
      if (!request) return;
      pending.delete(message.id);
      clearTimeout(request.timer);
      if (message.error) request.reject(new Error(JSON.stringify(message.error)));
      else request.resolve(message.result);
    } catch (error) {
      rejectAll(error);
    }
  });
  function send(message) {
    transcript.write(JSON.stringify({ admission, direction: 'request', message }) + '\n');
    child.stdin.write(JSON.stringify(message) + '\n');
  }
  function rpc(method, params) {
    return new Promise((resolve, reject) => {
      const id = ++sequence;
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`MCP timeout for ${method}`));
      }, 15000);
      pending.set(id, { resolve, reject, timer });
      send({ jsonrpc: '2.0', id, method, params });
    });
  }
  return {
    async initialize() {
      const result = await rpc('initialize', {
        protocolVersion: '2025-11-25', capabilities: {},
        clientInfo: { name: 'glama-smoke', version: '1' },
      });
      send({ jsonrpc: '2.0', method: 'notifications/initialized' });
      return result;
    },
    rpc,
    async tool(name, args) {
      const result = await rpc('tools/call', { name, arguments: args });
      assertObject(result, 'MCP tool result');
      assert(result.isError === undefined || result.isError === false, JSON.stringify(result));
      assert(Array.isArray(result.content) && result.content.length > 0, 'Missing MCP content');
      assert(result.content.every(item => item?.type === 'text' && typeof item.text === 'string'), 'Expected MCP text content');
      assertObject(result.structuredContent, 'structuredContent');
      return result.structuredContent;
    },
    close() { child.stdin.end(); },
  };
}

// Validate the consumed TaskSnapshot/ArtifactBody fields from generated-tools.json.
// Keep the deployed smoke self-contained (the launcher does not ship the contracts directory).
function assertObject(value, label) {
  assert(value !== null && typeof value === 'object' && !Array.isArray(value), `Expected ${label} object`);
}

function taskResult(snapshot) {
  assertObject(snapshot, 'TaskSnapshot');
  assert(Object.hasOwn(snapshot, 'pending_proposal'), 'Missing pending_proposal');
  assert.equal(snapshot.pending_proposal, null, 'Unexpected pending admission in extraction smoke');
  const { result } = snapshot;
  assertObject(result, 'TaskResult');
  assert(typeof result.run_id === 'string' && result.run_id.length > 0, 'Expected nonempty run_id');
  assert(['queued', 'running', 'verified'].includes(result.terminal), 'Unexpected task terminal');
  assertObject(result.usage, 'usage');
  for (const key of ['calls', 'input_bytes', 'output_bytes', 'steps', 'stored_bytes']) {
    assert(Number.isSafeInteger(result.usage[key]) && result.usage[key] >= 0, `Invalid usage.${key}`);
  }
  assertObject(result.timings, 'timings');
  assert(Object.values(result.timings).every(value => typeof value === 'number' && Number.isFinite(value)), 'Invalid timings');
  assert(Array.isArray(result.artifact_ids) && result.artifact_ids.every(id => typeof id === 'string' && id.length > 0), 'Invalid artifact_ids');
  return result;
}

async function run() {
  const startup = path.join(output, 'startup.log');
  report.startup = { status: 'not_run' };
  if (fs.existsSync(startup)) {
    const log = fs.readFileSync(startup, 'utf8');
    assert(log.includes('CHROMIUM_WARMUP status=complete'), 'Missing successful Chromium warm-up');
    const probe = log.split('\n').filter(line => line.startsWith('{')).map(line => JSON.parse(line))
      .find(value => value.status === 'verified');
    assert(probe, 'Missing successful native page-and-click probe');
    report.startup = { status: 'verified', probe };
  }
  const standard = client('standard_form');
  const initialized = await standard.initialize();
  report.server = initialized.serverInfo;
  const definitions = await standard.rpc('tools/list', {});
  report.tools = definitions.tools.map(tool => tool.name).sort();
  assert.deepEqual(report.tools, ['browser_run', 'cancel_task', 'capabilities', 'get_task', 'present_admission', 'read_artifact', 'start_task']);
  const standardCapabilities = await standard.tool('capabilities', {});
  assert.equal(standardCapabilities.admission_mode, 'standard_form');
  report.production_admission = standardCapabilities.admission_mode;
  report.human_form = 'not_exercised';
  standard.close();

  const expectedTitle = suppliedTitle || 'Decision Browser hosted smoke';
  const content = 'Owned fixture evidence. '.repeat(600);
  let url = suppliedUrl;
  if (!url) {
    const html = `<!doctype html><title>${expectedTitle}</title><main><p>${content}</p></main>`;
    fixture = http.createServer((request, response) => {
      response.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
      response.end(html);
    });
    await new Promise((resolve, reject) => {
      fixture.once('error', reject);
      fixture.listen(0, '127.0.0.1', resolve);
    });
    url = `http://127.0.0.1:${fixture.address().port}/`;
  }
  const scoped = client('task_scope');
  assert.deepEqual((await scoped.initialize()).serverInfo, report.server);
  assert.equal((await scoped.tool('capabilities', {})).admission_mode, 'task_scope');
  let result = taskResult(await scoped.tool('start_task', {
    request: {
      start_url: url, goal: 'Read this page and independently verify its title.',
      mode: 'isolated', values: {}, visual: false,
      extract: { mode: 'main', max_bytes: 64000 },
      checks: [{ kind: 'text', target: 'title', expected: expectedTitle }],
      privacy: { blocked_literals: [], send_images: false },
      limits: { max_seconds: 40, max_steps: 3, max_provider_calls: 1, max_stored_bytes: 64000 },
    },
  }));
  const runId = result.run_id;
  const deadline = Date.now() + 45000;
  while (['queued', 'running'].includes(result.terminal) && Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 100));
    result = taskResult(await scoped.tool('get_task', { run_id: runId }));
    assert.equal(result.run_id, runId, 'Task run_id changed while polling');
  }
  report.task = result;
  assert.equal(result.terminal, 'verified');
  assert.equal(result.functional, 'verified');
  assert.equal(result.usage.calls, 0);
  assert.equal(result.artifact_ids.length, 1);
  const artifactId = result.artifact_ids[0];
  let offset = 0;
  let metadata;
  const chunks = [];
  do {
    const chunk = await scoped.tool('read_artifact', {
      run_id: runId, artifact_id: artifactId,
      channel: 'structured', offset, limit: 1024,
    });
    assert.equal(chunk.id, artifactId, 'Artifact chunk id changed');
    assert.equal(chunk.format, 'decision-browser-artifact-range-v1');
    assert.equal(typeof chunk.media_type, 'string');
    assert.equal(typeof chunk.content, 'string');
    assert.equal(typeof chunk.eof, 'boolean', 'Expected boolean eof');
    for (const key of ['offset', 'total_bytes']) {
      assert(Number.isSafeInteger(chunk[key]) && chunk[key] >= 0, `Invalid chunk ${key}`);
    }
    assert(chunk.next_offset === null || (Number.isSafeInteger(chunk.next_offset) && chunk.next_offset >= 0), 'Invalid next_offset');
    for (const key of ['sha256', 'chunk_sha256']) {
      assert(/^[a-f0-9]{64}$/.test(chunk[key]), `Invalid ${key}`);
    }
    const bytes = Buffer.from(chunk.content, 'base64');
    assert.equal(bytes.toString('base64'), chunk.content, 'Invalid base64 content');
    assert(bytes.length <= 1024, 'Artifact chunk exceeded requested limit');
    assert.equal(chunk.offset, offset);
    assert.equal(hash(bytes), chunk.chunk_sha256);
    if (metadata) {
      assert.equal(chunk.sha256, metadata.sha256);
      assert.equal(chunk.total_bytes, metadata.total_bytes);
      assert.equal(chunk.media_type, metadata.media_type);
    }
    metadata = chunk;
    chunks.push(bytes);
    offset += bytes.length;
    assert.equal(chunk.next_offset, chunk.eof ? null : offset);
    assert(bytes.length > 0, 'Empty artifact chunk');
    assert(offset <= 64000, 'Artifact exceeded the request limit');
  } while (!metadata.eof);
  const bytes = Buffer.concat(chunks);
  assert.equal(bytes.length, metadata.total_bytes);
  assert.equal(hash(bytes), metadata.sha256);
  const artifact = JSON.parse(bytes);
  assert.equal(artifact.kind, 'page_extract');
  assert.equal(artifact.version, 1);
  assert.equal(artifact.mode, 'main');
  assert.equal(artifact.url, url);
  assert.equal(artifact.title, expectedTitle);
  assert.equal(typeof artifact.data?.text, 'string');
  if (suppliedText) {
    assert(artifact.data.text.includes(suppliedText), 'Expected page text is absent from extraction');
  }
  if (!suppliedUrl) {
    assert.equal(artifact.source, 'main');
    assert.deepEqual(artifact.data, { text: content.trim() });
    assert(chunks.length > 1, 'Fixture must exercise pagination');
  }
  assert.equal(artifact.truncated, false);
  fs.writeFileSync(path.join(output, 'page_extract.json'), bytes, { flag: 'wx', mode: 0o600 });
  report.artifact = {
    bytes: bytes.length, chunks: chunks.length, sha256: metadata.sha256, title: artifact.title,
    content_verified: !suppliedUrl || Boolean(suppliedText),
    expected_text: suppliedText || null,
  };
  report.status = 'passed';
  scoped.close();
}

const timeout = setTimeout(() => {
  report.error = 'Overall 90-second smoke deadline exceeded';
  finish(1);
}, 90000);
let finished = false;
async function finish(code) {
  if (finished) return;
  finished = true;
  clearTimeout(timeout);
  for (const { child, closed } of clients) {
    child.stdin.end();
    let timer;
    const exit = await Promise.race([
      closed,
      new Promise(resolve => { timer = setTimeout(() => resolve(null), 10000); }),
    ]);
    clearTimeout(timer);
    if (!exit) {
      child.kill('SIGTERM');
      report.cleanup = 'unknown';
      report.status = 'failed';
      code = 1;
    } else if (exit.exit_code !== 0 || exit.signal !== null) {
      report.error ||= `MCP ${exit.admission} exited with code ${exit.exit_code}, signal ${exit.signal}`;
      report.status = 'failed';
      code = 1;
    }
  }
  fixture?.close();
  report.finished_at = new Date().toISOString();
  const startup = path.join(output, 'startup.log');
  if (fs.existsSync(startup)) report.startup_log_sha256 = hash(fs.readFileSync(startup));
  fs.writeFileSync(path.join(output, 'report.json'), JSON.stringify(report, null, 2) + '\n', { flag: 'wx', mode: 0o600 });
  transcript.end(() => {
    console.log(JSON.stringify({ status: report.status, report: path.resolve(output, 'report.json') }));
    process.exit(code);
  });
}
run().then(() => finish(0), error => {
  report.error = error.message;
  finish(1);
});
for (const signal of ['SIGINT', 'SIGTERM']) {
  process.once(signal, () => {
    report.error = `Interrupted by ${signal}`;
    finish(1);
  });
}
