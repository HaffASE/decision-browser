"""Hosted CI orchestration only; the frozen build/probe actors own candidate and native semantics."""
import argparse
import hashlib
import importlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import urllib.request

from ci_contract import CASES, FEATURE, PINS, SOURCE, TREE, VERSION, build_chain, command_chain, evidence_name, inventory, read, save, sha
from verify_source import verify as verify_source


HERE = Path(__file__).resolve().parent
PAYLOAD = HERE.parent
MARKER = 'T19_DB_INSTALLED_STEP_EVIDENCE_FINAL'


def sanitize(text, workspace):
    text = text.replace(str(workspace), '$GITHUB_WORKSPACE')
    return re.sub(r'/(?:Users|home)/(?!runner(?:/|$))[^/\s"\']+', '/build/user', text)


def command(name, args, root, workspace, env, timeout):
    record = {'name': name, 'attempts': 1, 'state': 'started', 'timeout_seconds': timeout,
              'argv': [sanitize(str(arg), workspace) for arg in args]}
    start = time.monotonic()
    try:
        with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
            process = subprocess.Popen([str(arg) for arg in args], cwd=workspace, env=env,
                stdin=subprocess.DEVNULL, stdout=out, stderr=err, start_new_session=True)
            record['pid'] = process.pid
            try:
                record['exit_code'] = process.wait(timeout=timeout)
                record['state'] = 'completed'
            except subprocess.TimeoutExpired:
                record['state'] = 'timed_out'
                os.killpg(process.pid, signal.SIGTERM)
                try:
                    process.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.wait(timeout=8)
                record['exit_code'] = process.returncode
            for stream, handle in [('stdout', out), ('stderr', err)]:
                handle.seek(0)
                original = handle.read(16 * 1024 * 1024 + 1)
                assert len(original) <= 16 * 1024 * 1024, 'command_log_bound'
                retained = sanitize(original.decode('utf-8', errors='replace'), workspace).encode()
                (root / (name + '.' + stream)).write_bytes(retained)
                record[stream] = {'original_sha256': hashlib.sha256(original).hexdigest(),
                    'retained_sha256': hashlib.sha256(retained).hexdigest(), 'sanitized': original != retained}
    except Exception as error:
        record.update(state='failed', exit_code=None, error_class=type(error).__name__)
    record['elapsed_seconds'] = time.monotonic() - start
    return record


def passed(record):
    return record['state'] == 'completed' and record['exit_code'] == 0


def prepare(selected, runtime, root, env):
    helper = importlib.import_module('prepare_chrome_' + selected)
    pin = PINS[selected]
    archive = runtime / ('chrome-' + selected + '.zip')
    opener = urllib.request.build_opener(helper.NoRedirect(), urllib.request.ProxyHandler({}))
    download = helper.download(archive, opener=opener)
    save(root / 'chrome-download.json', download)
    assert download['sha256'] == pin['archive_sha256'], 'official_chrome_archive_pin'
    extracted = helper.extract(archive, runtime / 'chrome')
    save(root / 'chrome-extraction.json', extracted)
    assert extracted['binary_sha256'] == pin['binary_sha256'], 'official_chrome_binary_pin'
    binary = Path(extracted['binary']).resolve(strict=True)
    assert binary.is_relative_to(runtime) and not binary.is_symlink()
    observed = subprocess.check_output([str(binary), '--version'], env=env, text=True, timeout=30).strip()
    assert observed == 'Google Chrome for Testing ' + VERSION
    save(root / 'chrome-input.json', {'version': VERSION, 'actual_version': observed, 'platform': selected,
         'archive_sha256': download['sha256'], 'binary_sha256': extracted['binary_sha256'],
         'tls_default_validation': True, 'sandbox_disabled': False, 'system_changes': False,
         'pins_checked_before_execution': True, 'archive_uploaded': False})
    return binary


def remaining(runtime):
    rows = subprocess.check_output(['ps', '-ax', '-o', 'pid=', '-o', 'command='], text=True)
    return [row.strip() for row in rows.splitlines() if str(runtime) in row]


