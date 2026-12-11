import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { appendFileSync, existsSync, lstatSync, mkdirSync, mkdtempSync, openSync, closeSync, readFileSync, readdirSync, realpathSync, writeFileSync } from 'node:fs';
import { arch, platform } from 'node:os';
import { join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const SOURCE = 'f936ae02488c2540cd3931f57ba6a176701bfa30';
export const BEFORE = '0000000000000000000000000000000000000000';
export const BRANCH = 'refs/heads/codex/t17-f936ae0-ubuntu-20261212';
const TREE = 'c5dbaafb63655e339c0dab0fecfec4a82d377547';
const INPUTS = 'ci/qualification-f936ae0';
let PRODUCT;
let HARNESS;
export function validateBuildPins(pins) {
  assert.equal(pins.format, 1);
  assert.equal(pins.status, 'PASS');
  assert.equal(pins.source_commit, SOURCE);
  assert.equal(pins.source_tree, TREE);
  assert.equal(pins.target, 'x86_64-unknown-linux-gnu');
  assert.equal(pins.native_build, true);
  assert.equal(pins.source_worktree_clean, true);
  assert.equal(pins.external_model_calls, 0);
  assert.equal(pins.paid_provider_calls, 0);
  assert.equal(pins.commands.length, 2);
  assert(pins.commands.every(item => item.exit_code === 0));
  for (const [kind, name, file, members] of [
    ['product', 'decision-browser-0.4.0-x86_64-unknown-linux-gnu', 'bin/decision-browser', 8],
    ['harness', 'decision-browser-product-matrix-f936ae02-x86_64-unknown-linux-gnu', 'bin/product_matrix', 5],
  ]) {
    const spec = pins[kind];
    assert.equal(spec.archive, name + '.tar.gz');
    assert.equal(spec.root, name);
    assert.equal(spec.file, file);
    assert.equal(spec.members, members);
    assert.match(spec.sha256, /^[0-9a-f]{64}$/);
    assert.match(spec.binary_sha256, /^[0-9a-f]{64}$/);
  }
  return pins;
}
function loadBuildPins(evidence) {
  const pins = validateBuildPins(JSON.parse(readFileSync(join(evidence, 'build-provenance.json'))));
  PRODUCT = pins.product;
  HARNESS = pins.harness;
  return pins;
}
const KEYS = ['TYPESAFE_API_KEY', 'OPENAI_API_KEY', 'OPENCODE_API_KEY'];
const REQUIRED_GATES = ['python-free', 'rustfmt', 'clippy', 'rust-tests', 'headed-background', 'node-tests', 'native-release', 'archive-smoke', 't17-lifecycle'];

function command(binary, args, options = {}) {
  return execFileSync(binary, args, { encoding: 'utf8', maxBuffer: 8 * 1024 * 1024, ...options }).trim();
}
function sha(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}
function save(path, value) {
  writeFileSync(path, JSON.stringify(value, null, 2) + '\n', { flag: 'wx', mode: 0o600 });
}
export function validateTrigger(env, event) {
  assert.equal(env.GITHUB_EVENT_NAME, 'push', 'event must be push');
  assert.equal(env.GITHUB_REF, BRANCH, 'wrong temporary branch');
  assert.equal(env.GITHUB_RUN_ATTEMPT, '1', 'workflow rerun is outside this native qualification');
  assert.equal(event.before, BEFORE, 'unexpected predecessor');
  assert.equal(event.after, env.GITHUB_SHA, 'event source differs');
  assert.equal(event.ref, BRANCH, 'event branch differs');
  assert.equal(event.forced, false, 'forced branch update is outside this run');
}
export function validateHost(host) {
  assert.equal(host.platform, 'linux');
  assert.equal(host.arch, 'x64');
  assert.equal(host.uname, 'x86_64');
  assert.equal(host.dpkg, 'amd64');
  assert.equal(host.runner_os, 'Linux');
  assert.equal(host.runner_arch, 'X64');
  assert.equal(host.runner_environment, 'github-hosted');
  assert.equal(host.os_id, 'ubuntu');
  assert.equal(host.os_version, '22.04');
}
export function validateMembers(names, types, spec) {
  assert.equal(names.length, spec.members, 'archive inventory differs');
  assert.equal(types.length, spec.members, 'archive metadata differs');
  assert.equal(new Set(names).size, names.length, 'duplicate archive member');
  for (const [index, name] of names.entries()) {
    const parts = name.replace(/\/$/, '').split('/');
    assert.equal(parts[0], spec.root, 'wrong archive root');
    assert(parts.every(part => part && part !== '..' && !part.startsWith('._')), 'unsafe archive path');
    assert(!name.startsWith('/') && !name.includes('\\'), 'unsafe archive path');
    assert(['-', 'd'].includes(types[index]), 'archive contains special member');
  }
  assert(names.includes(`${spec.root}/${spec.file}`), 'archive lacks executable');
}
function unpack(inputs, work, spec) {
  const archive = join(inputs, spec.archive);
  assert.equal(sha(readFileSync(archive)), spec.sha256, 'archive digest differs');
  const names = command('tar', ['-tzf', archive]).split('\n');
  const types = command('tar', ['-tvzf', archive]).split('\n').map(line => line[0]);
  validateMembers(names, types, spec);
  command('tar', ['-xzf', archive, '-C', work]);
  const binary = join(work, spec.root, spec.file);
  assert(lstatSync(binary).isFile() && !lstatSync(binary).isSymbolicLink());
  const bytes = readFileSync(binary);
  assert.equal(sha(bytes), spec.binary_sha256, 'executable digest differs');
  assert.equal(bytes.subarray(0, 6).toString('hex'), '7f454c460201', 'ELF class differs');
  assert.equal(bytes.subarray(18, 20).toString('hex'), '3e00', 'ELF architecture differs');
  assert(lstatSync(binary).mode & 0o100, 'executable mode missing');
  const metadata = JSON.parse(readFileSync(join(work, spec.root, 'manifest.json')));
  assert.equal(metadata.target, 'x86_64-unknown-linux-gnu');
  assert.equal(metadata.sha256, spec.binary_sha256);
  if (spec === HARNESS) {
    assert.equal(metadata.source_commit, SOURCE);
    assert.equal(metadata.matching_product_sha256, PRODUCT.binary_sha256);
  }
  return { path: realpathSync(binary), sha256: spec.binary_sha256, archive_sha256: spec.sha256 };
}
function sourceProof(root, ciSha) {
  const parents = command('git', ['rev-list', '--parents', '-n', '1', ciSha], { cwd: root }).split(' ');
  assert.deepEqual(parents, [ciSha, SOURCE], 'transport parent identities differ');
  assert.equal(command('git', ['rev-parse', `${SOURCE}^{tree}`], { cwd: root }), TREE);
  const paths = command('git', ['diff', '--name-only', SOURCE, ciSha], { cwd: root }).split('\n').filter(Boolean);
  assert(paths.length > 0);
  assert.deepEqual([...paths].sort(), [".github/workflows/t17-f936ae0.yml", "ci/qualification-f936ae0/inputs/baseline-v0.4.0.tar.gz", "ci/qualification-f936ae0/native/build-native.py", "ci/qualification-f936ae0/native/native-preflight.mjs", "ci/qualification-f936ae0/native/native-tests.sh", "ci/qualification-f936ae0/native/qualify.py", "ci/qualification-f936ae0/native/smoke-native-package.sh", "ci/qualification-f936ae0/native/t17-lifecycle.sh"], 'exact transport allowlist differs');
  const changes = command('git', ['diff', '--name-status', SOURCE, ciSha], { cwd: root }).split('\n');
  assert(changes.every(line => line.startsWith('A\t')), 'transport must only add files');
  command('git', ['diff', '--exit-code', ciSha, '--'], { cwd: root });
  const inventory = command('git', ['ls-tree', '-r', '--name-only', SOURCE], { cwd: root }).split('\n');
  assert.equal(inventory.length, 625, 'source inventory differs');
  return { source_commit: SOURCE, source_tree: TREE, ci_commit: ciSha, parents: parents.slice(1), source_file_count: inventory.length, transport_overlay: paths };
}
function prepare(root, evidence) {
  const event = JSON.parse(readFileSync(process.env.GITHUB_EVENT_PATH));
  validateTrigger(process.env, event);
  assert(KEYS.every(key => !process.env[key]), 'native qualification must have no provider credentials');
  const os = Object.fromEntries(readFileSync('/etc/os-release', 'utf8').trim().split('\n').map(line => {
    const separator = line.indexOf('=');
    return [line.slice(0, separator), line.slice(separator + 1).replace(/^"|"$/g, '')];
  }));
  const host = { platform: platform(), arch: arch(), uname: command('uname', ['-m']),
    dpkg: command('dpkg', ['--print-architecture']), runner_os: process.env.RUNNER_OS,
    runner_arch: process.env.RUNNER_ARCH, runner_environment: process.env.RUNNER_ENVIRONMENT,
    os_id: os.ID, os_version: os.VERSION_ID, kernel: command('uname', ['-srv']), node: process.version,
    image_os: process.env.ImageOS ?? null, image_version: process.env.ImageVersion ?? null };
  validateHost(host);
  const source = sourceProof(root, process.env.GITHUB_SHA);
  mkdirSync(evidence, { mode: 0o700 });
  const work = join(evidence, 'unpacked');
  mkdirSync(work, { mode: 0o700 });
  const nativeSource = join(process.env.RUNNER_TEMP, 'native-f936ae0-source');
  assert(!existsSync(nativeSource), 'native source output already exists');
  command('git', ['worktree', 'add', '--detach', nativeSource, SOURCE], { cwd: root });
  command('git', ['diff', '--exit-code', SOURCE, '--'], { cwd: nativeSource });
  const pythonRoot = '/opt/hostedtoolcache/Python';
  const pythonVersions = readdirSync(pythonRoot).filter(name => /^3\.12\.\d+$/.test(name))
    .sort((a, b) => Number(b.split('.')[2]) - Number(a.split('.')[2]));
  assert(pythonVersions.length > 0, 'preinstalled Python3.12 is required for the proven T17 runner');
  const python = join(pythonRoot, pythonVersions[0], 'x64/bin/python3');
  const pythonVersion = command(python, ['--version']);
  assert(/^Python 3\.12\.\d+$/.test(pythonVersion));
  save(join(evidence, 'native-source.json'), { host, source, native_source: nativeSource });
  const targetDir = join(process.env.RUNNER_TEMP, 'native-f936ae0-target');
  assert(!existsSync(targetDir), 'native build output already exists');
  const buildLog = openSync(join(evidence, 'build-driver.log'), 'wx', 0o600);
  try {
    execFileSync(python, [join(root, INPUTS, 'native/build-native.py'), '--source', nativeSource,
      '--evidence', evidence, '--target-dir', targetDir], { cwd: nativeSource,
      stdio: ['ignore', buildLog, buildLog], env: { ...process.env, RUSTUP_TOOLCHAIN: '1.100.0' } });
  } finally { closeSync(buildLog); }
  loadBuildPins(evidence);
  const builtInputs = join(evidence, 'inputs');
  const baseline = join(root, INPUTS, 'inputs/baseline-v0.4.0.tar.gz');
  assert.equal(sha(readFileSync(baseline)), '093c219e7e3d595abc5e0da7256e2037c8ea3ed985d67e3e37cf38b29318fae0');
  writeFileSync(join(builtInputs, 'baseline-v0.4.0.tar.gz'), readFileSync(baseline), {flag: 'wx', mode: 0o600});
  const product = unpack(builtInputs, work, PRODUCT);
  const harness = unpack(builtInputs, work, HARNESS);
  const expected = JSON.parse(readFileSync(join(root, 'fixtures/cases.json'))).cases.map(item => item.name);
  const actual = JSON.parse(command(harness.path, ['--list']));
  assert.deepEqual(actual, expected);
  assert.equal(actual.length, 21);
  assert.equal(command(product.path, ['--version']), 'decision-browser 0.4.0');
  const smoke = join(evidence, 'smoke-package');
  mkdirSync(smoke, { mode: 0o700 });
  writeFileSync(join(smoke, PRODUCT.archive), readFileSync(join(builtInputs, PRODUCT.archive)), { flag: 'wx', mode: 0o600 });
  writeFileSync(join(smoke, 'SHA256SUMS'), `${PRODUCT.sha256}  ${PRODUCT.archive}\n`, { flag: 'wx', mode: 0o600 });
  const chrome = command('sh', ['-c', 'command -v google-chrome || command -v google-chrome-stable || command -v chromium']);
  const chromeVersion = command(chrome, ['--version']);
  const t17Work = mkdtempSync('/tmp/df17-');

  save(join(evidence, 'native-preflight.json'), { status: 'PASS', host, source, native_source: nativeSource, product, harness,
    build_provenance_sha256: sha(readFileSync(join(evidence, 'build-provenance.json'))), cases: actual, chrome: { path: chrome, version: chromeVersion }, python: {path: python, version: pythonVersion},
    t17_work: t17Work, provider_calls: 0, provider_call_scope: 'external_model_routes',
    github: { run_id: process.env.GITHUB_RUN_ID, run_attempt: process.env.GITHUB_RUN_ATTEMPT,
      repository: process.env.GITHUB_REPOSITORY, event_before: event.before, event_after: event.after } });
  for (const [name, value] of Object.entries({ NATIVE_EVIDENCE: evidence, NATIVE_SOURCE: nativeSource, NATIVE_TRANSPORT_ROOT: root, NATIVE_T17_WORK: t17Work, NATIVE_T17_PYTHON: python, NATIVE_SMOKE_PACKAGE: smoke, DECISION_BROWSER_CHROME: chrome, CARGO_TARGET_DIR: targetDir, NATIVE_INPUTS: builtInputs, NATIVE_BUILD_PINS: join(evidence, 'build-provenance.json') })) {
    assert(!value.includes('\n') && !value.includes('\r'));
    appendFileSync(process.env.GITHUB_ENV, `${name}=${value}\n`);
  }
}
function finalize(root, evidence) {
  assert(existsSync(evidence), 'preflight evidence directory is absent');
  const gates = existsSync(join(evidence, 'gate-results.tsv')) ? readFileSync(join(evidence, 'gate-results.tsv'), 'utf8').trim().split('\n').filter(Boolean).map(line => {
    const [name, exit] = line.split('\t');
    return { name, exit_code: Number(exit) };
  }) : [];
  const preflightPath = join(evidence, 'native-preflight.json');
  const preflight = existsSync(preflightPath) ? JSON.parse(readFileSync(preflightPath)) : null;
  const t17Path = join(evidence, 't17/verification.json');
  const t17 = existsSync(t17Path) ? JSON.parse(readFileSync(t17Path)) : null;
  let sourceClean = false;
  if (preflight) {
    loadBuildPins(evidence);
    assert.equal(sha(readFileSync(join(evidence, 'build-provenance.json'))), preflight.build_provenance_sha256);
    command('git', ['diff', '--exit-code', SOURCE, '--'], { cwd: preflight.native_source });
    assert.equal(command('git', ['status', '--porcelain', '--untracked-files=no'], { cwd: preflight.native_source }), '');
    sourceClean = true;
    for (const spec of [PRODUCT, HARNESS]) {
      assert.equal(sha(readFileSync(join(evidence, 'inputs', spec.archive))), spec.sha256);
      assert.equal(sha(readFileSync(join(evidence, 'unpacked', spec.root, spec.file))), spec.binary_sha256);
    }
  }
  const t17Complete = !!preflight && t17?.status === 'PASS' && t17.source_commit === SOURCE
    && t17.package_sha256 === PRODUCT.sha256 && t17.binary_sha256 === PRODUCT.binary_sha256
    && t17.native_linux_execution === true && t17.external_model_calls === 0 && t17.paid_provider_calls === 0;
  const complete = sourceClean && t17Complete && gates.length === REQUIRED_GATES.length
    && gates.every((item, index) => item.name === REQUIRED_GATES[index] && item.exit_code === 0);
  const receipt = { status: complete ? 'PASS' : 'INCOMPLETE', source_commit: SOURCE,
    ci_commit: process.env.GITHUB_SHA, source_worktree_clean: sourceClean, test_source_patch: null, t17_lifecycle: t17Complete ? 'PASS' : 'INCOMPLETE', checked_at: new Date().toISOString(), gates,
    native_linux_amd64: existsSync(join(evidence, 'native-preflight.json')), provider_calls: 0,
    provider_call_scope: 'external_model_routes', local_t17_fixture_calls: t17?.installed_browser?.provider_calls ?? null,
    paid_matrix: 'not_started', real_client_T16: 'pending_user_availability' };
  save(join(evidence, 'native-verification.json'), receipt);
  const digests = [];
  function collect(directory) {
    for (const name of readdirSync(directory).sort()) {
      const path = join(directory, name);
      if (lstatSync(path).isDirectory()) collect(path);
      else if (lstatSync(path).isFile()) digests.push(`${sha(readFileSync(path))}  ${relative(evidence, path)}`);
    }
  }
  collect(evidence);
  writeFileSync(join(evidence, 'SHA256SUMS'), digests.join('\n') + '\n', { flag: 'wx', mode: 0o600 });
  console.log(JSON.stringify({ status: receipt.status, gates }));
  if (!complete) process.exitCode = 1;
}
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [mode, root, evidence] = process.argv.slice(2);
  if (mode === 'prepare') prepare(realpathSync(root), resolve(evidence));
  else if (mode === 'finalize') finalize(realpathSync(root), resolve(evidence));
  else throw new Error('expected prepare ROOT EVIDENCE or finalize ROOT EVIDENCE');
}
