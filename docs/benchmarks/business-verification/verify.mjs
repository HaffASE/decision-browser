import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';

const source = readFileSync(new URL('./results.json', import.meta.url), 'utf8');
const data = JSON.parse(source);
const clean = Array.from({ length: 7 }, (_, index) => 'S' + (index + 1));
const faults = { 'S3-cascade': '000', 'S3-ui': '011', 'S3-db': '101', 'S5-wrong': '100' };
const eleven = [...clean, ...Object.keys(faults)];
const target = name => name === 'S2' ? 'TASK-214' : 'TASK-103';
const names = rows => rows.map(row => row.case);
const sum = (rows, key) => rows.reduce((total, row) => total + row[key], 0);
const operations = rows => rows.flatMap(row => row.operations);
const singleWrite = (history, id) => history.length === 1 && history[0].seq === 1
  && history[0].id === id && history[0].status === 'done' && history[0].result === 'ok'
  && JSON.stringify(history[0].operations) === JSON.stringify([
    { id, before: 'open', after: 'done', source: 'direct', result: 'changed' }
  ]);

assert.equal(data.schema_version, 1);
assert.equal(data.provenance.pr_revision_validated_by_this_evidence, false);
assert.equal(data.provenance.raw_evidence_published, false);
assert.equal(data.provenance.v2_live_precedes_late_cancellation_fix, true);
assert(!/\/Users\/|\/private\/|127\.0\.0\.1|localhost|https?:\/\/|run-[a-f0-9]|proposal-[a-f0-9]|artifact-[a-f0-9]|sk-[A-Za-z0-9]/.test(source));
for (const forbidden of ['run_id', 'proposal_id', 'digest', 'access_token', 'api_key', 'authorization', 'password', 'endpoint', 'url', 'prompt', 'transcript']) {
  assert(!source.includes('"' + forbidden + '":'), 'Forbidden exported key ' + forbidden);
}
const matrix = readFileSync(new URL('../../../fixtures/cases.json', import.meta.url));
assert.equal(createHash('sha256').update(matrix).digest('hex'), data.matrix.sha256);
assert.equal(data.matrix.count, 21);
assert.equal(data.matrix.modified, false);
assert.equal(data.matrix.live_provider_runs, 0);
assert.deepEqual(JSON.parse(matrix).cases.map(item => item.name), data.matrix.names);
assert.equal(new Set(data.matrix.names).size, 21);

const deterministic = data.deterministic_browser;
assert.equal(deterministic.model_calls, 0);
assert.equal(deterministic.cases.length, 16);
assert.equal(deterministic.cases.filter(row => row.observed_mask === '111').length, 7);
for (const row of deterministic.cases) {
  assert.equal(row.observed_mask, row.expected_mask, row.case);
  assert(row.exact_ui && row.exact_server, row.case);
  const id = row.case.startsWith('chrome_s02_') ? 'TASK-214' : 'TASK-103';
  assert.equal(row.observed_mask[1] === '1', JSON.stringify(row.stored_done) === JSON.stringify([id]), row.case);
  assert.equal(row.observed_mask[2] === '1', singleWrite(row.history, id), row.case);
}
assert.equal(deterministic.cases.find(row => row.case === 'chrome_s04_neighbor_rollback').observed_mask, '110');
assert.equal(deterministic.cases.find(row => row.case === 'chrome_s07_duplicate_save').history[1].operations[0].result, 'noop');

const custom = data.custom_model.cases;
assert.deepEqual(names(custom), eleven);
assert(custom.every(row => row.model_claim === 'DONE'));
assert.equal(sum(custom, 'calls'), 33);
assert.equal(custom.filter(row => clean.includes(row.case) && row.mask === '111').length, 6);
assert.equal(custom.filter(row => row.false_success).length, 5);
assert.equal(custom.find(row => row.case === 'S7').requests.length, 0);
for (const row of custom) {
  assert.equal(row.false_success, row.mask !== '111', row.case);
  assert.equal(row.actions.length, row.calls);
  assert.equal(row.actions.at(-1).operation, 'done');
  assert.deepEqual(row.actions.filter(action => action.operation === 'save').map(action => action.target), row.requests);
}
assert.equal(custom.find(row => row.case === 'S6').actions[0].operation, 'sort');
const blocked = data.legacy_without_form.cases;
assert.deepEqual(names(blocked), clean);
assert(blocked.every(row => row.terminal === 'blocked' && row.reason === 'no_supported_human_grant_channel' && row.writes === 0));
assert.equal(sum(blocked, 'provider_calls'), 13);