def build_candidate(root, workspace, runtime, env, invoke=command):
    records = []
    build_evidence = root / 'build'
    build_evidence.mkdir(mode=0o700)
    source_archive = runtime / 'source.tar'
    source = runtime / 'preload-source'
    cargo_home = runtime / 'cargo'
    cargo_home.mkdir(mode=0o700)
    build_tmp = runtime / 'build-tmp'
    build_tmp.mkdir(mode=0o700)
    build_environment = dict(env, CARGO_HOME=str(cargo_home), TMPDIR=str(build_tmp),
                             RUSTUP_TOOLCHAIN='1.100.0', CARGO_NET_RETRY='2')
    steps = [
        ('source-archive', ['git', 'archive', '--format=tar', '--output', source_archive, SOURCE], 30),
        ('prepare-source', [sys.executable, '-B', PAYLOAD / 'build/prepare_source.py', '--source-archive', source_archive,
                           '--output', source, '--proof', build_evidence / 'preload-source-proof.json'], 60),
        ('cargo-fetch', ['cargo', 'fetch', '--locked', '--manifest-path', source / 'Cargo.toml',
                         '--target', 'x86_64-unknown-linux-gnu'], 180),
        ('build-candidate', [sys.executable, '-B', PAYLOAD / 'build/build_candidate.py', '--source-archive', source_archive,
                             '--output', runtime / 'candidate', '--target', 'x86_64-unknown-linux-gnu',
                             '--cargo-home', cargo_home, '--expected-rustc-version', '1.100.0'], 900),
    ]
    ready = True
    for name, args, timeout in steps:
        record = (invoke(name, args, root, workspace, build_environment, timeout) if ready else
                  {'name': name, 'attempts': 0, 'state': 'skipped', 'exit_code': None, 'reason': 'prior_build_prerequisite_failed'})
        records.append(record)
        ready = ready and passed(record)
        (root / 'commands.json').write_text(json.dumps(records, indent=2) + '\n')
    if source_archive.is_file():
        save(build_evidence / 'source-archive.json', {'source_commit': SOURCE, 'source_tree': TREE,
              'sha256': sha(source_archive), 'bytes': source_archive.stat().st_size, 'uploaded': False})
    candidate = runtime / 'candidate'
    if candidate.exists():
        omitted, retained = [], []
        for path in sorted(candidate.rglob('*')):
            assert not path.is_symlink(), 'candidate_evidence_symlink'
            if not path.is_file():
                continue
            name = path.relative_to(candidate)
            if path.suffix in ('.json', '.log', '.stdout', '.stderr', '.patch', '.txt') and path.stat().st_size <= 16 * 1024 * 1024:
                output = build_evidence / name
                output.parent.mkdir(parents=True, exist_ok=True)
                original = path.read_bytes()
                text = sanitize(original.decode('utf-8'), workspace).replace(str(runtime), '/build/owned')
                for key in ('HOME', 'RUSTUP_HOME', 'CARGO_HOME', 'TMPDIR'):
                    if env.get(key):
                        text = text.replace(env[key], '/build/' + key.lower())
                redacted = text.encode()
                with output.open('xb') as target:
                    target.write(redacted)
                retained.append({'path': str(name), 'original_sha256': hashlib.sha256(original).hexdigest(),
                                 'retained_sha256': hashlib.sha256(redacted).hexdigest(), 'sanitized': original != redacted})
            else:
                omitted.append({'path': str(name), 'bytes': path.stat().st_size, 'sha256': sha(path), 'uploaded': False})
        save(build_evidence / 'runtime-only-files.json', omitted)
        save(build_evidence / 'text-retention.json', retained)
    if not ready:
        return None, None
    proof_path = build_evidence / 'build.json'
    proof = read(proof_path)
    assert proof['status'] == 'PASS' and proof['source_commit'] == SOURCE and proof['source_tree'] == TREE
    assert proof['benchmark_feature']['name'] == FEATURE and proof['benchmark_feature']['enabled'] is True
    assert proof['benchmark_feature']['default'] is False and proof['smoke_pass'] is True
    assert proof['archive_filename'] == 'decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz'
    archive = candidate / 'candidate' / proof['archive_filename']
    assert archive.is_file() and not archive.is_symlink() and sha(archive) == proof['archive_sha256']
    assert proof['benchmark_feature']['patch_sha256'] == read(build_evidence / 'preload-source-proof.json')['patch_sha256']
    return archive, proof_path


