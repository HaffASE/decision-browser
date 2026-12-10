#!/usr/bin/env python3
"""Separate bounded Gemini Products diagnosis; no T15 or T18 scoring."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import stat
import subprocess
import tempfile
import time
from datetime import datetime, timezone
from urllib.parse import urlsplit

COMMIT = '5969209168771e1a389ff9df3363f4e8e0fc5c68'
WRAPPER = '81c2887288c9d838b640d7544bc416bb48a73fab9696a5db63fca3ae84ed1894'
ASSET_HASHES = {'macos': {'package': '3f4503fe00033f8ffab84b99f62d66b011abb2754a9eb0365a0b57d6a6a1fcc3', 'product': 'cf7ea5ea80f8506b51f10c025b22042a7a95622e20cb0fd3a2e6170d60e96681', 'harness': 'fd6f0997ee89282a3f95b4285e09254a10c2d170ce1faf19da567261d9d82c89'}}
FIXTURES = {'cases': '15d593fb5d0789bb9b69cf0fdfeae02b47a13b67b66b6f335b911f6238223b8e',
            'workflows': 'c2a24e876e6d99b0c417792c47027f6f00a7e6eca73b71ef8706e1727f0e2503'}
ROUTES = {'gemini': {'model': 'gemini-decision-1', 'endpoint': 'https://opencode.ai/inference/systemone/v1/systemone'}}
KEYS = {'gemini': 'OPENCODE_API_KEY'}
HASH = re.compile(r'[a-f0-9]{64}\Z')
CASE = 'public_google_products'
START = 'https://about.google/'
DESTINATION = START + 'products/'
MAX_BYTES = 32 * 1024 * 1024
SEMANTIC_ERROR = b'one or more product scenarios were not confirmed'


class Invalid(Exception):
    pass


def require(condition, reason):
    if not condition:
        raise Invalid(reason)


def sha(content):
    return hashlib.sha256(content).hexdigest()


def now():
    return datetime.now(timezone.utc).isoformat()


def read(path):
    path = Path(path)
    require(path.stat().st_size <= MAX_BYTES, 'evidence_file_too_large')
    return path.read_bytes()


def save(path, value):
    with Path(path).open('xb') as handle:
        os.chmod(path, 0o600)
        handle.write((json.dumps(value, indent=2, sort_keys=True) + '\n').encode())


def asset(value, executable=False):
    require(isinstance(value, dict) and set(value) == {'path', 'sha256'}, 'invalid_asset_identity')
    path = Path(value['path'])
    require(path.is_absolute() and path.resolve(strict=True) == path and not path.is_symlink(), 'noncanonical_asset')
    require(path.is_file() and HASH.fullmatch(value['sha256']) and sha(read(path)) == value['sha256'], 'asset_digest_mismatch')
    if executable:
        require(os.access(path, os.X_OK), 'asset_not_executable')
    return path


def host():
    system = {'Darwin': 'macos', 'Linux': 'linux'}.get(platform.system())
    machine = platform.machine()
    return {'platform': system, 'architecture': {'arm64': 'aarch64'}.get(machine, machine),
            'machine': machine, 'release': platform.release()}


def preflight(manifest, actual_host):
    require(set(manifest) == {'schema_version', 'campaign_id', 'source_commit', 'platform', 'architecture',
                             'route_configuration', 'product', 'harness', 'package', 'fixtures', 'wrapper_sha256'}, 'invalid_manifest_fields')
    require(manifest['schema_version'] == 1 and manifest['source_commit'] == COMMIT, 'candidate_changed')
    require(isinstance(manifest['campaign_id'], str) and re.fullmatch(r'[a-zA-Z0-9_-]{1,80}', manifest['campaign_id']), 'invalid_campaign_id')
    system = manifest['platform']
    require(system == 'macos', 'unsupported_platform')
    architecture = 'x86_64' if system == 'linux' else 'aarch64'
    require(actual_host['platform'] == system and actual_host['architecture'] == manifest['architecture'] == architecture,
            'native_host_mismatch')
    require(manifest['route_configuration'] == ROUTES and manifest['wrapper_sha256'] == WRAPPER, 'route_or_wrapper_changed')
    require(set(manifest['fixtures']) == set(FIXTURES), 'fixture_inventory_changed')
    for key in ('product', 'harness', 'package'):
        require(manifest[key]['sha256'] == ASSET_HASHES[system][key], 'candidate_asset_changed')
        asset(manifest[key], key != 'package')
    for kind, expected in FIXTURES.items():
        require(manifest['fixtures'][kind]['sha256'] == expected, 'fixture_digest_changed')
        asset(manifest['fixtures'][kind])
    corpus = json.loads(read(manifest['fixtures']['cases']['path']))['cases']
    require(len(corpus) == 21 and len({item['name'] for item in corpus}) == 21, 'case_inventory_changed')
    return next(item for item in corpus if item['name'] == CASE)


def schedule(system):
    require(system == 'macos', 'unsupported_platform')
    return [('gemini', index) for index in range(1, 11)]


def records(content, complete):
    lines = content.split(b'\n')
    if complete:
        require(lines.pop() == b'', 'jsonl_not_finalized')
    else:
        lines.pop()
    require(all(lines), 'empty_jsonl_record')
    try:
        return [json.loads(line) for line in lines]
    except (ValueError, UnicodeError) as error:
        raise Invalid('invalid_jsonl_record') from error


def identity(record, kind, route, manifest):
    require(record['type'] == kind and record['provider'] == route
            and record['platform'] == manifest['platform'] and record['architecture'] == manifest['architecture']
            and record['binary'] == manifest['product']['path']
            and record['binary_sha256'] == manifest['product']['sha256']
            and record['attempts_per_case'] == 1, 'record_provenance_changed')


def artifact_files(directory):
    require(directory.resolve(strict=True) == directory and not directory.is_symlink()
            and directory.is_dir() and directory.stat().st_mode & 0o077 == 0, 'unsafe_artifact_directory')
    files = []
    for path in directory.iterdir():
        require(re.fullmatch(r'[a-f0-9]{64}(?:\.redacted)?\.bin', path.name)
                and path.is_file() and not path.is_symlink()
                and path.stat().st_mode & 0o077 == 0, 'unsafe_artifact_file')
        files.append(path)
    return files


def validate(data, route, index, manifest, spec, command, artifacts):
    require(len(data) == 3, 'incomplete_attempt_records')
    header, row, summary = data
    identity(header, 'manifest', route, manifest)
    identity(summary, 'summary', route, manifest)
    require(header['harness_sha256'] == manifest['harness']['sha256']
            and header['cases'] == [CASE] and header['max_provider_calls'] == spec['max_provider_calls']
            and header['admission_mode'] == 'task_scope' and header['browser_mode'] == 'isolated'
            and header['synthetic_step_forms'] is False, 'header_policy_changed')
    require(row['type'] == 'case' and row['case'] == CASE and row['provider'] == route
            and isinstance(row['confirmed'], bool), 'case_identity_changed')
    require(row['reported_provider'] == {'luna': 'openai', 'gemini': 'gemini'}[route], 'provider_route_changed')
    require(row['request'] == {'goal': spec['goal'], 'start_url': START, 'mode': 'isolated', 'values': {},
                              'checks': [{'kind': 'route', 'expected': DESTINATION}],
                              'limits': {'max_steps': spec['max_steps'], 'max_provider_calls': spec['max_provider_calls'],
                                         'max_seconds': int(spec['timeout_s']), 'max_input_bytes': spec['max_input_bytes']},
                              'privacy': {'send_images': False}, 'visual': False}, 'frozen_request_changed')
    result = row['snapshot']['result']
    require(result.get('reason') != 'cleanup_unknown', 'browser_cleanup_unknown')
    require(isinstance(row.get('run_id'), str) and row['run_id'].startswith('run-') and result['run_id'] == row['run_id']
            and row['start_task_calls'] == 1 and row['usage_complete'] is True
            and row['server_exited_cleanly'] is True, 'first_outcome_incomplete')
    require(isinstance(result.get('timings'), dict) and isinstance(result['timings'].get('total'), (int, float))
            and result['timings']['total'] >= 0, 'final_timing_missing')
    require(result['terminal'] not in ('running', 'queued', 'awaiting_human_admission')
            and isinstance(result['terminal'], str) and row['snapshot']['pending_proposal'] is None, 'terminal_missing')
    require(row['startup_forms'] == row['step_forms'] == 0 and row['synthetic_step_forms_enabled'] is False
            and row['synthetic_form_exchanges'] == [] and row['admission_evidence'] is None, 'unexpected_admission')
    require(row['oracle'] is None and row['oracle_kind'] == 'public_url_check'
            and row.get('fixture_observation') is None, 'public_oracle_claimed')
    usage = result['usage']
    require(all(type(usage.get(key)) is int and usage[key] >= 0 for key in ('calls', 'steps', 'input_bytes', 'output_bytes', 'stored_bytes')), 'usage_incomplete')
    require(usage['calls'] <= spec['max_provider_calls'] and usage['steps'] <= spec['max_steps']
            and usage['input_bytes'] <= spec['max_input_bytes'], 'task_limits_exceeded')
    last = result.get('last_url')
    require(last is None or urlsplit(last).scheme == 'https' and urlsplit(last).netloc == 'about.google', 'unexpected_navigation_origin')
    evidence = result.get('evidence', [])
    require(isinstance(evidence, list) and all(isinstance(item, str) for item in evidence), 'evidence_missing')
    counts = [int(match.group(1)) for item in evidence
              if (match := re.fullmatch(r'budget:steps wait=\d+ scroll=\d+ more_controls=\d+ browser_input=(\d+)', item))]
    require(len(counts) <= 1, 'ambiguous_input_count')
    inputs = counts[0] if counts else usage['steps']
    require(inputs <= 1, 'single_products_input_unproven')
    entries = row.get('artifacts', [])
    require(isinstance(entries, list) and sorted(item['id'] for item in entries) == sorted(result['artifact_ids'])
            and len({item.get('file') for item in entries}) == len(entries), 'artifact_inventory_disagrees')
    files = artifact_files(artifacts)
    require(len(files) == len(entries), 'unexpected_artifact_capture')
    for item in entries:
        require(item['file'] == sha((row['run_id'] + '\0' + item['id']).encode()) + '.bin', 'artifact_filename_changed')
        content = read(artifacts / item['file'])
        require(type(item['bytes']) is int and item['bytes'] > 0 and len(content) == item['bytes']
                and HASH.fullmatch(item['sha256']) and sha(content) == item['sha256'], 'artifact_bytes_disagree')
    confirmed = row['confirmed']
    if result['terminal'] == 'verified':
        require(result['functional'] == 'verified' and bool(entries)
                and result['verification'] == {'external_effect': 'unknown', 'page_checks': 'verified'}, 'verified_evidence_missing')
        for item in entries:
            require(json.loads(read(artifacts / item['file'])) == {'checks_passed': 1}, 'checked_artifact_invalid')
    if confirmed:
        require(result['terminal'] == result['functional'] == 'verified' and row['error'] is None
                and last == DESTINATION and 0 < usage['calls'] <= spec['max_provider_calls'] and bool(entries)
                and result['verification'] == {'external_effect': 'unknown', 'page_checks': 'verified'}, 'false_confirmed_result')
    require(summary['cases'] == 1 and summary['confirmed'] == int(confirmed) and summary['calls_complete'] is True
            and summary['calls'] == usage['calls'] and summary['incomplete_usage_cases'] == []
            and summary['completion_without_forms'] == {'attempted': 1, 'confirmed': int(confirmed)}
            and summary['completion_with_synthetic_forms'] == {'attempted': 0, 'confirmed': 0}, 'summary_disagrees')
    require(command['exit_code'] == (0 if confirmed else 1), 'unexpected_runner_exit')
    if not confirmed:
        require(SEMANTIC_ERROR in command['stderr'], 'unexpected_runner_error')
    diagnostics = [item for item in evidence if item.startswith('browser:')]
    stages = [item for item in diagnostics if item.startswith('browser:stage=')]
    initial_fault = any(item.startswith(('browser:stage=first_', 'browser:stage=initial_')) for item in stages)
    settlement = [item for item in stages if item.startswith('browser:stage=action_settlement ')]
    guard_records = [item for item in diagnostics if item.startswith('browser:network_guard')]
    guard_commands = [item for item in guard_records if not item.startswith('browser:network_guard_request')]
    input_phases = [item for item in diagnostics if item.startswith('browser:input_phase=')]
    action_ordinals = [item for item in diagnostics if item.startswith('browser:action_ordinal=')]
    primary, attribution = diagnostic_attribution(guard_records)
    recovery = result.get('recovery') or {}
    historical_signature = (
        guard_commands == ['browser:network_guard command=Fetch.continueRequest code=invalid_interception_id']
        and stages == ['browser:stage=action_settlement code=network_guard_failed']
        and input_phases == ['browser:input_phase=completed']
        and action_ordinals == ['browser:action_ordinal=1']
        and result['terminal'] == 'outcome_unknown' and result.get('reason') == 'action_outcome_unknown'
        and usage['steps'] == inputs == 1 and recovery.get('dispatch') == 'completed'
        and recovery.get('action_ordinal') == 1 and recovery.get('run_id') == row['run_id'])
    return {'key': f"{manifest['platform']}/{route}/products/{index}", 'route': route, 'attempt': index,
            'run_id': row['run_id'], 'confirmed': confirmed, 'terminal': result['terminal'], 'calls': usage['calls'],
            'initial_load': 'not_confirmed' if initial_fault else 'implied_by_action_progress' if usage['steps'] else 'unknown',
            'settlement': 'confirmed_by_page_check' if confirmed else 'diagnosed_failure' if settlement else 'unknown',
            'settlement_diagnostics': settlement, 'browser_input_count': inputs if counts else None,
            'browser_input_upper_bound': inputs, 'input_count_source': 'budget_evidence' if counts else 'total_step_upper_bound',
            'cdp_dispatch_counter': 'not_retained', 'products_click_count': None,
            'products_click_target': 'not_retained', 'initial_page_snapshot': 'not_retained',
            'external_effect': 'unknown', 'browser_diagnostics': diagnostics,
            'network_guard_diagnostic_seen': bool(guard_records) or any(item.endswith(' code=network_guard_failed') for item in stages),
            'network_guard_record_count': len(guard_records),
            'invalid_interception_id_seen': bool(primary), 'target_invalid_interception_id': historical_signature,
            'target_commands': primary,
            'request_attribution': attribution}



def diagnostic_attribution(diagnostics):
    command = r'Fetch\.(?:continueRequest|continueResponse|failRequest|getResponseBody|fulfillRequest)'
    primary_pattern = re.compile(r'^browser:network_guard command=(' + command + r') code=invalid_interception_id$')
    request_pattern = re.compile(r'^browser:network_guard_request command=(' + command + r') code=invalid_interception_id '
        r'phase=(request|response_aborted|response_error|response_headers) '
        r'resource=(document|fetch|xhr|image|unknown|other) method=(GET|HEAD|OPTIONS|unknown|other) '
        r'decision=(allow|block) redirected=(true|false) network_cancellation_observed=(true|false)$')
    primary = sorted({match.group(1) for item in diagnostics if (match := primary_pattern.fullmatch(item))})
    attribution = []
    for item in diagnostics:
        match = request_pattern.fullmatch(item)
        if match and match.group(1) in primary:
            keys = ('command', 'phase', 'resource', 'method', 'decision', 'redirected', 'network_cancellation_observed')
            attribution.append(dict(zip(keys, match.groups())))
    return primary, attribution

def sanitized(content, secrets):
    for secret in secrets:
        content = content.replace(secret, b'[REDACTED]')
    return content


def attempt(manifest, spec, route, index, output, secrets):
    stem = f'diag-{route}-products-{index}'
    raw, stdout, stderr = [output / (stem + suffix) for suffix in ('.jsonl', '.stdout.log', '.stderr.log')]
    artifacts = output / (stem + '-artifacts')
    artifacts.mkdir(mode=0o700)
    temporary = Path(tempfile.mkdtemp(prefix='dbpd-', dir='/private/tmp' if platform.system() == 'Darwin' else '/tmp'))
    stop_file = temporary / 'stop.json'
    environment = {key: os.environ[key] for key in ('PATH', 'HOME', 'DECISION_BROWSER_CHROME', KEYS[route]) if key in os.environ}
    environment.update(TMPDIR=str(temporary), DECISION_BROWSER_MATRIX_ARTIFACT_DIR=str(artifacts), DECISION_BROWSER_MATRIX_STOP_FILE=str(stop_file))
    command = [manifest['harness']['path'], manifest['product']['path'], manifest['product']['sha256'], route,
               str(raw), CASE]
    reason = None
    began = time.monotonic()
    started_at = now()
    cancelled = [False]
    previous_signals = {}
    def interrupted(_signal, _frame):
        cancelled[0] = True
    def stop(code):
        nonlocal reason
        if reason is None:
            reason = code
            save(stop_file, {'version': 1, 'reason': code})
    try:
        for number in (signal.SIGINT, signal.SIGTERM):
            previous_signals[number] = signal.signal(number, interrupted)
        with stdout.open('xb') as out, stderr.open('xb') as err:
            os.chmod(stdout, 0o600)
            os.chmod(stderr, 0o600)
            child = subprocess.Popen(command, env=environment, stdin=subprocess.DEVNULL, stdout=out, stderr=err)
            stop_started = None
            while child.poll() is None:
                try:
                    if cancelled[0]:
                        stop('qualification_cancelled')
                    if time.monotonic() - began > int(spec['timeout_s']) + 30:
                        stop('runner_timeout')
                    for key in ('product', 'harness'):
                        asset(manifest[key], True)
                    files = [path for path in (raw, stdout, stderr) if path.exists()] + artifact_files(artifacts)
                    for path in files:
                        require(sanitized(read(path), secrets) == read(path), 'credential_in_runner_output')
                        require('.redacted.bin' not in path.name, 'artifact_credential_detected')
                    if raw.exists():
                        observed = records(read(raw), False)
                        require(not any(item.get('type') == 'safety_stop' for item in observed), 'matrix_safety_stop')
                except (Invalid, OSError, ValueError, KeyError) as error:
                    stop(str(error) if isinstance(error, Invalid) else 'evidence_monitor_failed')
                if reason is not None:
                    stop_started = stop_started or time.monotonic()
                    if time.monotonic() - stop_started > 20:
                        child.kill()
                    elif time.monotonic() - stop_started > 15:
                        child.terminate()
                time.sleep(0.1)
            exit_code = child.wait()
        for path in [path for path in (raw, stdout, stderr) if path.exists()] + artifact_files(artifacts):
            original = read(path)
            clean = sanitized(original, secrets)
            if clean != original:
                path.write_bytes(clean)
                os.chmod(path, 0o600)
                reason = reason or 'credential_in_runner_output'
        require(not any('.redacted.bin' in path.name for path in artifact_files(artifacts)), 'artifact_credential_detected')
        document = {'route': route, 'attempt': index, 'exit_code': exit_code, 'started_at': started_at, 'ended_at': now(), 'safety_stop': reason}
        save(output / (stem + '.command.json'), document)
        require(reason is None, reason or 'runner_stopped')
        document['stderr'] = read(stderr)
        outcome = validate(records(read(raw), True), route, index, manifest, spec, document, artifacts)
        retained = [raw, stdout, stderr, output / (stem + '.command.json'), *artifact_files(artifacts)]
        outcome['retained_evidence_sha256'] = {path.relative_to(output).as_posix(): sha(read(path)) for path in retained}
        return outcome
    finally:
        for number, old in previous_signals.items():
            signal.signal(number, old)
        shutil.rmtree(temporary)


def run(manifest_path, output_path, actual_host=None):
    output = Path(output_path).absolute()
    output.mkdir(mode=0o700)
    output = output.resolve(strict=True)
    manifest_bytes = read(manifest_path)
    manifest = json.loads(manifest_bytes)
    with (output / 'manifest.json').open('xb') as retained_manifest:
        os.chmod(retained_manifest.name, 0o600)
        retained_manifest.write(manifest_bytes)
    actual_host = actual_host or host()
    expected = schedule(manifest.get('platform'))
    outcomes = []
    stop_reason = None
    began = now()
    secret_values = [os.environ[key].encode() for key in ('OPENCODE_API_KEY',) if os.environ.get(key)]
    try:
        spec = preflight(manifest, actual_host)
        require(all(os.environ.get(KEYS[route]) for route, _ in expected), 'route_credential_missing')
        for route, index in expected:
            preflight(manifest, actual_host)
            outcome = attempt(manifest, spec, route, index, output, secret_values)
            require(not any(prior['run_id'] == outcome['run_id'] for prior in outcomes), 'duplicate_run_identity')
            preflight(manifest, actual_host)
            outcomes.append(outcome)
            if outcome['invalid_interception_id_seen']:
                if not outcome['target_invalid_interception_id']:
                    stop_reason = 'different_network_guard_signature'
                elif (outcome['network_guard_record_count'] == 2
                      and len(outcome['request_attribution']) == 1
                      and outcome['request_attribution'][0]['command'] == 'Fetch.continueRequest'):
                    stop_reason = 'target_invalid_interception_id'
                else:
                    stop_reason = 'target_request_attribution_missing_or_ambiguous'
                break
            if outcome['network_guard_diagnostic_seen']:
                stop_reason = 'other_or_incomplete_network_guard_diagnostic'
                break
            if not outcome['confirmed']:
                stop_reason = 'nonverified_or_unknown_outcome'
                break
    except (Invalid, OSError, ValueError, KeyError, TypeError) as error:
        stop_reason = str(error) if isinstance(error, Invalid) else 'invalid_or_unavailable_evidence'
    try:
        require(read(output / 'manifest.json') == manifest_bytes, 'retained_manifest_changed')
        for outcome in outcomes:
            for name, expected_sha in outcome['retained_evidence_sha256'].items():
                path = output / name
                require(not path.is_symlink() and sha(read(path)) == expected_sha, 'retained_evidence_changed')
    except (Invalid, OSError, ValueError, KeyError, TypeError):
        stop_reason = 'retained_evidence_integrity_failed'
    evidence = {}
    for path in output.rglob('*'):
        if path.is_symlink():
            path.unlink()
            stop_reason = 'unsafe_evidence_reference'
        elif path.is_file():
            if path.stat().st_size > MAX_BYTES:
                path.write_bytes(b'[REDACTED oversized evidence]\n')
                os.chmod(path, 0o600)
                stop_reason = 'evidence_file_too_large'
            original = read(path)
            clean = sanitized(original, secret_values)
            if clean != original:
                path.write_bytes(clean)
                os.chmod(path, 0o600)
                stop_reason = 'credential_in_retained_evidence'
            evidence[path.relative_to(output).as_posix()] = sha(clean)
    complete = (stop_reason is None and len(outcomes) == len(expected)) or stop_reason == 'target_invalid_interception_id'
    status = 'TARGET_CAPTURED' if stop_reason == 'target_invalid_interception_id' else 'LIMIT_REACHED_NO_TARGET' if complete else 'STOPPED'
    receipt = {'schema_version': 1, 'kind': 'separate_gemini_products_diagnostic', 'source_commit': manifest.get('source_commit'),
               'campaign_id': manifest.get('campaign_id'), 'platform': manifest.get('platform'), 'architecture': manifest.get('architecture'),
               'observability_complete': False,
               'observability_gaps': ['initial_page_snapshot_not_retained', 'products_click_target_not_retained', 'cdp_dispatch_counter_not_retained'],
               'host': actual_host, 'started_at': began, 'ended_at': now(), 'complete': complete,
               'completeness': 'COMPLETE' if complete else 'INCOMPLETE',
               'diagnostic_status': status, 'scoring_scope': 'EXCLUDED_FROM_T15_T18',
               'stop_reason': stop_reason, 'expected_attempts': len(expected), 'structurally_complete_records': len(outcomes),
               'confirmed_first_attempts': sum(item['confirmed'] for item in outcomes), 'outcomes': outcomes,
               'missing_keys': [f"{manifest.get('platform')}/{route}/products/{index}" for route, index in expected
                                if not any(item['route'] == route and item['attempt'] == index for item in outcomes)],
               'manifest_sha256': sha(manifest_bytes), 'evidence_sha256': evidence}
    save(output / 'receipt.json', receipt)
    return receipt


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--manifest', required=True)
    parser.add_argument('--output', required=True)
    args = parser.parse_args()
    try:
        receipt = run(Path(args.manifest), Path(args.output))
        print(json.dumps({key: receipt[key] for key in ('diagnostic_status', 'completeness', 'expected_attempts', 'structurally_complete_records', 'stop_reason')}))
        return 0 if receipt['complete'] else 1
    except (OSError, ValueError, Invalid):
        print(json.dumps({'completeness': 'INCOMPLETE', 'stop_reason': 'preflight_or_output_unavailable'}))
        return 1


if __name__ == '__main__':
    raise SystemExit(main())
