// Offline verification of the Books cleanup repeat. Node.js 20+, no dependencies.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
import {median, verifyBooks, verifyLocal} from '../2026-12-24-books/verify.mjs';

export function verifyCleanup(directory = new URL('.', import.meta.url), {report = true} = {}) {
  const earlier = verifyBooks(undefined, {report: false});
  return verifyBooks(directory, {earlier, report});
}

function verifyDiagnostic(current, directory) {
  assert(current.hashed.has('diagnostic.csv'), 'missing stage sample checksum');
  const [header, ...lines] = readFileSync(new URL('diagnostic.csv', directory), 'utf8').trimEnd().split(/\r?\n/);
  assert.equal(header, 'run,tail_ms,final_checks_us,close_request_us,leader_us,group_us,profile_us,drop_us');
  assert.equal(lines.length, 6);
  const rows = lines.map((line, index) => {
    const fields = line.split(',');
    assert.equal(fields.length, 8);
    assert.equal(fields[0], String(index + 1));
    assert(fields.every(v => /^\d+$/.test(v) && Number.isSafeInteger(Number(v))));
    const [, tail, ...stages] = fields.map(Number);
    // The mock server records both interval endpoints to the nearest millisecond.
    assert(stages.reduce((a, b) => a + b, 0) <= (tail + 1) * 1000);
    return [tail, ...stages];
  });
  console.log('Diagnostic medians', Object.fromEntries(header.split(',').slice(1)
    .map((name, index) => [name, median(rows.map(row => row[index]))])));
}

function verifyWait(current, directory) {
  assert(current.hashed.has('wait.csv'), 'missing child wait sample checksum');
  const [header, ...lines] = readFileSync(new URL('wait.csv', directory), 'utf8').trimEnd().split(/\r?\n/);
  assert.equal(header, 'pair,build,delay_ms,return_us');
  assert.equal(lines.length, 80);
  const samples = {previous: [], candidate: []};
  for (const [index, line] of lines.entries()) {
    const fields = line.split(',');
    assert.equal(fields.length, 4);
    const [pair, build, delay, elapsed] = fields;
    assert.equal(pair, String(1 + Math.floor(index / 2)));
    assert.equal(build, [0, 3].includes(index % 4) ? 'previous' : 'candidate');
    assert.equal(delay, String(60 + (Number(pair) * 53) % 120));
    assert(/^\d+$/.test(elapsed) && Number.isSafeInteger(Number(elapsed)));
    samples[build].push(Number(elapsed));
  }
  const changes = samples.candidate.map((value, i) => value - samples.previous[i]);
  console.log('Child marker to return, median microseconds', median(samples.previous), '->',
    median(samples.candidate), 'median paired change', median(changes),
    'shorter in', changes.filter(v => v < 0).length, 'of 40');
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const directory = new URL('.', import.meta.url);
  const {current} = verifyCleanup();
  verifyLocal(current, directory, 10, {withLoad: true});
  verifyWait(current, directory);
  verifyDiagnostic(current, directory);
}