def observer(root, workspace, runtime, env, invoke=command):
    environment = {key: env[key] for key in ('PATH', 'LANG', 'LC_ALL') if key in env}
    for name in ('observer-home', 'observer-config', 'observer-tmp'):
        (runtime / name).mkdir(mode=0o700)
    environment.update(HOME=str(runtime / 'observer-home'), XDG_CONFIG_HOME=str(runtime / 'observer-config'),
                       TMPDIR=str(runtime / 'observer-tmp'), PIP_NO_INPUT='1', PIP_CONFIG_FILE='/dev/null')
    python = runtime / 'observer/bin/python'
    records = read(root / 'commands.json')
    ready = True
    for name, args, timeout in [
        ('observer-venv', [sys.executable, '-m', 'venv', runtime / 'observer'], 60),
        ('observer-install', [python, '-m', 'pip', '--isolated', '--disable-pip-version-check', 'install',
          '--index-url', 'https://pypi.org/simple', '--require-hashes', '--only-binary=:all:', '--no-deps', '--no-cache-dir',
          '--report', root / 'observer-install.json', '-r', PAYLOAD / 'probe/db_websockets_requirements.txt'], 120),
    ]:
        record = (invoke(name, args, root, workspace, environment, timeout) if ready else
                  {'name': name, 'attempts': 0, 'state': 'skipped', 'exit_code': None, 'reason': 'observer_venv_failed'})
        records.append(record)
        ready = ready and passed(record)
        (root / 'commands.json').write_text(json.dumps(records, indent=2) + '\n')
    return python if ready else None


def run_suite(selected, root, workspace, chrome, env, *, archive, package_proof, probe_python,
              invoke=command, safe=lambda: True):
    records = read(root / 'commands.json') if (root / 'commands.json').is_file() else []
    cases = []
    for name in CASES:
        output = root / 'cases' / name
        if any(item is None for item in (chrome, archive, package_proof, probe_python)) or not safe():
            cases.append({'case': name, 'native_attempts': 0, 'state': 'skipped', 'exit_code': None,
                          'reason': 'candidate_observer_chrome_or_owned_cleanup_prerequisite_failed'})
        else:
            row = invoke(name, [probe_python, '-B', PAYLOAD / 'probe/run_installed.py', '--case', name,
                '--evidence', output, '--chrome', chrome, '--archive', archive, '--package-proof', package_proof],
                root, workspace, env, 180)
            records.append(row)
            replay = invoke(name + '-replay', [probe_python, '-B', PAYLOAD / 'probe/verify_installed.py',
                '--evidence', output, '--case', name], root, workspace, env, 30)
            records.append(replay)
            case = {'case': name, 'native_attempts': 1, 'state': row['state'], 'exit_code': row['exit_code'],
                    'replay_exit_code': replay['exit_code'], 'verified': passed(row) and passed(replay)}
            try:
                proof = read(output / 'verification.json')
                case['reported_native_status'] = proof['status']
                case['verified'] = case['verified'] and proof['status'] == 'PASS_NATIVE_INSTALLED_DB_STEP_CASE'
                case['verification_sha256'] = sha(output / 'verification.json')
            except (AssertionError, OSError, KeyError, TypeError, ValueError) as error:
                case['verified'] = False
                case['proof_error_class'] = type(error).__name__
            cases.append(case)
        (root / 'commands.json').write_text(json.dumps(records, indent=2) + '\n')
        (root / 'case-runs.json').write_text(json.dumps(cases, indent=2) + '\n')
    return cases


