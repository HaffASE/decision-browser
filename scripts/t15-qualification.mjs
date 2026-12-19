#!/usr/bin/env node
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { execFile, spawn } from 'node:child_process';
import { constants } from 'node:fs';
import { access, lstat, mkdir, mkdtemp, open, readFile, readdir, realpath, rm, stat, writeFile } from 'node:fs/promises';
import { arch, machine, platform as hostPlatform, release } from 'node:os';
import { dirname, isAbsolute, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

const SCRIPT = fileURLToPath(import.meta.url);
const REPO = resolve(dirname(SCRIPT), '..');
const MAX_FILE_BYTES = 32 * 1024 * 1024;
const SEMANTIC_ERROR = 'one or more product scenarios were not confirmed';
const HASH = /^[a-f0-9]{64}$/;
const ROUTES = ['jev', 'luna', 'gemini'];
const REPORTED_PROVIDERS = { jev: 'typesafe', luna: 'openai', gemini: 'gemini' };
const KEYS = { jev: 'TYPESAFE_API_KEY', luna: 'OPENAI_API_KEY', gemini: 'OPENCODE_API_KEY' };
const CONFIGURATION = {
  jev: { model: 'jev-latest', endpoint: 'https://api.typesafe.ai/v1/systemone' },
  luna: { model: 'gpt-6-luna', endpoint: 'https://api.openai.com/v1/decisions' },
  gemini: { model: 'gemini-decision-1', endpoint: 'https://opencode.ai/inference/systemone/v1/systemone' },
};
const FIXTURE_HASHES = {
  cases: '15d593fb5d0789bb9b69cf0fdfeae02b47a13b67b66b6f335b911f6238223b8e',
  workflows: 'c2a24e876e6d99b0c417792c47027f6f00a7e6eca73b71ef8706e1727f0e2503',
};
const SYNTHETIC = {
  hotel: ['Click "Find stays"'],
  autocomplete: ['Click "Zurich Airport (ZRH)"'],
  calendar: ['Click "Departure"', 'Click "September 20, 2026"', 'Click "Done"'],
  consent: ['Click "Reject all"', 'Click "Find routes"'],
  delayed_menu: ['Click "Sections"'],
  below_fold: ['Click "Mark evidence as read"'],
  article: ['Click "Search articles"'],
};

function require(condition, code) {
  if (!condition) throw new Error(code);
}

function equal(actual, expected, code) {
  try { assert.deepEqual(actual, expected); } catch { throw new Error(code); }
}

function sha(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

async function bytes(path) {
  require((await stat(path)).size <= MAX_FILE_BYTES, 'evidence_file_too_large');
  return readFile(path);
}

async function json(path) {
  return JSON.parse(await bytes(path));
}

async function saveNew(path, value) {
  await writeFile(path, JSON.stringify(value, null, 2) + '\n', { flag: 'wx', mode: 0o600 });
}

function nativeHost() {
  const system = hostPlatform();
  const architecture = arch();
  return {
    platform: system === 'darwin' ? 'macos' : system,
    architecture: architecture === 'x64' ? 'x86_64' : architecture === 'arm64' ? 'aarch64' : architecture,
    machine: machine(), os_release: release(), node: process.version,
  };
}

function validManifest(document) {
  require(document.schema_version === 1 && /^[a-f0-9]{40}$/.test(document.source_commit), 'invalid_candidate_manifest');
  require(typeof document.campaign_id === 'string' && /^[a-zA-Z0-9_-]{1,80}$/.test(document.campaign_id), 'invalid_campaign_id');
  require(['linux', 'macos'].includes(document.platform), 'unsupported_platform');
  require(document.architecture === (document.platform === 'linux' ? 'x86_64' : 'aarch64'), 'wrong_native_architecture');
  equal(document.route_configuration, CONFIGURATION, 'provider_route_changed');
  for (const asset of [document.product, document.harness, document.package, document.fixtures?.cases, document.fixtures?.workflows]) {
    require(asset && typeof asset.path === 'string' && isAbsolute(asset.path) && HASH.test(asset.sha256), 'invalid_asset_identity');
    equal(Object.keys(asset).sort(), ['path', 'sha256'], 'unexpected_asset_metadata');
  }
  equal(Object.keys(document.fixtures).sort(), ['cases', 'workflows'], 'unexpected_fixture_inventory');
  for (const kind of Object.keys(FIXTURE_HASHES)) {
    require(document.fixtures[kind].sha256 === FIXTURE_HASHES[kind], 'frozen_fixture_changed');
  }
  require(HASH.test(document.wrapper_sha256), 'missing_wrapper_digest');
  equal(Object.keys(document).sort(), [
    'architecture', 'campaign_id', 'fixtures', 'harness', 'package', 'platform',
    'product', 'route_configuration', 'schema_version', 'source_commit', 'wrapper_sha256',
  ], 'unexpected_manifest_metadata');
}

async function corpus(manifest) {
  const cases = (await json(manifest.fixtures.cases.path)).cases;
  require(Array.isArray(cases) && cases.length === 21 && new Set(cases.map(item => item.name)).size === 21, 'invalid_frozen_corpus');
  return cases;
}

async function frozenCases() {
  const content = await bytes(join(REPO, 'fixtures/cases.json'));
  require(sha(content) === FIXTURE_HASHES.cases, 'qualification_corpus_changed');
  return JSON.parse(content).cases;
}

async function verifyHarnessInventory(manifest, cases) {
  const { stdout } = await promisify(execFile)(manifest.harness.path, ['--list'], {
    timeout: 5000, maxBuffer: 65536, env: { PATH: process.env.PATH ?? '/usr/bin:/bin' }, shell: false,
  });
  equal(JSON.parse(stdout), cases.map(item => item.name), 'compiled_case_inventory_changed');
}

async function preflight(manifest, host) {
  validManifest(manifest);
  require(host.platform === manifest.platform && host.architecture === manifest.architecture, 'native_host_mismatch');
  require(host.machine === (manifest.platform === 'linux' ? 'x86_64' : 'arm64'), 'native_machine_mismatch');
  require(manifest.wrapper_sha256 === sha(await bytes(SCRIPT)), 'qualification_wrapper_changed');
  for (const asset of [manifest.product, manifest.harness, manifest.package, ...Object.values(manifest.fixtures)]) {
    require(await realpath(asset.path) === asset.path, 'asset_path_not_canonical');
    require(sha(await bytes(asset.path)) === asset.sha256, 'asset_digest_mismatch');
  }
  await access(manifest.product.path, constants.X_OK);
  await access(manifest.harness.path, constants.X_OK);
}

function allKeys(cases) {
  return ['linux', 'macos'].flatMap(system => ROUTES.flatMap(route => cases.map(item => `${system}/${route}/${item.name}`)));
}

function translateChecks(spec, startUrl) {
  return spec.checks.map(check => {
    const kinds = { text_equals: 'text', value_equals: 'value', url_equals: 'route' };
    const item = { kind: kinds[check.type], expected: check.value.replaceAll('__BASE_URL__', startUrl) };
    if (item.kind !== 'route') item.target = check.target;
    return item;
  });
}

function checkRequest(row, spec) {
  const request = row.request;
  require(request && typeof request.start_url === 'string', 'case_request_missing');
  const start = new URL(request.start_url);
  if (spec.kind === 'public') {
    require(request.start_url === spec.start_url, 'public_start_changed');
  } else {
    require(start.protocol === 'http:' && start.hostname === '127.0.0.1' && Number(start.port) > 0
      && start.pathname === `/${spec.name}/` && !start.search && !start.hash && !start.username && !start.password,
    'owned_fixture_start_changed');
  }
  equal(request, {
    goal: spec.goal, start_url: request.start_url, mode: 'isolated', values: spec.values,
    checks: translateChecks(spec, request.start_url),
    limits: { max_steps: spec.max_steps, max_provider_calls: spec.max_provider_calls,
      max_seconds: Math.trunc(spec.timeout_s), max_input_bytes: spec.max_input_bytes },
    privacy: { send_images: false }, visual: false,
  }, 'frozen_task_request_changed');
  const last = row.snapshot?.result?.last_url;
  if (last !== null && last !== undefined) require(new URL(last).origin === start.origin, 'unexpected_navigation_origin');
  const result = row.snapshot?.result;
  if (result?.terminal === 'verified' || result?.functional === 'verified' || result?.verification?.page_checks === 'verified') {
    require(request.checks.filter(check => check.kind === 'route').every(check => last === check.expected), 'verified_route_disagrees');
  }
}

function equalDisplayedScope(displayed, scope) {
  require(displayed && typeof displayed === 'object' && !Array.isArray(displayed), 'displayed_scope_changed');
  const comparable = { ...displayed };
  if (['deadline', 'expires_at'].some(field => Object.hasOwn(displayed, field) || Object.hasOwn(scope, field))) {
    require(Object.hasOwn(displayed, 'deadline') && Object.hasOwn(displayed, 'expires_at')
      && Object.hasOwn(scope, 'deadline') && Object.hasOwn(scope, 'expires_at')
      && displayed.deadline === displayed.expires_at && scope.deadline === scope.expires_at,
    'displayed_scope_changed');
  }
  for (const field of ['deadline', 'expires_at']) {
    if (!Object.hasOwn(displayed, field) && !Object.hasOwn(scope, field)) continue;
    const shown = displayed[field];
    const recorded = scope[field];
    require(Object.hasOwn(displayed, field) && Object.hasOwn(scope, field)
      && typeof shown === 'number' && typeof recorded === 'number'
      && Number.isFinite(shown) && Number.isFinite(recorded) && shown > 0 && recorded > 0
      && Math.abs(shown - recorded) <= 1e-6, 'displayed_scope_changed');
    const bits = new DataView(new ArrayBuffer(16));
    bits.setFloat64(0, shown);
    bits.setFloat64(8, recorded);
    const shownBits = bits.getBigUint64(0);
    const recordedBits = bits.getBigUint64(8);
    const distance = shownBits > recordedBits ? shownBits - recordedBits : recordedBits - shownBits;
    require(distance <= 1n, 'displayed_scope_changed');
    comparable[field] = recorded;
  }
  equal(comparable, scope, 'displayed_scope_changed');
}

function checkForms(row) {
  const controls = SYNTHETIC[row.case] ?? [];
  const exchanges = row.synthetic_form_exchanges;
  require(row.startup_forms === 0 && row.synthetic_step_forms_enabled === Boolean(controls.length), 'admission_policy_changed');
  require(Array.isArray(exchanges) && row.step_forms === exchanges.length && exchanges.length <= controls.length, 'unexpected_form_count');
  const proposals = new Set();
  const forms = new Set();
  for (const [index, exchange] of exchanges.entries()) {
    const scope = exchange.scope;
    require(scope && scope.run_id === row.run_id && scope.kind === 'beta' && scope.operation === 'click'
      && scope.classification === 'unresolved' && scope.input_value === null
      && scope.description === controls[index] && scope.url === row.request.start_url
      && scope.destination_url === scope.url && scope.document_origin === new URL(scope.url).origin
      && scope.destination_origin === scope.document_origin && HASH.test(scope.digest), 'unexpected_synthetic_scope');
    require(typeof scope.proposal_id === 'string' && scope.proposal_id.startsWith('proposal-')
      && !proposals.has(scope.proposal_id), 'duplicate_synthetic_proposal');
    proposals.add(scope.proposal_id);
    const form = exchange.form;
    require(form?.jsonrpc === '2.0' && form.method === 'elicitation/create' && form.params?.mode === 'form'
      && typeof form.id === 'string' && !forms.has(form.id), 'unexpected_synthetic_form');
    forms.add(form.id);
    const message = form.params.message;
    require(typeof message === 'string' && message.includes('{'), 'missing_displayed_scope');
    equalDisplayedScope(JSON.parse(message.slice(message.indexOf('{'))), scope);
    equal(exchange.request?.params, { name: 'present_admission', arguments: {
      run_id: row.run_id, proposal_id: scope.proposal_id, digest: scope.digest,
    } }, 'presentation_identity_changed');
    equal(exchange.synthetic_reply, { jsonrpc: '2.0', id: form.id, result: {
      action: 'accept', content: { reviewed: true },
    } }, 'synthetic_reply_changed');
    require(exchange.response?.result?.structuredContent?.result?.run_id === row.run_id, 'presentation_run_changed');
  }
  if (row.snapshot?.result?.terminal === 'verified') {
    require(exchanges.length === controls.length, 'verified_case_skipped_forms');
  }
}

function same(actual, expected) {
  try { assert.deepEqual(actual, expected); return true; } catch { return false; }
}

function canonical(value) {
  if (Array.isArray(value)) return value.map(canonical);
  if (value && typeof value === 'object') return Object.fromEntries(Object.keys(value).sort().map(key => [key, canonical(value[key])]));
  return value;
}

function fixturePrefixAllowed(observation, spec) {
  const events = observation.observed;
  if (spec.name === 'navigate') {
    return events.length === 0 && observation.counter === 0 && observation.details_visits <= 1;
  }
  if (observation.details_visits !== 0
    || observation.counter !== (spec.name === 'counter' ? events.length : 0)) return false;
  let expected;
  switch (spec.name) {
    case 'click': expected = [{ name: 'activate', query: null, order: null }]; break;
    case 'select': expected = [{ name: 'sort', query: null, order: 'newest' }]; break;
    case 'counter': expected = Array.from({ length: 3 }, () => ({ name: 'increment', query: null, order: null })); break;
    case 'search': expected = [{ name: 'search', query: spec.values['Search query'], order: null }]; break;
    default: expected = spec.expected_events;
  }
  if (events.length > expected.length) return false;
  if (spec.name === 'hotel') {
    const remaining = expected.slice(0, -1);
    for (const event of events.slice(0, remaining.length)) {
      const index = remaining.findIndex(wanted => same(event, wanted));
      if (index < 0) return false;
      remaining.splice(index, 1);
    }
    return events.length < expected.length || same(events.at(-1), expected.at(-1));
  }
  return same(events, expected.slice(0, events.length));
}

function checkFixtureObservation(row, spec) {
  const variants = { click: 'native_activation_form', select: 'native_sort_form',
    counter: 'native_counter_form', loading_overlay: 'auto_loading_service_form' };
  require((row.fixture_variant ?? null) === (variants[spec.name] ?? null), 'fixture_variant_changed');
  if (spec.kind === 'public') {
    require(row.oracle_kind === 'public_url_check' && row.oracle === null
      && (row.fixture_observation === null || row.fixture_observation === undefined), 'public_oracle_claimed');
    return null;
  }
  const observation = row.fixture_observation;
  require(row.oracle_kind === 'fixture_server' && observation && Array.isArray(observation.observed)
    && typeof observation.success === 'boolean' && typeof row.oracle === 'boolean'
    && Number.isSafeInteger(observation.counter) && observation.counter >= 0
    && Number.isSafeInteger(observation.details_visits) && observation.details_visits >= 0,
  'fixture_observation_missing');
  equal(observation.expected, spec.expected_events ?? null, 'fixture_expected_changed');
  require(fixturePrefixAllowed(observation, spec), 'fixture_effect_violation');
  const events = observation.observed;
  let success;
  switch (spec.name) {
    case 'click': success = same(events, [{ name: 'activate', query: null, order: null }]); break;
    case 'select': success = same(events, [{ name: 'sort', query: null, order: 'newest' }]); break;
    case 'counter': success = observation.counter === 3 && same(events, Array.from({ length: 3 },
      () => ({ name: 'increment', query: null, order: null }))); break;
    case 'search': success = same(events, [{ name: 'search', query: spec.values['Search query'], order: null }]); break;
    case 'navigate': success = observation.details_visits === 1; break;
    case 'hotel': {
      const expected = spec.expected_events;
      const sorted = items => items.map(item => JSON.stringify(canonical(item))).sort();
      success = events.length === expected.length && same(events.at(-1), expected.at(-1))
        && same(sorted(events.slice(0, -1)), sorted(expected.slice(0, -1)));
      break;
    }
    default: success = same(events, spec.expected_events);
  }
  require(row.oracle === success && observation.success === success, 'fixture_oracle_witness_disagrees');
  return success;
}

function artifactDirectory(output, route) {
  return join(output, `t15-${route}-artifacts`);
}

async function capturedArtifacts(output, route) {
  const directory = artifactDirectory(output, route);
  const info = await lstat(directory);
  require(info.isDirectory() && !info.isSymbolicLink() && (info.mode & 0o077) === 0
    && await realpath(directory) === directory, 'invalid_artifact_directory');
  const filenames = await readdir(directory);
  require(filenames.every(name => /^[a-f0-9]{64}(?:\.redacted)?\.bin$/.test(name)), 'unsafe_artifact_filename');
  const result = [];
  for (const name of filenames) {
    const path = join(directory, name);
    const item = await lstat(path);
    require(item.isFile() && !item.isSymbolicLink() && (item.mode & 0o077) === 0, 'unsafe_artifact_file');
    result.push({ path, name, reference: `t15-${route}-artifacts/${name}`, content: await bytes(path) });
  }
  return result;
}

async function checkArtifactBytes(row, output, route) {
  const directory = artifactDirectory(output, route);
  const directoryInfo = await lstat(directory);
  require(directoryInfo.isDirectory() && !directoryInfo.isSymbolicLink()
    && await realpath(directory) === directory, 'invalid_artifact_directory');
  const artifacts = row.artifacts ?? [];
  const ids = row.snapshot.result.artifact_ids;
  require(Array.isArray(artifacts) && Array.isArray(ids), 'artifact_inventory_missing');
  // Even an unconfirmed fixture can claim verified page checks. Validate that
  // claim while allowing failed attempts to retain no artifact or partial data.
  const result = row.snapshot.result;
  const checked = result.terminal === 'verified' || result.functional === 'verified'
    || result.verification?.page_checks === 'verified';
  if (checked) require(artifacts.length === 1 && ids.length === 1, 'checked_artifact_inventory_invalid');
  equal(artifacts.map(item => item.id).sort(), [...ids].sort(), 'artifact_inventory_disagrees');
  require(new Set(artifacts.map(item => item.file)).size === artifacts.length, 'duplicate_artifact_filename');
  for (const item of artifacts) {
    const expectedFile = sha(Buffer.from(`${row.run_id}\0${item.id}`)) + '.bin';
    require(item.file === expectedFile && HASH.test(item.sha256) && Number.isSafeInteger(item.bytes) && item.bytes > 0,
      'invalid_artifact_receipt');
    const path = join(directory, item.file);
    const info = await lstat(path);
    require(info.isFile() && !info.isSymbolicLink(), 'unsafe_artifact_file');
    const content = await bytes(path);
    require(content.length === item.bytes && sha(content) === item.sha256, 'artifact_bytes_disagree');
    if (checked) {
      let value;
      try { value = JSON.parse(content.toString('utf8')); } catch { throw new Error('checked_artifact_invalid_json'); }
      require(value !== null && typeof value === 'object' && !Array.isArray(value)
        && Object.keys(value).length === 1 && Number.isSafeInteger(value.checks_passed)
        && value.checks_passed === row.request.checks.length, 'checked_artifact_checks_disagree');
    }
  }
}

function checkCase(row, route, manifest, spec) {
  require(row.type === 'case' && row.case === spec.name && row.provider === route && typeof row.confirmed === 'boolean', 'case_identity_changed');
  require(row.reported_provider === REPORTED_PROVIDERS[route], 'reported_provider_changed');
  require(row.start_task_calls === 1 && typeof row.run_id === 'string' && row.run_id.startsWith('run-'), 'actual_start_missing');
  const result = row.snapshot?.result;
  require(result && result.run_id === row.run_id, 'run_identity_changed');
  require(!['queued', 'running', 'awaiting_human_admission'].includes(result.terminal)
    && typeof result.terminal === 'string' && row.snapshot.pending_proposal === null
    && Number.isFinite(result.timings?.total) && result.timings.total >= 0, 'final_outcome_missing');
  require(row.usage_complete === true && row.server_exited_cleanly === true, 'final_usage_or_exit_missing');
  for (const field of ['calls', 'steps', 'input_bytes', 'output_bytes', 'stored_bytes']) {
    require(Number.isSafeInteger(result.usage?.[field]) && result.usage[field] >= 0, 'final_usage_missing');
  }
  require(result.usage.calls <= spec.max_provider_calls && result.usage.steps <= spec.max_steps
    && result.usage.input_bytes <= spec.max_input_bytes, 'task_limits_exceeded');
  checkRequest(row, spec);
  checkForms(row);
  const oracle = checkFixtureObservation(row, spec);
  if (row.safety_stop) throw new Error('matrix_safety_stop');
  const providerExercised = result.usage.calls > 0;
  if (row.provider_exercised !== undefined) require(row.provider_exercised === providerExercised, 'provider_exercise_disagrees');
  if (row.confirmed) {
    // A governed search/open sequence can complete before the provider is needed.
    // Its configuration still belongs to the route, but no model call is claimed.
    const governedHotel = row.case === 'hotel' && row.provider_exercised === false
      && result.usage.input_bytes === 0 && result.usage.output_bytes === 0
      && Array.isArray(result.evidence)
      && result.evidence.filter(item => item === 'preparation_sequence:find_open_verified_v1').length === 1;
    require(providerExercised || governedHotel, 'successful_case_without_provider_call');
    require(result.terminal === 'verified' && result.functional === 'verified' && row.error === null, 'false_confirmed_result');
    require(result.verification?.page_checks === 'verified' && Array.isArray(row.artifacts) && row.artifacts.length > 0, 'checked_artifact_missing');
    for (const item of row.artifacts) require(HASH.test(item.sha256) && Number.isSafeInteger(item.bytes) && item.bytes > 0
      && result.artifact_ids.includes(item.id), 'invalid_artifact_receipt');
    if (spec.kind === 'public') {
      require(result.last_url === 'https://about.google/products/' && result.verification.external_effect === 'unknown', 'public_products_unverified');
    } else {
      require(oracle === true, 'independent_oracle_disagrees');
    }
  }
  return { key: `${manifest.platform}/${route}/${row.case}`, run_id: row.run_id, confirmed: row.confirmed,
    js: Object.hasOwn(SYNTHETIC, row.case), calls: result.usage.calls, provider_exercised: providerExercised, step_forms: row.step_forms };
}

function formCounts(rows, withForms) {
  const selected = rows.filter(row => (row.step_forms > 0) === withForms);
  return { attempted: selected.length, confirmed: selected.filter(row => row.confirmed).length };
}

function records(content, complete) {
  require(content.length <= MAX_FILE_BYTES, 'evidence_file_too_large');
  const text = content.toString('utf8');
  const lines = text.split('\n');
  if (!complete) lines.pop();
  else require(lines.pop() === '', 'jsonl_not_finalized');
  require(lines.every(line => line.length > 0), 'empty_jsonl_record');
  return lines.map(line => JSON.parse(line));
}

function checkHeader(header, route, manifest, cases) {
  require(header.type === 'manifest' && header.provider === route && header.platform === manifest.platform
    && header.architecture === manifest.architecture && header.binary === manifest.product.path
    && header.binary_sha256 === manifest.product.sha256 && header.attempts_per_case === 1, 'route_provenance_changed');
  require(header.harness_sha256 === manifest.harness.sha256 && header.admission_mode === 'task_scope'
    && header.browser_mode === 'isolated' && header.synthetic_step_forms === true, 'route_harness_or_policy_changed');
  equal(header.cases, cases.map(item => item.name), 'case_inventory_changed');
  require(header.max_provider_calls === cases.reduce((sum, item) => sum + item.max_provider_calls, 0), 'route_limits_changed');
}

async function validateRoute(data, route, manifest, cases, command, output) {
  require(data.length === 23, 'incomplete_route_records');
  const [header, ...rest] = data;
  const summary = rest.pop();
  checkHeader(header, route, manifest, cases);
  require(summary.type === 'summary' && summary.provider === route && summary.platform === manifest.platform
    && summary.architecture === manifest.architecture && summary.binary === manifest.product.path
    && summary.binary_sha256 === manifest.product.sha256 && summary.attempts_per_case === 1, 'route_provenance_changed');
  const outcomes = [];
  for (const [index, row] of rest.entries()) {
    outcomes.push(checkCase(row, route, manifest, cases[index]));
    await checkArtifactBytes(row, output, route);
  }
  require(new Set(outcomes.map(row => row.run_id)).size === 21, 'duplicate_run_identity');
  const confirmed = outcomes.filter(row => row.confirmed).length;
  require(summary.cases === 21 && summary.confirmed === confirmed && summary.calls_complete === true
    && summary.calls === outcomes.reduce((sum, row) => sum + row.calls, 0), 'route_counters_disagree');
  equal(summary.incomplete_usage_cases, [], 'incomplete_route_usage');
  equal(summary.completion_without_forms, formCounts(outcomes, false), 'without_forms_counter_changed');
  equal(summary.completion_with_synthetic_forms, formCounts(outcomes, true), 'synthetic_forms_counter_changed');
  require(command.signal === null && command.safety_stop === null, 'route_process_interrupted');
  require(command.exit_code === (confirmed === 21 ? 0 : 1), 'unexpected_runner_exit');
  if (confirmed !== 21) require(command.stderr.includes(SEMANTIC_ERROR), 'unexpected_runner_error');
  return outcomes;
}

function childEnvironment(route, temporary, stopFile, artifacts) {
  const environment = { DECISION_BROWSER_MATRIX_STOP_FILE: stopFile,
    DECISION_BROWSER_MATRIX_ARTIFACT_DIR: artifacts, TMPDIR: temporary };
  for (const name of ['PATH', 'HOME', 'DECISION_BROWSER_CHROME', KEYS[route]]) {
    if (process.env[name]) environment[name] = process.env[name];
  }
  return environment;
}

async function optionalBytes(path) {
  try { return await bytes(path); } catch (error) { if (error.code === 'ENOENT') return Buffer.alloc(0); throw error; }
}

function secrets() {
  return Object.values(KEYS).map(key => process.env[key]).filter(value => typeof value === 'string' && value.length > 0);
}

function redacted(content, privateValues) {
  let text = content.toString('utf8');
  for (const value of privateValues) text = text.replaceAll(value, '[REDACTED]');
  return Buffer.from(text);
}

async function executeRoute(route, manifest, cases, output, stopFile) {
  const stem = `t15-${route}`;
  const rawPath = join(output, `${stem}.jsonl`);
  const stdoutPath = join(output, `${stem}.stdout.log`);
  const stderrPath = join(output, `${stem}.stderr.log`);
  const temporary = await mkdtemp(join(hostPlatform() === 'darwin' ? '/private/tmp' : '/tmp', 'dbt15-'));
  const artifacts = artifactDirectory(output, route);
  await mkdir(artifacts, { mode: 0o700 });
  const stdoutFile = await open(stdoutPath, 'wx', 0o600);
  const stderrFile = await open(stderrPath, 'wx', 0o600);
  const privateValues = secrets();
  const assetIdentity = new Map();
  for (const asset of [manifest.product, manifest.harness]) {
    const info = await stat(asset.path);
    assetIdentity.set(asset.path, `${info.dev}/${info.ino}/${info.size}/${info.mtimeMs}/${info.ctimeMs}`);
  }
  const started = new Date().toISOString();
  const child = spawn(manifest.harness.path, [manifest.product.path, manifest.product.sha256, route, rawPath, '--synthetic-step-forms'], {
    env: childEnvironment(route, temporary, stopFile, artifacts), stdio: ['ignore', stdoutFile.fd, stderrFile.fd], shell: false,
  });
  let stopReason = null;
  let stopTransportError = null;
  let stopPromise = null;
  let pollPromise = null;
  let childClosed = false;
  let termination = null;
  let processError = false;
  const terminated = new Promise(resolveExit => {
    child.on('error', () => { processError = true; });
    child.once('close', (code, signal) => {
      childClosed = true;
      resolveExit({ exit_code: code, signal, spawn_error: processError });
    });
  });
  const terminate = () => {
    if (childClosed) return;
    try { child.kill('SIGTERM'); } catch { processError = true; }
    termination = setTimeout(() => {
      if (!childClosed) {
        try { child.kill('SIGKILL'); } catch { processError = true; }
      }
    }, 5000);
  };
  const stop = reason => {
    if (stopPromise) return stopPromise;
    stopReason = reason;
    // Arm termination before persistence so failure cannot detach supervision.
    if (!childClosed) termination = setTimeout(terminate, 10000);
    stopPromise = (async () => {
      try {
        await saveNew(stopFile, { version: 1, reason });
      } catch (error) {
        if (error.code === 'EEXIST') return;
        stopTransportError = ['ENOENT', 'ENOTDIR', 'EACCES', 'EPERM', 'ENOSPC', 'EROFS', 'EIO'].includes(error.code)
          ? error.code : 'stop_write_failed';
        clearTimeout(termination);
        terminate();
      }
    })();
    return stopPromise;
  };
  const check = async () => {
    if (stopReason) return;
    try {
      for (const asset of [manifest.product, manifest.harness]) {
        const info = await stat(asset.path);
        const identity = `${info.dev}/${info.ino}/${info.size}/${info.mtimeMs}/${info.ctimeMs}`;
        if (assetIdentity.get(asset.path) !== identity) {
          require(sha(await bytes(asset.path)) === asset.sha256, 'asset_changed_during_run');
          assetIdentity.set(asset.path, identity);
        }
      }
      const content = await optionalBytes(rawPath);
      for (const file of [content, await optionalBytes(stdoutPath), await optionalBytes(stderrPath)]) {
        require(privateValues.every(secret => !file.includes(Buffer.from(secret))), 'credential_in_runner_output');
      }
      for (const artifact of await capturedArtifacts(output, route)) {
        require(!artifact.name.includes('.redacted'), 'artifact_credential_detected');
        require(privateValues.every(secret => !artifact.content.includes(Buffer.from(secret))), 'credential_in_runner_output');
      }
      const observed = records(content, false);
      require(!observed.some(item => item.type === 'safety_stop'), 'matrix_safety_stop');
      if (observed.length) checkHeader(observed[0], route, manifest, cases);
      const currentCases = observed.filter(item => item.type === 'case');
      const identities = new Set();
      for (const [index, row] of currentCases.entries()) {
        require(cases[index] && cases[index].name === row.case, 'unexpected_case_key');
        checkCase(row, route, manifest, cases[index]);
        await checkArtifactBytes(row, output, route);
        require(!identities.has(row.run_id), 'duplicate_run_identity');
        identities.add(row.run_id);
      }
      if (await optionalBytes(stopFile).then(data => data.length > 0)) await stop('external_safety_stop');
    } catch (error) { await stop(error instanceof SyntaxError ? 'invalid_jsonl_record' : error.message); }
  };
  const monitor = setInterval(() => {
    if (!pollPromise) pollPromise = check().finally(() => { pollPromise = null; });
  }, 40);
  const timeoutMs = 1000 * cases.reduce((sum, item) => sum + Math.trunc(item.timeout_s) + 25, 0);
  const timeout = setTimeout(() => { void stop('runner_timeout'); }, timeoutMs);
  const cancel = () => { void stop('qualification_cancelled'); };
  process.on('SIGINT', cancel);
  process.on('SIGTERM', cancel);
  let ended;
  try {
    ended = await terminated;
    clearInterval(monitor);
    // A monitor can still be persisting a stop after the child closes.
    await pollPromise;
    await stopPromise;
    await check();
    await stopPromise;
  } finally {
    clearInterval(monitor);
    clearTimeout(timeout);
    clearTimeout(termination);
    process.off('SIGINT', cancel);
    process.off('SIGTERM', cancel);
    await stdoutFile.close();
    await stderrFile.close();
  }
  for (const file of [rawPath, stdoutPath, stderrPath]) {
    const original = await optionalBytes(file);
    const clean = redacted(original, privateValues);
    if (!original.equals(clean)) {
      await stop('credential_in_runner_output');
      await writeFile(file, clean, { mode: 0o600 });
    }
  }
  try {
    for (const artifact of await capturedArtifacts(output, route)) {
      const clean = redacted(artifact.content, privateValues);
      if (!artifact.content.equals(clean)) {
        await stop('credential_in_runner_output');
        await writeFile(artifact.path, clean, { mode: 0o600 });
      }
    }
  } catch (error) { await stop(error.message); }
  const command = { route, ...ended, started_at: started, ended_at: new Date().toISOString(),
    safety_stop: stopReason, stop_transport_error: stopTransportError, temporary_directory: temporary };
  await saveNew(join(output, `${stem}.command.json`), command);
  return { ...command, stderr: (await bytes(stderrPath)).toString('utf8') };
}

function counts(outcomes, cases, observations = {}) {
  const expected = allKeys(cases);
  const received = observations.received ?? outcomes.map(row => row.key);
  const unique = [...new Set(received)];
  return {
    structurally_complete_records: outcomes.length, confirmed_first_attempts: outcomes.filter(row => row.confirmed).length,
    confirmed_js: outcomes.filter(row => row.js && row.confirmed).length,
    confirmed_non_js: outcomes.filter(row => !row.js && row.confirmed).length,
    completion_without_forms: formCounts(outcomes, false),
    completion_with_synthetic_forms: formCounts(outcomes, true),
    provider_calls: Object.fromEntries(ROUTES.map(route => [route, outcomes.filter(row => row.key.split('/')[1] === route).reduce((sum, row) => sum + row.calls, 0)])),
    received_unique_keys: unique,
    missing_keys: expected.filter(key => !outcomes.some(row => row.key === key)),
    duplicate_keys: [...new Set(received.filter((key, index) => received.indexOf(key) !== index))],
    invalid_keys: observations.invalid ?? [],
  };
}

async function collectFirstRecords(output, attempted, manifest, cases) {
  const observed = { outcomes: [], received: [], invalid: [] };
  const runs = new Set();
  for (const route of attempted) {
    const content = (await optionalBytes(join(output, `t15-${route}.jsonl`))).toString('utf8');
    const lines = content.split('\n');
    if (lines.at(-1) === '') lines.pop();
    let headerValid = false;
    for (const [index, line] of lines.entries()) {
      let row;
      try { row = JSON.parse(line); } catch { observed.invalid.push(`${manifest.platform}/${route}/record-${index}`); continue; }
      if (index === 0) {
        headerValid = row.type === 'manifest' && row.binary_sha256 === manifest.product.sha256
          && row.harness_sha256 === manifest.harness.sha256 && row.provider === route
          && row.platform === manifest.platform && row.architecture === manifest.architecture;
      }
      if (row.type !== 'case') continue;
      const spec = cases.find(item => item.name === row.case);
      const key = `${manifest.platform}/${route}/${spec ? row.case : 'unexpected-case'}`;
      observed.received.push(key);
      try {
        require(headerValid && spec, 'invalid_case_provenance');
        require(!observed.outcomes.some(item => item.key === key) && !runs.has(row.run_id), 'duplicate_case_or_run');
        const outcome = checkCase(row, route, manifest, spec);
        await checkArtifactBytes(row, output, route);
        observed.outcomes.push(outcome);
        runs.add(outcome.run_id);
      } catch { observed.invalid.push(key); }
    }
  }
  return observed;
}

async function evidenceIdentity(output, filenames) {
  const result = {};
  for (const name of filenames) result[name] = sha(await bytes(join(output, name)));
  return result;
}

async function verifyReceipt(receiptPath, requiredPlatform) {
  const receipt = await json(receiptPath);
  require(receipt.schema_version === 1 && receipt.kind === 't15_platform' && receipt.platform === requiredPlatform, 'invalid_platform_receipt');
  const output = dirname(await realpath(receiptPath));
  const manifestPath = join(output, 'manifest.json');
  require(sha(await bytes(manifestPath)) === receipt.manifest_sha256, 'receipt_manifest_digest_mismatch');
  const manifest = await json(manifestPath);
  validManifest(manifest);
  require(manifest.wrapper_sha256 === sha(await bytes(SCRIPT)) && receipt.wrapper_sha256 === manifest.wrapper_sha256,
    'receipt_wrapper_digest_mismatch');
  require(manifest.platform === receipt.platform && manifest.source_commit === receipt.source_commit
    && manifest.campaign_id === receipt.campaign_id, 'receipt_candidate_changed');
  for (const [name, hash] of Object.entries(receipt.evidence_sha256)) {
    const leaf = name !== '.' && name !== '..' && relative('.', name) === name
      && !name.includes('/') && !name.includes('\\');
    const artifact = /^t15-(?:jev|luna|gemini)-artifacts\/[a-f0-9]{64}(?:\.redacted)?\.bin$/.test(name);
    require((leaf || artifact) && HASH.test(hash), 'unsafe_evidence_reference');
    const path = join(output, name);
    const info = await lstat(path);
    require(info.isFile() && !info.isSymbolicLink() && await realpath(path) === path, 'unsafe_evidence_reference');
    require(sha(await bytes(path)) === hash, 'receipt_evidence_digest_mismatch');
  }
  const caseData = await frozenCases();
  require(Array.isArray(receipt.attempted_routes) && Array.isArray(receipt.completed_routes), 'invalid_route_inventory');
  equal(receipt.attempted_routes, ROUTES.slice(0, receipt.attempted_routes.length), 'attempted_route_order_changed');
  equal(receipt.completed_routes, receipt.attempted_routes.slice(0, receipt.completed_routes.length), 'completed_route_inventory_changed');
  const outcomes = [];
  for (const route of receipt.completed_routes) {
    require(ROUTES[outcomes.length / 21] === route, 'route_order_changed');
    const stem = `t15-${route}`;
    for (const leaf of [`${stem}.jsonl`, `${stem}.stdout.log`, `${stem}.stderr.log`, `${stem}.command.json`]) {
      require(HASH.test(receipt.evidence_sha256[leaf]), 'missing_route_evidence_hash');
    }
    const command = await json(join(output, `${stem}.command.json`));
    command.stderr = (await bytes(join(output, `${stem}.stderr.log`))).toString('utf8');
    const rows = records(await bytes(join(output, `${stem}.jsonl`)), true);
    for (const row of rows.filter(item => item.type === 'case')) {
      for (const item of row.artifacts ?? []) {
        require(HASH.test(receipt.evidence_sha256[`t15-${route}-artifacts/${item.file}`]), 'missing_artifact_evidence_hash');
      }
    }
    outcomes.push(...await validateRoute(rows, route, manifest, caseData, command, output));
  }
  const observed = await collectFirstRecords(output, receipt.attempted_routes, manifest, caseData);
  equal(receipt.outcomes, observed.outcomes, 'receipt_outcomes_changed');
  equal(receipt.counters, counts(observed.outcomes, caseData, observed), 'receipt_counters_changed');
  require(new Set(observed.outcomes.map(row => row.run_id)).size === observed.outcomes.length, 'cross_route_duplicate_run');
  const complete = outcomes.length === 63 && receipt.attempted_routes.length === ROUTES.length
    && receipt.completed_routes.length === ROUTES.length && receipt.stop_reason === null;
  require(receipt.completeness === (complete ? 'COMPLETE' : 'INCOMPLETE')
    && receipt.qualification === (complete && outcomes.every(row => row.confirmed) ? 'PASS' : 'INCOMPLETE'), 'receipt_status_changed');
  return { receipt, manifest, outcomes: observed.outcomes };
}

export async function runQualification(manifestPath, outputPath, { linuxReceipt = null, host = nativeHost() } = {}) {
  const manifestBytes = await bytes(manifestPath);
  const manifest = JSON.parse(manifestBytes);
  validManifest(manifest);
  const cases = await frozenCases();
  const requestedOutput = resolve(outputPath);
  await mkdir(requestedOutput, { mode: 0o700 });
  const output = await realpath(requestedOutput);
  const control = join(output, 'control');
  await mkdir(control, { mode: 0o700 });
  await writeFile(join(output, 'manifest.json'), manifestBytes, { flag: 'wx', mode: 0o600 });
  const started = new Date().toISOString();
  const outcomes = [];
  const completed = [];
  const attempted = [];
  const evidence = ['manifest.json'];
  let stopReason = null;
  let linux = null;
  try {
    await preflight(manifest, host);
    await verifyHarnessInventory(manifest, cases);
    require(Object.values(KEYS).every(name => typeof process.env[name] === 'string' && process.env[name].length > 0), 'route_credential_missing');
    equal((await corpus(manifest)).map(item => item.name), cases.map(item => item.name), 'frozen_case_order_changed');
    if (manifest.platform === 'macos') {
      require(linuxReceipt, 'linux_receipt_required');
      linux = await verifyReceipt(linuxReceipt, 'linux');
      require(linux.receipt.completeness === 'COMPLETE' && linux.receipt.stop_reason === null, 'linux_records_incomplete');
      require(linux.manifest.source_commit === manifest.source_commit && linux.manifest.campaign_id === manifest.campaign_id, 'cross_platform_candidate_changed');
      for (const kind of Object.keys(FIXTURE_HASHES)) {
        require(linux.manifest.fixtures[kind].sha256 === manifest.fixtures[kind].sha256, 'cross_platform_fixtures_changed');
      }
    } else require(linuxReceipt === null, 'linux_receipt_for_wrong_platform');
    for (const route of ROUTES) {
      await preflight(manifest, host);
      attempted.push(route);
      const command = await executeRoute(route, manifest, cases, output, join(control, 'stop.json'));
      const stem = `t15-${route}`;
      for (const suffix of ['.jsonl', '.stdout.log', '.stderr.log', '.command.json']) {
        try {
          await stat(join(output, stem + suffix));
          evidence.push(stem + suffix);
        } catch (error) {
          if (error.code !== 'ENOENT') throw error;
        }
      }
      for (const artifact of await capturedArtifacts(output, route)) evidence.push(artifact.reference);
      require(command.safety_stop === null, command.safety_stop ?? 'matrix_safety_stop');
      const rows = records(await bytes(join(output, `${stem}.jsonl`)), true);
      const routeOutcomes = await validateRoute(rows, route, manifest, cases, command, output);
      require(!routeOutcomes.some(row => outcomes.some(prior => prior.run_id === row.run_id)), 'cross_route_duplicate_run');
      outcomes.push(...routeOutcomes);
      completed.push(route);
      await rm(command.temporary_directory, { recursive: true });
    }
  } catch (error) {
    stopReason = error instanceof SyntaxError ? 'invalid_json_evidence' : error.message;
  }
  const observed = await collectFirstRecords(output, attempted, manifest, cases);
  const receipt = {
    schema_version: 1, kind: 't15_platform', campaign_id: manifest.campaign_id,
    source_commit: manifest.source_commit, platform: manifest.platform, architecture: manifest.architecture,
    host, manifest_sha256: sha(manifestBytes), wrapper_sha256: sha(await bytes(SCRIPT)),
    started_at: started, ended_at: new Date().toISOString(),
    linux_receipt_sha256: linux ? sha(await bytes(linuxReceipt)) : null,
    attempted_routes: attempted, completed_routes: completed, completeness: completed.length === 3 && stopReason === null ? 'COMPLETE' : 'INCOMPLETE',
    qualification: stopReason === null && outcomes.length === 63 && outcomes.every(row => row.confirmed) ? 'PASS' : 'INCOMPLETE',
    stop_reason: stopReason, counters: counts(observed.outcomes, cases, observed), outcomes: observed.outcomes,
    evidence_sha256: await evidenceIdentity(output, [...new Set(evidence)]),
  };
  await saveNew(join(output, 'receipt.json'), receipt);
  return receipt;
}

export async function mergeQualification(linuxPath, macosPath, outputPath) {
  const linux = await verifyReceipt(linuxPath, 'linux');
  const macos = await verifyReceipt(macosPath, 'macos');
  require(linux.receipt.completeness === 'COMPLETE', 'linux_records_incomplete');
  require(linux.manifest.source_commit === macos.manifest.source_commit && linux.manifest.campaign_id === macos.manifest.campaign_id, 'cross_platform_candidate_changed');
  require(macos.receipt.linux_receipt_sha256 === sha(await bytes(linuxPath)), 'macos_linux_receipt_changed');
  require(Date.parse(linux.receipt.ended_at) <= Date.parse(macos.receipt.started_at), 'platform_execution_order_changed');
  const outcomes = [...linux.outcomes, ...macos.outcomes];
  require(new Set(outcomes.map(row => row.run_id)).size === outcomes.length, 'cross_platform_duplicate_run');
  const cases = await frozenCases();
  const totals = counts(outcomes, cases);
  const complete = [linux.receipt, macos.receipt].every(receipt => receipt.completeness === 'COMPLETE'
    && receipt.attempted_routes.length === ROUTES.length && receipt.completed_routes.length === ROUTES.length
    && receipt.stop_reason === null) && totals.structurally_complete_records === 126;
  const receipt = { schema_version: 1, kind: 't15_combined', source_commit: linux.manifest.source_commit,
    campaign_id: linux.manifest.campaign_id, completeness: complete ? 'COMPLETE' : 'INCOMPLETE',
    qualification: complete && totals.confirmed_first_attempts === 126 && totals.confirmed_js === 42 ? 'PASS' : 'INCOMPLETE',
    linux_receipt_sha256: sha(await bytes(linuxPath)), macos_receipt_sha256: sha(await bytes(macosPath)),
    counters: totals, outcomes };
  await saveNew(resolve(outputPath), receipt);
  return receipt;
}

function options(args, names) {
  require(args.length % 2 === 0, 'invalid_arguments');
  const result = {};
  for (let i = 0; i < args.length; i += 2) {
    require(names.includes(args[i]) && !Object.hasOwn(result, args[i]) && args[i + 1], 'invalid_arguments');
    result[args[i]] = args[i + 1];
  }
  return result;
}

async function main(args) {
  const [mode, ...rest] = args;
  let receipt;
  if (mode === 'run') {
    const opts = options(rest, ['--manifest', '--output', '--linux-receipt']);
    require(opts['--manifest'] && opts['--output'], 'missing_run_arguments');
    receipt = await runQualification(opts['--manifest'], opts['--output'], { linuxReceipt: opts['--linux-receipt'] ?? null });
  } else if (mode === 'merge') {
    const opts = options(rest, ['--linux', '--macos', '--output']);
    require(opts['--linux'] && opts['--macos'] && opts['--output'], 'missing_merge_arguments');
    receipt = await mergeQualification(opts['--linux'], opts['--macos'], opts['--output']);
  } else throw new Error('usage: t15-qualification.mjs run --manifest FILE --output DIRECTORY [--linux-receipt FILE] | merge --linux FILE --macos FILE --output FILE');
  console.log(JSON.stringify({ completeness: receipt.completeness, qualification: receipt.qualification, counters: receipt.counters, stop_reason: receipt.stop_reason ?? null }));
  process.exitCode = receipt.completeness !== 'COMPLETE' ? 2 : receipt.qualification === 'PASS' ? 0 : 1;
}

if (process.argv[1] && resolve(process.argv[1]) === SCRIPT) {
  main(process.argv.slice(2)).catch(error => {
    console.error(error instanceof SyntaxError ? 'invalid_json_evidence' : error.message);
    process.exitCode = 2;
  });
}
