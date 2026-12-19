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
  let polls = 0;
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
      reply(message.id, { tools: ['browser_run', 'capabilities', 'start_task', 'get_task', 'present_admission', 'read_artifact', 'cancel_task'].map(name => ({ name })) });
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
      result = snapshot(fault === 'immediate' ? 'verified' : 'running');
      if (fault === 'empty_run_id') result.result.run_id = '';
      if (fault === 'missing_run_id') delete result.result.run_id;
      if (fault === 'numeric_run_id') result.result.run_id = 42;
      if (fault === 'missing_pending') delete result.pending_proposal;
    }
    if (name === 'get_task') {
      if (args.run_id !== 'run') throw new Error('Poll must retain initial run_id');
      polls++;
      result = snapshot(polls < 2 ? 'running' : 'verified');
      if ((fault === 'swapped_running_run' && polls === 1) || (fault === 'swapped_final_run' && polls === 2)) result.result.run_id = 'other-run';
      if (fault === 'empty_poll_run') result.result.run_id = '';
      if (fault === 'artifact_ids_string' && polls === 2) result.result.artifact_ids = 'x';
      if (fault === 'usage_string') result.result.usage.calls = '0';
      if (fault === 'missing_timings') delete result.result.timings;
    }
    if (name === 'read_artifact') {
      if (args.run_id !== 'run' || args.artifact_id !== 'artifact') throw new Error('Artifact read must retain exact IDs');
      const chunk = bytes.subarray(args.offset, args.offset + args.limit);
      const end = args.offset + chunk.length;
      result = { id: 'artifact', media_type: 'application/json', format: 'decision-browser-artifact-range-v1', content: chunk.toString('base64'), offset: args.offset, next_offset: end === bytes.length ? null : end,
        eof: end === bytes.length, total_bytes: bytes.length, sha256: hash(bytes), chunk_sha256: hash(chunk) };
      if ((fault === 'swapped_first_chunk' && args.offset === 0) || (fault === 'swapped_later_chunk' && args.offset > 0)) result.id = 'other-artifact';
      if (fault === 'missing_chunk_id') delete result.id;
      if (fault === 'chunk_format') result.format = 'legacy';
      if (fault === 'chunk_eof') result.eof = 'false';
      if (fault === 'chunk_total') result.total_bytes = String(result.total_bytes);
      if (fault === 'chunk_offset') result.offset = String(result.offset);
      if (fault === 'chunk_next') result.next_offset = String(result.next_offset);
      if (fault === 'chunk_base64') result.content += '!';
    }
    const metadata = { ...result };
    if (name === 'read_artifact') delete metadata.content;
    const wire = { content: [{ type: 'text', text: JSON.stringify(metadata) }], structuredContent: result };
    if (fault === 'missing_content') delete wire.content;
    if (fault === 'invalid_content') wire.content = [{ type: 'text', text: 3 }];
    if (fault === 'invalid_is_error') wire.isError = 0;
    reply(message.id, wire);
  }).on('close', () => {
    if (admission === 'standard_form' && fault === 'signal') process.kill(process.pid, 'SIGTERM');
    else process.exit(admission === 'standard_form' && fault === 'exit' ? 7 : 0);
  });
  function snapshot(terminal) {
    return { result: { run_id: 'run', terminal, functional: terminal === 'verified' ? 'verified' : 'not_run',
      usage: { calls: 0, input_bytes: 0, output_bytes: 0, steps: 0, stored_bytes: 0 }, timings: {},
      artifact_ids: terminal === 'verified' ? ['artifact'] : [] }, pending_proposal: null };
  }
} else {
  const assert = require('node:assert/strict');
  const { spawnSync } = require('node:child_process');
  const test = require('node:test');
  const failures = {
    text: 'False fixture evidence', kind: 'other', mode: 'links',
    empty_run_id: 'nonempty run_id', missing_run_id: 'nonempty run_id', numeric_run_id: 'nonempty run_id',
    missing_pending: 'Missing pending_proposal', empty_poll_run: 'nonempty run_id',
    swapped_running_run: 'run_id changed', swapped_final_run: 'run_id changed',
    swapped_first_chunk: 'chunk id changed', swapped_later_chunk: 'chunk id changed', missing_chunk_id: 'chunk id changed',
    artifact_ids_string: 'Invalid artifact_ids', usage_string: 'Invalid usage.calls', missing_timings: 'Expected timings object',
    chunk_format: 'decision-browser-artifact-range-v1', chunk_eof: 'boolean eof', chunk_total: 'Invalid chunk total_bytes',
    chunk_offset: 'Invalid chunk offset', chunk_next: 'Invalid next_offset', chunk_base64: 'Invalid base64 content',
    missing_content: 'Missing MCP content', invalid_content: 'Expected MCP text content', invalid_is_error: 'isError',
  };
  for (const fault of ['none', 'immediate', 'exit', 'signal', ...Object.keys(failures)]) {
    const valid = ['none', 'immediate'].includes(fault);
    test(`smoke ${valid ? `accepts the expected artifact (${fault}) and exits` : `rejects ${fault}`}`, () => {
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
        assert.equal(run.status, valid ? 0 : 1, report.error || run.stderr);
        assert.equal(report.status, valid ? 'passed' : 'failed');
        const transcript = fs.readFileSync(path.join(output, 'mcp.jsonl'), 'utf8').trim().split('\n').map(JSON.parse);
        const calls = transcript.filter(entry => entry.direction === 'request' && entry.message.method === 'tools/call').map(entry => entry.message.params);
        assert(calls.filter(call => call.name === 'get_task' || call.name === 'read_artifact').every(call => call.arguments.run_id === 'run'));
        if (valid) {
          assert.equal(report.artifact.content_verified, true);
          assert(report.artifact.chunks > 1);
          assert.equal(calls.filter(call => call.name === 'get_task').length, fault === 'none' ? 2 : 0);
          assert(calls.filter(call => call.name === 'read_artifact').every(call => call.arguments.artifact_id === 'artifact'));
        }
        if (['swapped_running_run', 'empty_poll_run'].includes(fault)) assert.equal(calls.filter(call => call.name === 'get_task').length, 1);
        if (fault === 'swapped_final_run') assert.equal(calls.filter(call => call.name === 'get_task').length, 2);
        if (fault === 'swapped_later_chunk') assert.equal(calls.filter(call => call.name === 'read_artifact').length, 2);
        if (fault === 'exit') assert.equal(report.mcp_processes.find(p => p.admission === 'standard_form').exit_code, 7);
        if (fault === 'signal') assert.equal(report.mcp_processes.find(p => p.admission === 'standard_form').signal, 'SIGTERM');
        if (Object.hasOwn(failures, fault)) {
          assert.equal(report.artifact, undefined);
          assert.equal(fs.existsSync(path.join(output, 'page_extract.json')), false);
          assert.match(report.error, new RegExp(failures[fault]));
        }
      } finally {
        fs.rmSync(directory, { recursive: true, force: true });
      }
    });
  }
}
