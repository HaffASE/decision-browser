import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { appendFileSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, realpathSync, writeFileSync } from 'node:fs';
import { arch, platform } from 'node:os';
import { join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const SOURCE = '0f150980431603ca6b3e8363e4894b2d0c6c9070';
export const BEFORE = '25980a4fb5de141ef88d5d9b0a1702e4517e5ebb';
export const BRANCH = 'refs/heads/codex/t15-t18-linux-8ff5f14-20261207';
const TREE = 'c11552cfd54dd933c05bc4be29aba14b93d469d3';
const INPUTS = 'ci/qualification-0f15098';
const PRODUCT = {
  archive: 'decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz',
  sha256: 'f586bf65d2ec89db27afe61abbf56fd5e877909c1fce23b63ce4d201d439d437',
  root: 'decision-browser-0.4.0-x86_64-unknown-linux-gnu',
  file: 'bin/decision-browser',
  binary_sha256: 'af9be9d1f8ff133ca97adb872883d6488d98989043f69e1d23f2591806b721c1',
  members: 8,
};
const HARNESS = {
  archive: 'decision-browser-product-matrix-0f150980-x86_64-unknown-linux-gnu.tar.gz',
  sha256: 'e3aaa57a53e6ec37525f9883057a20a35027caaff49211f009d418053b70030b',
  root: 'decision-browser-product-matrix-0f150980-x86_64-unknown-linux-gnu',
  file: 'bin/product_matrix',
  binary_sha256: '2c3e8bb7cafaf65cb54d2e9529ab06f366accce7c799f3b03434183130d23ffc',
  members: 5,
};
export const TEST_PATCH = {
  file: 'src/matrix_browser.rs',
  path: 'ci/qualification-0f15098/native/linux-test-only.patch',
  sha256: '92e1470f53779513c9f28c88fb06338e2ae3e89d6e1eca068270251924afd300',
  original_sha256: '3a189de660e31aa61b91366f6216c937a665f15bbbb7168dfb68f4a613b04c7b',
  patched_sha256: 'd6d3a9bd7fc9f55062eaf0e85b36f6c0cfbd2fe749bca4fcaa38adb86977b101',
  scope: '#[cfg(test)] / #[cfg(target_os = \"linux\")] check_headed_background_counter',
  change: 'Add the absent Option<&FormActionPrecondition> None argument in the existing Linux test call',
  compiler_diagnostic: 'E0061 at src/matrix_browser.rs:4157 in native run 47912880609',
};
const KEYS = ['TYPESAFE_API_KEY', 'OPENAI_API_KEY', 'OPENCODE_API_KEY'];
const REQUIRED_GATES = ['python-free', 'rustfmt', 'clippy', 'rust-tests', 'headed-background', 'node-tests', 'native-release', 'archive-smoke'];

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
function unpack(root, work, spec) {
  const archive = join(root, INPUTS, 'linux', spec.archive);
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
  assert.deepEqual(parents, [ciSha, BEFORE, SOURCE], 'transport parent identities differ');
  assert.equal(command('git', ['rev-parse', `${SOURCE}^{tree}`], { cwd: root }), TREE);
  const paths = command('git', ['diff', '--name-only', SOURCE, ciSha], { cwd: root }).split('\n').filter(Boolean);
  assert(paths.length > 0);
  for (const path of paths) {
    assert(path === '.github/workflows/t15-t18-candidate-ci.yml' || path.startsWith(INPUTS + '/'), 'source differs outside transport overlay');
  }
  command('git', ['diff', '--exit-code', ciSha, '--'], { cwd: root });
  const inventory = command('git', ['ls-tree', '-r', '--name-only', SOURCE], { cwd: root }).split('\n');
  assert.equal(inventory.length, 624, 'source inventory differs');
  return { source_commit: SOURCE, source_tree: TREE, ci_commit: ciSha, parents: parents.slice(1), source_file_count: inventory.length, transport_overlay: paths };
}
export function applyLinuxTestPatch(root, nativeSource, evidence) {
  const patchPath = join(root, TEST_PATCH.path);
  const sourcePath = join(nativeSource, TEST_PATCH.file);
  const patch = readFileSync(patchPath);
  assert.equal(sha(patch), TEST_PATCH.sha256, 'test patch identity differs');
  assert.equal(sha(readFileSync(sourcePath)), TEST_PATCH.original_sha256, 'test source is not exact candidate');
  command('git', ['diff', '--exit-code', SOURCE, '--'], { cwd: nativeSource });
  command('git', ['apply', '--check', '--', patchPath], { cwd: nativeSource });
  command('git', ['apply', '--', patchPath], { cwd: nativeSource });
  assert.equal(sha(readFileSync(sourcePath)), TEST_PATCH.patched_sha256, 'patched test source differs');
  assert.equal(command('git', ['diff', '--name-only', SOURCE, '--'], { cwd: nativeSource }), TEST_PATCH.file);
  assert.equal(command('git', ['diff', '--numstat', SOURCE, '--'], { cwd: nativeSource }), `1\t1\t${TEST_PATCH.file}`);
  writeFileSync(join(evidence, 'linux-test-only.patch'), patch, { flag: 'wx', mode: 0o600 });
  const receipt = { ...TEST_PATCH, native_source: nativeSource, candidate_source_commit: SOURCE,
    apply_check: 'PASS', changed_paths: [TEST_PATCH.file], inserted_lines: 1, removed_lines: 1,
    frozen_product_archive_changed: false, frozen_harness_archive_changed: false };
  save(join(evidence, 'linux-test-patch.json'), receipt);
  return receipt;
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
  const nativeSource = join(process.env.RUNNER_TEMP, 'native-0f15098-source');
  assert(!existsSync(nativeSource), 'native source output already exists');
  command('git', ['worktree', 'add', '--detach', nativeSource, SOURCE], { cwd: root });
  command('git', ['diff', '--exit-code', SOURCE, '--'], { cwd: nativeSource });
  const testPatch = applyLinuxTestPatch(root, nativeSource, evidence);
  const product = unpack(root, work, PRODUCT);
  const harness = unpack(root, work, HARNESS);
  const expected = JSON.parse(readFileSync(join(root, 'fixtures/cases.json'))).cases.map(item => item.name);
  const actual = JSON.parse(command(harness.path, ['--list']));
  assert.deepEqual(actual, expected);
  assert.equal(actual.length, 21);
  assert.equal(command(product.path, ['--version']), 'decision-browser 0.4.0');
  const smoke = join(evidence, 'smoke-package');
  mkdirSync(smoke, { mode: 0o700 });
  writeFileSync(join(smoke, PRODUCT.archive), readFileSync(join(root, INPUTS, 'linux', PRODUCT.archive)), { flag: 'wx', mode: 0o600 });
  writeFileSync(join(smoke, 'SHA256SUMS'), `${PRODUCT.sha256}  ${PRODUCT.archive}\n`, { flag: 'wx', mode: 0o600 });
  const chrome = command('sh', ['-c', 'command -v google-chrome || command -v google-chrome-stable || command -v chromium']);
  const chromeVersion = command(chrome, ['--version']);
  save(join(evidence, 'native-preflight.json'), { status: 'PASS', host, source, native_source: nativeSource, test_source_patch: testPatch, product, harness,
    cases: actual, chrome: { path: chrome, version: chromeVersion }, provider_calls: 0,
    github: { run_id: process.env.GITHUB_RUN_ID, run_attempt: process.env.GITHUB_RUN_ATTEMPT,
      repository: process.env.GITHUB_REPOSITORY, event_before: event.before, event_after: event.after } });
  for (const [name, value] of Object.entries({ NATIVE_EVIDENCE: evidence, NATIVE_SOURCE: nativeSource, NATIVE_SMOKE_PACKAGE: smoke, DECISION_BROWSER_CHROME: chrome })) {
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
  const patchReceiptPath = join(evidence, 'linux-test-patch.json');
  const testPatch = existsSync(patchReceiptPath) ? JSON.parse(readFileSync(patchReceiptPath)) : null;
  if (testPatch) {
    assert.equal(testPatch.sha256, TEST_PATCH.sha256);
    assert.equal(sha(readFileSync(join(evidence, 'linux-test-only.patch'))), TEST_PATCH.sha256);
    assert.equal(sha(readFileSync(join(testPatch.native_source, TEST_PATCH.file))), TEST_PATCH.patched_sha256);
    assert.equal(command('git', ['diff', '--name-only', SOURCE, '--'], { cwd: testPatch.native_source }), TEST_PATCH.file);
    for (const spec of [PRODUCT, HARNESS]) {
      assert.equal(sha(readFileSync(join(root, INPUTS, 'linux', spec.archive))), spec.sha256);
      assert.equal(sha(readFileSync(join(evidence, 'unpacked', spec.root, spec.file))), spec.binary_sha256);
    }
  }
  const complete = Boolean(testPatch) && gates.length === REQUIRED_GATES.length
    && gates.every((item, index) => item.name === REQUIRED_GATES[index] && item.exit_code === 0);
  const receipt = { status: complete ? 'PASS' : 'INCOMPLETE', source_commit: SOURCE,
    ci_commit: process.env.GITHUB_SHA, checked_at: new Date().toISOString(), gates,
    test_source_patch: testPatch,
    native_linux_amd64: existsSync(join(evidence, 'native-preflight.json')), provider_calls: 0,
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
