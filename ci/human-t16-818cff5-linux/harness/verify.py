"""Verify seven fresh native human runs. Self-tests never satisfy T16a."""
import argparse
import base64
from collections import Counter
import hashlib
import json
from pathlib import Path
from urllib.parse import urlsplit

import binding
import priorities
import support

CASES = ('calendar', 'hotel', 'autocomplete', 'consent', 'delayed_menu', 'below_fold', 'article')


def read(path):
    return json.loads(path.read_text())


def events_match(name, oracle, expected):
    if not oracle['success'] or oracle['expected'] != expected:
        return False
    observed = oracle['observed']
    if name != 'hotel':
        return observed == expected
    # Frozen matrix_fixtures::matches_expected allows preparation order to vary.
    # Its final property visit and all effects remain exact, including one search.
    canonical = lambda items: Counter(json.dumps(item, sort_keys=True) for item in items)
    return bool(observed and len(observed) == len(expected)
                and observed[-1] == expected[-1]
                and canonical(observed[:-1]) == canonical(expected[:-1]))


def displayed(form):
    message = form['params']['message']
    return json.JSONDecoder().raw_decode(message[message.index('{'):])[0]


def verify_case(path, name, binary=None):
    invocation = read(path / 'invocation.json')
    assert invocation['self_test'] is False, 'readiness cannot establish human acceptance'
    binding.verify_binding()
    assert invocation['candidate'] == binding.SOURCE and invocation['source_tree'] == binding.TREE
    assert invocation['package_sha256'] == binding.ARCHIVE_SHA
    assert invocation['codex_binary_sha256'] == binding.CODEX_SHA
    assert invocation['fixture_helper_sha256'] == binding.FIXTURE_SHA
    assert invocation['fixture_sources'] == binding.verify_binding()
    exact_binary = Path(invocation['binary'])
    assert binary is None or exact_binary == binary
    assert invocation['binary_sha256'] == binding.BINARY_SHA
    assert invocation['native_runtime_inputs_sha256'] == binding.sha(binding.ROOT / 'runtime-inputs.json')
    install = read(path / 'install-binding.json')
    assert binding.sha(path / 'install-binding.json') == invocation['install_binding_sha256']
    assert install['status'] == 'ISOLATED_INSTALL_AND_READONLY_INVENTORY_VERIFIED'
    assert install['binary'] == str(exact_binary) and install['binary_sha256'] == binding.BINARY_SHA
    assert install['registration']['command'] == str(exact_binary)
    assert install['registration']['args'] == ['serve', '--admission', 'task_scope']
    assert binding.sha(Path(install['binary_witness'])) == install['binary_witness_sha256'] == binding.BINARY_SHA
    assert binding.sha(path / 'installed-config.toml') == install['registration_sha256']
    assert (path / 'uninstalled-config.toml').is_file()
    assert invocation['external_model_calls'] == 0
    assert invocation['sources'] == {p.name: binding.sha(p) for p in (binding.ROOT / 'harness').glob('*.py')}
    ready = read(path.parent / f'{name}-human-ready.json')
    assert ready['case'] == name and ready['source'] == 'native terminal stdin'
    result = read(path / 'summary.json')
    assert result['success'] and result['native_human'] and not result['adapter_errors']
    assert result['shutdown'] == 'normal_user_exit' and result['client_exit_code'] == 0
    assert result['candidate'] == binding.SOURCE and result['source_tree'] == binding.TREE
    assert result['external_model_calls'] == 0
    request = read(path / 'request.json')
    parsed = urlsplit(request['start_url'])
    assert parsed.scheme == 'http' and parsed.hostname == '127.0.0.1' and parsed.port
    assert request['start_url'] == invocation['fixture_url'] and request['mode'] == 'isolated'
    assert request['limits']['max_seconds'] == invocation['deadline_seconds'] == 75
    specs = read(binding.ROOT / 'fixture/frozen/fixtures/cases.json')['cases']
    spec = next(item for item in specs if item['name'] == name)
    assert request['goal'] == spec['goal'] and request['values'] == spec['values']
    assert request['privacy'] == {}
    assert request['limits'] == {
        'max_steps': spec['max_steps'], 'max_provider_calls': spec['max_provider_calls'],
        'max_seconds': int(spec['timeout_s']), 'max_input_bytes': spec['max_input_bytes'],
    }
    checks = []
    for check in spec['checks']:
        kind = {'text_equals': 'text', 'value_equals': 'value', 'url_equals': 'route'}[check['type']]
        value = check['value'].replace('__BASE_URL__', request['start_url']) if isinstance(check['value'], str) else check['value']
        converted = {'kind': kind, 'expected': value}
        if kind != 'route':
            converted['target'] = check['target']
        checks.append(converted)
    assert request['checks'] == checks
    records = [json.loads(line) for line in (path / 'mcp-stdio.jsonl').read_text().splitlines()]
    incoming = [row['message'] for row in records if row['direction'] == 'to_server']
    outgoing = [row['message'] for row in records if row['direction'] == 'from_server']
    calls = [row['params'] for row in incoming if row.get('method') == 'tools/call']
    assert [row['arguments'] for row in calls if row['name'] == 'start_task'] == [{'request': request}]
    forms = [row for row in outgoing if row.get('method') == 'elicitation/create']
    proposals = [displayed(form) for form in forms]
    assert [p['description'] for p in proposals] == priorities.SCOPES[name]
    assert all(p['kind'] == 'beta' for p in proposals)
    assert len({p['proposal_id'] for p in proposals}) == len(proposals)
    terminal = result['terminal']
    run_id = terminal['run_id']
    assert result['run_ids'] == [run_id] and all(p['run_id'] == run_id for p in proposals)
    assert terminal['terminal'] == terminal['functional'] == 'verified'
    bindings = [{key: p[key] for key in ('run_id', 'proposal_id', 'digest')} for p in proposals]
    assert [row['arguments'] for row in calls if row['name'] == 'present_admission'] == bindings
    snapshots = [item['pending_proposal'] for row in outgoing for item in support.objects(row)
                 if isinstance(item.get('pending_proposal'), dict)]
    for form, proposal in zip(forms, proposals):
        assert proposal in snapshots, 'displayed proposal differs from retained pending proposal'
        assert proposal['url'] == proposal['destination_url'] == request['start_url']
        assert proposal['document_origin'] == proposal['destination_origin'] == f'http://127.0.0.1:{parsed.port}'
        assert proposal['operation'] == 'click' and proposal['action_confirmation_eligible'] is True
        schema = form['params']['requestedSchema']
        assert form['params']['mode'] == 'form'
        assert schema['required'] == ['reviewed'] and schema['additionalProperties'] is False
        assert schema['properties']['reviewed']['type'] == 'boolean'
        replies = [row for row in incoming if row.get('id') == form['id'] and 'result' in row]
        assert len(replies) == 1
        assert replies[0]['result'] == {'action': 'accept', 'content': {'reviewed': True}}
        creation = next(index for index, row in enumerate(records)
                        if row['direction'] == 'from_server' and row['message'] == form)
        response = next(index for index, row in enumerate(records)
                        if row['direction'] == 'to_server' and row['message'] == replies[0])
        assert creation < response and records[response]['time'] < proposal['expires_at']
    expected = spec['expected_events']
    oracle = read(path / 'oracle.json')
    assert events_match(name, oracle, expected)
    artifact = read(path / 'artifact.json')
    raw = base64.b64decode(artifact['content'], validate=True)
    assert hashlib.sha256(raw).hexdigest() == artifact['sha256']
    assert json.loads(raw) == {'checks_passed': len(request['checks'])}
    reads = [row['arguments'] for row in calls if row['name'] == 'read_artifact']
    assert reads == [{'run_id': run_id, 'artifact_id': terminal['artifact_ids'][0], 'channel': 'structured'}]
    assert (path / 'terminal.txt').stat().st_size > 0
    home = path / 'codex-home'
    assert Path(invocation['codex_home']) == home
    metadata = []
    for session in (home / 'sessions').rglob('rollout-*.jsonl'):
        entry = json.loads(session.open().readline())
        if entry['type'] == 'session_meta' and entry['payload']['cwd'] == str(path / 'project'):
            metadata.append(entry['payload'])
    assert len(metadata) == 1
    assert metadata[0]['model_provider'] == 'workflow_native'
    assert invocation['client'] == 'codex-cli ' + metadata[0]['cli_version']
    return {'case': name, 'run_id': run_id, 'forms': bindings, 'oracle': oracle,
            'artifact_sha256': artifact['sha256'],
            'records_sha256': {p.name: binding.sha(p) for p in path.iterdir() if p.is_file()}}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    output = args.output.resolve(strict=True)
    assert binding.ROOT in output.parents
    summary = read(output / 'summary.json')
    assert summary['self_test'] is False, 'readiness cannot establish human acceptance'
    assert [row['case'] for row in summary['cases']] == list(CASES)
    cases = [verify_case(output / name, name) for name in CASES]
    assert len({row['run_id'] for row in cases}) == len(CASES)
    print(json.dumps({'status': 'PASS_HUMAN_T16A', 'source_commit': binding.SOURCE,
                      'source_tree': binding.TREE, 'cases': cases,
                      'cleanup_os_witness': 'PENDING_SEPARATE_QUALIFICATION'}, indent=2))


if __name__ == '__main__':
    main()
