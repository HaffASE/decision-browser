#!/usr/bin/env node
'use strict';

const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const crypto = require('node:crypto');

if (process.argv[2] === 'serve') {
  const admission = process.argv[4];
  const fault = process.env.GLAMA_SMOKE_TEST_FAULT;
  let bytes;
  const hash = value => crypto.createHash('sha256').update(value).digest('hex');
  const reply = (id, result) => process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id, result }) + '\n');
  require('node:readline').createInterface({ input: process.stdin }).on('line', line => {
    const message = JSON.parse(line);
    if (!Object.hasOwn(message, 'id')) return;
    if (message.method === 'initialize') {
      reply(message.id, { serverInfo: { name: 'decision-browser', version: '0.4.0' } });
      return;
    }
    if (message.method === 'tools/list') {
      reply(message.id, { tools: ['capabilities', 'start_task', 'get_task', 'present_admission', 'read_artifact', 'cancel_task'].map(name => ({ name })) });
      return;
    }
    const { name, arguments: args } = message.params;
    let result;
    if (name === 'capabilities') result = { admission_mode: admission };
    if (name === 'start_task') {
      const artifact = {
        kind: fault === 'kind' ? 'other' : 'page_extract', version: 1,
        mode: fault === 'mode' ? 'links' : 'main', source: 'main',
        title: args.request.checks[0].expected, url: args.request.start_url,
        data: { text: `${fault === 'text' ? 'False' : 'Owned'} fixture evidence. ${'Owned fixture evidence. '.repeat(599)}`.trim() },
        truncated: false,
      };
      bytes = Buffer.from(JSON.stringify(artifact));
      result = { result: { run_id: 'run', terminal: 'verified', functional: 'verified', usage: { calls: 0 }, artifact_ids: ['artifact'] } };
    }
    if (name === 'read_artifact') {
      const chunk = bytes.subarray(args.offset, args.offset + args.limit);
      const end = args.offset + chunk.length;
      result = { content: chunk.toString('base64'), offset: args.offset, next_offset: end === bytes.length ? null : end,
        eof: end === bytes.length, total_bytes: bytes.length, sha256: hash(bytes), chunk_sha256: hash(chunk) };
    }
    reply(message.id, { structuredContent: result });
  }).on('close', () => {
    if (admission === 'standard_form' && fault === 'signal') process.kill(process.pid, 'SIGTERM');
    else process.exit(admission === 'standard_form' && fault === 'exit' ? 7 : 0);
  });
} else {
  const assert = require('node:assert/strict');
  const { spawnSync } = require('node:child_process');
  const test = require('node:test');
  for (const fault of ['none', 'exit', 'signal', 'text', 'kind', 'mode']) {
    test(`smoke ${fault === 'none' ? 'accepts the expected artifact and exits' : `rejects ${fault}`}`, () => {
      const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'glama-smoke-test-'));
      try {
        const binary = path.join(directory, 'fake-server');
        fs.copyFileSync(__filename, binary);
        fs.chmodSync(binary, 0o700);
        const output = path.join(directory, 'evidence');
        const run = spawnSync(process.execPath, [path.join(__dirname, 'smoke.cjs'), binary, output, 'a'.repeat(40)], {
          env: { ...process.env, GLAMA_SMOKE_TEST_FAULT: fault }, encoding: 'utf8', timeout: 20000,
        });
        assert.equal(run.error, undefined);
        const report = JSON.parse(fs.readFileSync(path.join(output, 'report.json')));
        assert.equal(run.status, fault === 'none' ? 0 : 1, report.error || run.stderr);
        assert.equal(report.status, fault === 'none' ? 'passed' : 'failed');
        if (fault === 'none') assert.equal(report.artifact.content_verified, true);
        if (fault === 'exit') assert.equal(report.mcp_processes.find(p => p.admission === 'standard_form').exit_code, 7);
        if (fault === 'signal') assert.equal(report.mcp_processes.find(p => p.admission === 'standard_form').signal, 'SIGTERM');
        if (['text', 'kind', 'mode'].includes(fault)) {
          assert.equal(report.artifact, undefined);
          assert.equal(fs.existsSync(path.join(output, 'page_extract.json')), false);
          assert.match(report.error, new RegExp({ text: 'False fixture evidence', kind: 'other', mode: 'links' }[fault]));
        }
      } finally {
        fs.rmSync(directory, { recursive: true, force: true });
      }
    });
  }
}