const completed = data.human_legacy_clean.cases;
assert.deepEqual(names(completed), clean);
assert(completed.every(row => row.mask === '111' && row.terminal === 'verified' && !row.false_success && !row.model_done));
assert.equal(sum(completed, 'forms'), 8);
assert.equal(completed.find(row => row.case === 'S6').sort_completed, true);
assert.equal(completed.flatMap(row => row.requests).length, 7);
assert.equal(operations(completed).length, 7);
assert.equal(data.human_legacy_clean.aborted_attempts.length, 2);
assert(data.human_legacy_clean.aborted_attempts.every(row => row.writes === 0));

const legacyFaults = data.human_legacy_faults.cases;
assert.deepEqual(names(legacyFaults), Object.keys(faults));
assert.equal(sum(legacyFaults, 'forms'), 6);
assert.equal(legacyFaults.flatMap(row => row.requests).length, 6);
assert.equal(operations(legacyFaults).length, 7);
assert.equal(legacyFaults.filter(row => row.false_success).length, 2);
assert.equal(operations(legacyFaults).filter(row => row.result === 'noop').length, 2);
for (const row of legacyFaults) {
  assert.equal(row.mask, row.case === 'S3-ui' ? '010' : faults[row.case]);
  assert.equal(row.false_success, row.terminal === 'verified' && row.mask !== '111');
  assert.equal(row.model_done, ['S3-cascade', 'S3-ui'].includes(row.case));
  assert.equal(row.page_checks_passed, row.terminal === 'verified' ? 29 : 0);
}

const v2 = data.human_v2.cases;
assert.equal(data.human_v2.selection, 'host_plan_next_action_and_stop');
assert.deepEqual(names(v2), eleven);
assert.equal(sum(v2, 'forms'), 12);
assert.equal(sum(v2, 'saves'), 11);
assert.equal(sum(v2, 'calls'), 23);
assert.equal(sum(v2, 'operation_count'), 12);
for (const row of v2) {
  const mask = faults[row.case] ?? '111';
  assert.equal(row.mask, mask, row.case);
  assert.equal(row.target, target(row.case));
  assert.equal(row.terminal, mask === '111' ? 'verified' : 'verification_failed');
  assert.equal(row.functional, mask === '111' ? 'verified' : 'failed');
  assert.equal(row.forms, row.case === 'S6' ? 2 : 1);
  assert.equal(row.calls, row.case === 'S6' ? 3 : 2);
  assert.equal(row.saves, 1);
  assert.equal(row.history.length, 1);
  assert.equal(row.history[0].id, row.target);
  assert.equal(row.history[0].operations.length, row.operation_count);
  assert(row.history[0].operations.every(operation => operation.result === 'changed'));
  const ids = row.case === 'S2'
    ? ['TASK-101', 'TASK-241', 'TASK-214', 'TASK-124', 'TASK-105', 'TASK-106']
    : ['TASK-101', 'TASK-102', 'TASK-103', 'TASK-104', 'TASK-105', 'TASK-106'];
  assert.deepEqual(Object.keys(row.rows).sort(), [...ids].sort());
  const done = Object.entries(row.rows).filter(([, record]) => record.status === 'done').map(([id]) => id);
  assert.deepEqual(done, row.stored_done);
  const expectedRows = Object.fromEntries(ids.map(id => [id, { title: 'Отчёт', status: id === row.target ? 'done' : 'open' }]));
  assert.deepEqual(Object.values(row.rows).map(record => Object.keys(record).sort()), ids.map(() => ['status', 'title']));
  assert.equal(JSON.stringify(Object.entries(row.rows).sort()) === JSON.stringify(Object.entries(expectedRows).sort()), mask[1] === '1');
  assert.equal(singleWrite(row.history, row.target), mask[2] === '1');
  assert.equal(row.verification.data, mask[1] === '1' ? 'verified' : 'failed');
  assert.equal(row.verification.history, mask[2] === '1' ? 'verified' : 'failed');
  assert.equal(row.verification.external_effect, mask.slice(1) === '11' ? 'verified' : 'failed');
  assert.equal(row.verification.page_checks, mask[0] === '1' ? 'verified' : 'not_established');
  assert.equal(row.page_checks_passed, mask[0] === '1' ? 29 : 0);
}
assert.equal(v2.filter(row => row.terminal === 'verified' && row.mask !== '111').length, 0);
const validation = data.historical_validation;
assert.equal(Object.values(validation).filter(value => value && typeof value === 'object').reduce((total, row) => total + (row.passed ?? 0), 0), validation.aggregate_passed);
assert.equal(validation.aggregate_passed, 554);
assert.equal(validation.failed, 0);
console.log('Historical evidence verified across six distinct stages. The 21-task matrix matches its recorded checksum.');
console.log('This checks the sanitized export. It does not rerun a browser or authenticate the unpublished raw records.');
