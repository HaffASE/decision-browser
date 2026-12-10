"""Hosted CI orchestration only; the frozen launcher owns native case semantics."""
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

from ci_contract import CASES, PINS, SOURCE, TREE, VERSION, evidence_name, inventory, read, save, sha
from verify_source import verify as verify_source


HERE = Path(__file__).resolve().parent
PAYLOAD = HERE.parent
MARKER = 'T19_JEV_STEP_EVIDENCE_FINAL'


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


def run_suite(selected, root, workspace, chrome, env, invoke=command, safe=lambda: True):
    records, cases = [], []
    for name in CASES:
        output = root / 'cases' / name
        if chrome is None or not safe():
            cases.append({'case': name, 'native_attempts': 0, 'state': 'skipped', 'exit_code': None,
                          'reason': 'chrome_prerequisite_or_owned_process_cleanup_failed'})
        else:
            row = invoke(name, [sys.executable, '-B', PAYLOAD / 'launcher/run_native.py', '--case', name,
                '--evidence', output, '--chrome', chrome], root, workspace, env, 360)
            records.append(row)
            replay = invoke(name + '-replay', [sys.executable, '-B', PAYLOAD / 'launcher/verify_native.py',
                '--evidence', output, '--case', name, '--platform', selected], root, workspace, env, 45)
            records.append(replay)
            case = {'case': name, 'native_attempts': 1, 'state': row['state'], 'exit_code': row['exit_code'],
                    'replay_exit_code': replay['exit_code'], 'verified': passed(row) and passed(replay)}
            try:
                proof = read(output / 'verification.json')
                case['reported_native_status'] = proof['status']
                case['verified'] = case['verified'] and proof['status'] == 'PASS_NATIVE_JEV_STEP_CASE'
                case['verification_sha256'] = sha(output / 'verification.json')
            except (AssertionError, OSError, KeyError, TypeError, ValueError) as error:
                case['verified'] = False
                case['proof_error_class'] = type(error).__name__
            cases.append(case)
        (root / 'commands.json').write_text(json.dumps(records, indent=2) + '\n')
        (root / 'case-runs.json').write_text(json.dumps(cases, indent=2) + '\n')
    return cases


def replay_suite(selected, root, workspace, env, invoke=command):
    record = invoke('suite-replay', [sys.executable, '-B', PAYLOAD / 'launcher/verify_native.py',
        '--suite', root / 'cases', '--platform', selected], root, workspace, env, 45)
    commands = read(root / 'commands.json')
    commands.append(record)
    (root / 'commands.json').write_text(json.dumps(commands, indent=2) + '\n')
    result = {'exit_code': record['exit_code'], 'state': record['state'], 'verified': False}
    try:
        path = root / 'cases/suite-verification.json'
        proof = read(path)
        result.update(reported_status=proof['status'], verification_sha256=sha(path))
        result['verified'] = passed(record) and proof['status'] == 'PASS_NATIVE_JEV_STEP_SUITE'
    except (AssertionError, OSError, KeyError, TypeError, ValueError) as error:
        result['proof_error_class'] = type(error).__name__
    return result


def cleanup(runtime, identity):
    current = runtime.stat()
    assert not runtime.is_symlink() and runtime.parent == Path('/tmp').resolve() and runtime.name.startswith('jstep.')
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
        status['status'] = 'INCOMPLETE_HOSTED_JEV_STEP_CONTROLS'
    save(root / 'evidence-status.json', status)
    files = [p for p in sorted(root.rglob('*')) if p.is_file()]
    assert len(files) <= 1024 and sum(p.stat().st_size for p in files) <= 128 * 1024 * 1024
    (root / 'SHA256SUMS').write_text(''.join(sha(p) + '  ' + str(p.relative_to(root)) + '\n' for p in files))
    inventory(root)
    terminal = {'status': status['status'], 'platform': status['platform'],
                'evidence_status_sha256': sha(root / 'evidence-status.json'), 'inventory_sha256': sha(root / 'SHA256SUMS')}
    print(MARKER + ' ' + json.dumps(terminal, sort_keys=True), flush=True)
    return 0 if status['status'] == 'PASS_HOSTED_JEV_STEP_CONTROLS' else 1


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
    status = dict(host, status='INCOMPLETE_HOSTED_JEV_STEP_CONTROLS', native_case_attempts=0,
                  scored_t19_trials=0, full_T17=False, external_provider_calls=0, paid_calls=0)
    runtime = None
    try:
        child = {key: env[key] for key in ('PATH', 'HOME', 'TMPDIR', 'LANG', 'LC_ALL', 'GITHUB_WORKSPACE',
            'GITHUB_REPOSITORY', 'GITHUB_REF', 'GITHUB_EVENT_NAME', 'GITHUB_EVENT_PATH', 'GITHUB_SHA',
            'GITHUB_JOB', 'GITHUB_RUN_ID', 'GITHUB_RUN_ATTEMPT', 'RUNNER_OS', 'RUNNER_ARCH',
            'RUNNER_ENVIRONMENT', 'RUNNER_TEMP') if key in env}
        runtime = Path(tempfile.mkdtemp(prefix='jstep.', dir='/tmp')).resolve(strict=True)
        current = runtime.stat()
        owner = {'stat': [current.st_uid, current.st_dev, current.st_ino], 'github_run_id': host['github_run_id']}
        save(runtime / 'owner.json', owner)
        owner['marker_sha256'] = sha(runtime / 'owner.json')
        save(root / 'shared-runtime-owner.json', owner)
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
        cases = run_suite(selected, root, workspace, chrome, child, safe=lambda: not remaining(runtime))
        status['native_case_attempts'] = sum(row['native_attempts'] for row in cases)
        status['case_statuses'] = cases
        suite = replay_suite(selected, root, workspace, child)
        status['suite_replay'] = suite
        if len(cases) == 3 and all(row.get('verified') is True for row in cases) and suite['verified']:
            status['status'] = 'PASS_HOSTED_JEV_STEP_CONTROLS'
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
                status['status'] = 'INCOMPLETE_HOSTED_JEV_STEP_CONTROLS'
    return seal(root, status)


if __name__ == '__main__':
    raise SystemExit(main())