def replay_suite(selected, root, workspace, env, probe_python=None, invoke=command):
    record = invoke('suite-replay', [probe_python or sys.executable, '-B', PAYLOAD / 'probe/verify_installed.py',
        '--suite', root / 'cases'], root, workspace, env, 45)
    commands = read(root / 'commands.json')
    commands.append(record)
    (root / 'commands.json').write_text(json.dumps(commands, indent=2) + '\n')
    result = {'exit_code': record['exit_code'], 'state': record['state'], 'verified': False}
    try:
        path = root / 'cases/suite-verification.json'
        proof = read(path)
        result.update(reported_status=proof['status'], verification_sha256=sha(path))
        result['verified'] = passed(record) and proof['status'] == 'PASS_NATIVE_INSTALLED_DB_STEP_SUITE'
    except (AssertionError, OSError, KeyError, TypeError, ValueError) as error:
        result['proof_error_class'] = type(error).__name__
    return result


def cleanup(runtime, identity):
    current = runtime.stat()
    assert not runtime.is_symlink() and runtime.parent == Path('/tmp').resolve() and runtime.name.startswith('dbstep.')
    assert [current.st_uid, current.st_dev, current.st_ino] == identity['stat']
    assert sha(runtime / 'owner.json') == identity['marker_sha256']
    processes = remaining(runtime)
    if not processes:
        shutil.rmtree(runtime)
    return {'owner_identity_verified': True, 'remaining_owned_processes': processes,
            'runtime_removed': not runtime.exists(), 'archives_uploaded': False}


