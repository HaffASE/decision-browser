import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { lstatSync, mkdirSync, readdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { machine, release } from 'node:os';
import { join } from 'node:path';

const e = process.env;
const linux = e.HOST_OS === 'linux';
const host = linux ? 'linux' : 'macos';
const target = linux ? 'x86_64-unknown-linux-gnu' : 'aarch64-apple-darwin';
const arch = linux ? 'x86_64' : 'aarch64';
const work = join(e.RUNNER_TEMP, 'qualification');
const evidence = join(work, 'evidence');
const output = join(evidence, host);
const linuxReceipt = join(work, 'previous/linux/receipt.json');
const wrapper = realpathSync('scripts/t15-qualification.mjs');
const env = { PATH: e.PATH, HOME: e.HOME, DECISION_BROWSER_CHROME: e.DECISION_BROWSER_CHROME };
const run = (cmd, args) => execFileSync(cmd, args, { env, encoding: 'utf8' }).trim();
const sha = b => createHash('sha256').update(b).digest('hex');
const asset = path => ({ path: realpathSync(path), sha256: sha(readFileSync(path)) });
const json = path => JSON.parse(readFileSync(path, 'utf8'));
const save = (path, value) => writeFileSync(path, JSON.stringify(value, null, 2) + '\n', { flag: 'wx', mode: 0o600 });
const manifestPath = join(work, 'manifest.json');
const routes = {
  jev: { model: 'jev-latest', endpoint: 'https://api.typesafe.ai/v1/systemone' },
  luna: { model: 'gpt-6-luna', endpoint: 'https://api.openai.com/v1/decisions' },
  gemini: { model: 'gemini-decision-1', endpoint: 'https://opencode.ai/inference/systemone/v1/systemone' },
};
function prepare() {
  assert.equal(e.HOST_OS, host);
  assert.equal(process.platform, linux ? 'linux' : 'darwin');
  assert.equal(machine(), linux ? 'x86_64' : 'arm64');
  assert.equal(run('git', ['rev-parse', 'HEAD']), e.SOURCE_SHA);
  assert.equal(run('git', ['status', '--porcelain', '--untracked-files=no']), '');
  mkdirSync(work, { mode: 0o700 });
  mkdirSync(evidence, { mode: 0o700 });
  if (!linux) {
    const previous = join(e.RUNNER_TEMP, 'input/linux.tar.gz');
    assert.equal(asset(previous).sha256, e.LINUX_TRANSFER_SHA);
    mkdirSync(join(work, 'previous'));
    run('tar', ['-xzf', previous, '-C', join(work, 'previous')]);
    assert.equal(json(linuxReceipt).completeness, 'COMPLETE');
    assert.equal(json(linuxReceipt).stop_reason, null);
  }
  const bundle = 'decision-browser-1.0.0-' + target;
  const archive = asset(join(e.RUNNER_TEMP, 'native/native-candidate', bundle + '.tar.gz'));
  assert.equal(archive.sha256, e.ARCHIVE_SHA);
  run('tar', ['-xzf', archive.path, '-C', work, bundle + '/bin/decision-browser']);
  const product = asset(join(work, bundle, 'bin/decision-browser'));
  assert.equal(product.sha256, e.BINARY_SHA);
  assert.equal(run(product.path, ['--version']), 'decision-browser 1.0.0');
  const probe = JSON.parse(run(product.path, ['probe-browser']));
  assert.equal(probe.status, 'verified');
  const harness = asset('target/release/examples/product_matrix');
  const cases = json('fixtures/cases.json').cases;
  assert.equal(cases.length, 21);
  assert.equal(cases.reduce((n, c) => n + c.max_provider_calls, 0), 312);
  assert.deepEqual(JSON.parse(run(harness.path, ['--list'])), cases.map(c => c.name));
  save(manifestPath, {
    schema_version: 1, source_commit: e.SOURCE_SHA, campaign_id: 'candidate-' + e.GITHUB_RUN_ID,
    platform: host, architecture: arch, product, harness, package: archive,
    fixtures: { cases: asset('fixtures/cases.json'), workflows: asset('fixtures/workflows.html') },
    route_configuration: routes, wrapper_sha256: asset(wrapper).sha256,
  });
  save(join(evidence, host+'-host.json'), {
    candidate: e.SOURCE_SHA, transport: e.GITHUB_SHA, verify: e.VERIFY_RUN_ID, workflow: e.GITHUB_RUN_ID,
    artifact: e.NATIVE_NAME, machine: machine(), release: release(), probe,
    chrome: run(env.DECISION_BROWSER_CHROME, ['--version']), node: process.version,
  });
}
function campaign() {
  const keys = ['TYPESAFE_API_KEY', 'OPENAI_API_KEY', 'OPENCODE_API_KEY'];
  const secrets = keys.map(key => e[key]);
  assert(secrets.every(x => x && x.trim().length > 0));
  const args = ['run', '--manifest', manifestPath, '--output', output];
  if (!linux) args.push('--linux-receipt', linuxReceipt);
  function invoke(label, args, childEnv) {
    const call = spawnSync(process.execPath, [wrapper, ...args], { env: childEnv, stdio: ['ignore', 'pipe', 'pipe'] });
    for (const stream of ['stdout', 'stderr']) {
      writeFileSync(join(evidence, label + '.' + stream), call[stream] ?? '', { flag: 'wx' });
    }
    save(join(evidence, label + '.exit.json'), { status: call.status, signal: call.signal });
    return call.status;
  }
  const status = invoke(host, args, { ...env, ...Object.fromEntries(keys.map(key => [key, e[key]])) });
  const receipt = join(output, 'receipt.json');
  const merged = join(evidence, 'merged.json');
  const combined = !linux && [0, 1].includes(status)
    ? invoke('merge', ['merge', '--linux', linuxReceipt, '--macos', receipt, '--output', merged], env) : null;
  // Fail closed before staging any output, including the wrapper's own stdout and stderr.
  const blacklist = secrets.flatMap(k => [k, encodeURIComponent(k), JSON.stringify(k).slice(1,-1),
    Buffer.from(k).toString('base64'), Buffer.from(k).toString('base64url')]);
  function scan(path) {
    const info = lstatSync(path);
    assert(!blacklist.some(s => path.includes(s)));
    if (info.isDirectory()) return readdirSync(path).forEach(leaf => scan(join(path, leaf)));
    assert(info.isFile() && info.nlink === 1);
    const contents = readFileSync(path);
    assert(!blacklist.some(s => contents.includes(s)));
  }
  scan(evidence);
  const file = join(work, host + '.tar.gz');
  execFileSync('tar', ['-czf', file, '-C', evidence, ...readdirSync(evidence)], { env: { ...env, COPYFILE_DISABLE: '1' } });
  writeFileSync(e.GITHUB_OUTPUT, 'archive=' + file + '\nsha=' + asset(file).sha256 + '\n', { flag: 'a' });
  assert([0,1].includes(status));
  const result = json(receipt);
  assert.equal(result.completeness, 'COMPLETE');
  assert.equal(result.stop_reason, null);
  assert.equal(result.counters.structurally_complete_records, 63);
  assert(Object.values(result.counters.provider_calls).every(n => n <= 312));
  console.log(host, result.counters.confirmed_first_attempts, 'confirmed / 63');
  // Semantic misses permit the other platform, but the final qualification must reflect them.
  if (!linux) {
    assert([0,1].includes(combined));
    const total = json(merged);
    console.log(total.qualification, total.counters.confirmed_first_attempts, 'confirmed / 126');
    assert.equal(total.completeness, 'COMPLETE');
    process.exitCode = combined;
  }
}
if (process.argv[2] === 'prepare') prepare();
else if (process.argv[2] === 'run') {
  try { campaign(); } catch { console.error('Qualification stopped. Check only the scanned evidence if available.'); process.exitCode = 2; }
} else throw new Error('Expected prepare or run');