def seal(root, status):
    excluded, changed = [], []
    for path in sorted(root.rglob('*')):
        if path.name in ('SHA256SUMS', 'evidence-status.json') and path.parent == root:
            continue
        name = str(path.relative_to(root))
        if path.is_symlink():
            excluded.append({'path': name, 'reason': 'symlink'})
            path.unlink()
        elif path.is_file():
            data = path.read_bytes()
            binary = path.suffix.lower() in ('.zip', '.whl', '.tgz', '.gz', '.tar', '.exe', '.dylib')
            binary = binary or data[:4] in (b'\x7fELF', b'PK\x03\x04', bytes.fromhex('cffaedfe'), bytes.fromhex('cafebabe'))
            if binary or len(data) > 16 * 1024 * 1024:
                excluded.append({'path': name, 'sha256': hashlib.sha256(data).hexdigest(), 'reason': 'binary_archive_or_size'})
                path.unlink()
                continue
            try:
                text = data.decode('utf-8')
                retained = re.sub(r'/(?:Users|home)/(?!runner(?:/|$))[^/\s"\']+', '/build/user', text).encode()
                if retained != data:
                    changed.append({'path': name, 'original_sha256': hashlib.sha256(data).hexdigest(),
                                    'retained_sha256': hashlib.sha256(retained).hexdigest()})
                    path.write_bytes(retained)
            except UnicodeDecodeError:
                excluded.append({'path': name, 'sha256': hashlib.sha256(data).hexdigest(), 'reason': 'non_text'})
                path.unlink()
    status['hygiene'] = {'excluded': excluded, 'private_path_redactions': changed}
    # Any post-verification redaction could alter bound native evidence. Keep it incomplete.
    if excluded or changed:
        status['status'] = 'INCOMPLETE_HOSTED_INSTALLED_DB_STEP_CONTROLS'
    save(root / 'evidence-status.json', status)
    files = [p for p in sorted(root.rglob('*')) if p.is_file()]
    assert len(files) <= 1024 and sum(p.stat().st_size for p in files) <= 128 * 1024 * 1024
    (root / 'SHA256SUMS').write_text(''.join(sha(p) + '  ' + str(p.relative_to(root)) + '\n' for p in files))
    inventory(root)
    terminal = {'status': status['status'], 'platform': status['platform'],
                'evidence_status_sha256': sha(root / 'evidence-status.json'), 'inventory_sha256': sha(root / 'SHA256SUMS')}
    print(MARKER + ' ' + json.dumps(terminal, sort_keys=True), flush=True)
    return 0 if status['status'] == 'PASS_HOSTED_INSTALLED_DB_STEP_CONTROLS' else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--platform', required=True, choices=PINS)
    args = parser.parse_args()
    selected, env = args.platform, os.environ
    workspace = Path(env['GITHUB_WORKSPACE']).resolve(strict=True)
    guard = verify_source(workspace, selected)
    assert platform.python_version() == '3.13.5' and not env.get('GH_TOKEN') and not env.get('GITHUB_TOKEN')
    root = workspace / evidence_name(selected)
    root.mkdir(mode=0o700)
    (root / 'cases').mkdir(mode=0o700)
    host = {'platform': selected, 'job': PINS[selected]['job'], 'system': platform.system(), 'machine': platform.machine(),
            'python': platform.python_version(), 'github_run_id': int(env['GITHUB_RUN_ID']), 'github_sha': env['GITHUB_SHA'],
            'run_attempt': 1, 'source_commit': SOURCE, 'source_tree': TREE}
    save(root / 'run-started.json', host)
    save(root / 'source-guard.json', guard)
    status = dict(host, status='INCOMPLETE_HOSTED_INSTALLED_DB_STEP_CONTROLS', native_case_attempts=0,
                  scored_t19_trials=0, full_T17=False, external_provider_calls=0, paid_calls=0)
    runtime = None
    try:
        child = {key: env[key] for key in ('PATH', 'HOME', 'TMPDIR', 'LANG', 'LC_ALL', 'GITHUB_WORKSPACE',
            'GITHUB_REPOSITORY', 'GITHUB_REF', 'GITHUB_EVENT_NAME', 'GITHUB_EVENT_PATH', 'GITHUB_SHA',
            'GITHUB_JOB', 'GITHUB_RUN_ID', 'GITHUB_RUN_ATTEMPT', 'RUNNER_OS', 'RUNNER_ARCH',
            'RUNNER_ENVIRONMENT', 'RUNNER_TEMP', 'RUSTUP_HOME', 'CARGO_HOME') if key in env}
        runtime = Path(tempfile.mkdtemp(prefix='dbstep.', dir='/tmp')).resolve(strict=True)
        current = runtime.stat()
        owner = {'stat': [current.st_uid, current.st_dev, current.st_ino], 'github_run_id': host['github_run_id']}
        save(runtime / 'owner.json', owner)
        owner['marker_sha256'] = sha(runtime / 'owner.json')
        save(root / 'shared-runtime-owner.json', owner)
        archive = package_proof = None
        try:
            archive, package_proof = build_candidate(root, workspace, runtime, child)
            if archive is not None:
                build_chain(root / 'build')
        except Exception as error:
            archive = package_proof = None
            save(root / 'build-error.json', {'error_class': type(error).__name__})
        if not (root / 'commands.json').exists():
            save(root / 'commands.json', [])
        probe_python = observer(root, workspace, runtime, child)
        chrome = None
        def preparation_elapsed(_signum, _frame):
            raise TimeoutError('owned_chrome_preparation_300_seconds')

        previous_handler = signal.signal(signal.SIGALRM, preparation_elapsed)
        signal.alarm(300)
        try:
            chrome = prepare(selected, runtime, root, child)
        except Exception as error:
            save(root / 'chrome-error.json', {'error_class': type(error).__name__})
        finally:
            signal.alarm(0)
            signal.signal(signal.SIGALRM, previous_handler)
        cases = run_suite(selected, root, workspace, chrome, child, archive=archive, package_proof=package_proof,
                          probe_python=probe_python, safe=lambda: not remaining(runtime))
        status['native_case_attempts'] = sum(row['native_attempts'] for row in cases)
        status['case_statuses'] = cases
        suite = replay_suite(selected, root, workspace, child, probe_python=probe_python)
        status['suite_replay'] = suite
        if len(cases) == 2 and all(row.get('verified') is True for row in cases) and suite['verified']:
            command_chain(root)
            status['status'] = 'PASS_HOSTED_INSTALLED_DB_STEP_CONTROLS'
    except Exception as error:
        save(root / 'original-envelope-error.json', {'error_class': type(error).__name__})
    finally:
        if runtime is not None:
            try:
                result = cleanup(runtime, owner)
            except Exception as error:
                result = {'owner_identity_verified': False, 'runtime_removed': False,
                          'remaining_owned_processes': [], 'error_class': type(error).__name__}
            save(root / 'shared-cleanup.json', result)
            if not result['runtime_removed']:
                status['status'] = 'INCOMPLETE_HOSTED_INSTALLED_DB_STEP_CONTROLS'
    return seal(root, status)


if __name__ == '__main__':
    raise SystemExit(main())
