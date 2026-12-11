#!/usr/bin/env python3
"""Seven same-candidate workflows. Human forms are answered only in the TUI."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import shutil
import platform
import shlex
import native_install
import select
import binding
import verify
import subprocess
import sys
import threading
import time
import traceback
from urllib.parse import urlsplit
from urllib.request import build_opener, ProxyHandler, Request

import priorities
import support


ROOT = Path(__file__).resolve().parent
OWNER = ROOT.parent.resolve()
REPO = OWNER / "fixture/frozen"
EXPECTED = binding.BINARY_SHA
FIXTURE_SHA = binding.FIXTURE_SHA
CASES = ('calendar', 'hotel', 'autocomplete', 'consent', 'delayed_menu', 'below_fold', 'article')
TITLES = {
    "calendar": "Календарь. Подтвердите Departure, September 20, 2026, затем Done.",
    'hotel': 'Поиск отеля. Подтвердите Find stays.',
    'autocomplete': 'Выбор аэропорта. Подтвердите Zurich Airport (ZRH).',
    'consent': 'Настройка согласия. Подтвердите Reject all, затем Find routes.',
    'delayed_menu': 'Отложенное меню. Подтвердите Sections.',
    'below_fold': 'Материал ниже экрана. Подтвердите Mark evidence as read.',
    'article': 'Поиск статьи. Подтвердите Search articles.',
}


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class WorkflowHandler(support.Handler):
    def browser_decision(self, data):
        assert data['model'] == 'nimble-latest'
        assert data['state']['goal'] == self.server.request['goal']
        assert self.server.request['start_url'] in json.dumps(data['state']['page'])
        assert len(self.server.decisions) < self.server.request['limits']['max_provider_calls']
        choices = data['questions']['action']['criteria']
        key, label = priorities.match_choice(choices, priorities.PRIORITIES[self.server.case], self.server.chosen)
        reply = {'model': 'nimble-latest', 'usage': {'input_tokens': 1, 'output_tokens': 1},
                 'answers': {'action': {'type': 'choice', 'choice': key, 'confidence': 1,
                            'probabilities': {choice: float(choice == key) for choice in choices}}}}
        self.server.decisions.append({'choice': label, 'request': data, 'response': reply})
        support.dump(self.server.output / 'browser-decisions.json', self.server.decisions)
        self.reply(reply)

    def validate_proposal(self, proposal):
        parsed = urlsplit(self.server.request['start_url'])
        assert parsed.scheme == 'http' and parsed.hostname == '127.0.0.1' and parsed.port
        assert proposal['run_id'] == self.server.last_run
        assert proposal['url'] == proposal['destination_url'] == self.server.request['start_url']
        assert proposal['document_origin'] == proposal['destination_origin'] == f'http://127.0.0.1:{parsed.port}'
        assert proposal['operation'] == 'click' and proposal['action_confirmation_eligible'] is True
        assert proposal['expires_at'] > time.time()
        assert proposal['proposal_id'] not in self.server.presented
        expected = priorities.SCOPES[self.server.case]
        assert len(self.server.presented) < len(expected)
        assert proposal['description'] == expected[len(self.server.presented)]
        self.server.presented.append(proposal['proposal_id'])


def client_env(output):
    return native_install.env_for(output)


def codex_command(binary, output, project, origin):
    environment = {
        'DECISION_BROWSER_PROVIDER': 'local', 'DECISION_BROWSER_ENDPOINT': origin + '/v1/systemone',
        'DECISION_BROWSER_MODEL': 'nimble-latest', 'DECISION_BROWSER_CONFIG_FILE': str(output / 'absent-provider.json'),
        'DECISION_BROWSER_CHROME': binding.chrome_binary(),
        'TMPDIR': str(output / 'runtime-tmp'),
    }
    toml_env = '{' + ','.join(json.dumps(key) + '=' + json.dumps(value) for key, value in environment.items()) + '}'
    mcp = 'mcp_servers.' + support.SERVER + '={command=' + json.dumps(sys.executable) + ',args=' + json.dumps([
        str(ROOT / 'mcp_recording_proxy.py'), str(output / 'mcp-stdio.jsonl'), str(binary),
        'serve', '--admission', 'task_scope']) + ',startup_timeout_sec=20,tool_timeout_sec=140,env=' + toml_env + '}'
    command = [
        str(binding.codex_binary()), '--disable', 'apps', '--disable', 'plugins', '--disable', 'memories',
        '--no-daemon', '--no-alt-screen', '--sandbox', 'workspace-write', '--ask-for-approval', 'on-request',
        '-C', str(project), '-c', mcp, '-c', 'model_provider="workflow_native"',
        '-c', 'cli_auth_credentials_store="file"', '-c', 'mcp_oauth_credentials_store="file"',
        '-c', 'model="local-calendar-model"', '-c', 'model_context_window=100000',
        '-c', 'model_auto_compact_token_limit=90000',
        '-c', 'model_providers.workflow_native={name="Owned workflow native acceptance",base_url='
        + json.dumps(origin + '/v1') + ',wire_api="responses",requires_openai_auth=false,supports_websockets=false}',
    ]
    command.extend([
        '-c', 'mcp_servers.' + support.SERVER + '.tools.start_task.approval_mode="approve"',
        '-c', 'mcp_servers.' + support.SERVER + '.tools.present_admission.approval_mode="approve"',
        'Use only decision_browser MCP tools. Complete the owned fixture task and read its artifact. '
        'Present each pending action-specific form for the human to answer.',
    ])
    return command


def final_proof(output, server, name, child, shutdown, error):
    proof = support.inspect_transcript(output)
    records = [json.loads(line) for line in (output / 'mcp-stdio.jsonl').read_text().splitlines()] if (output / 'mcp-stdio.jsonl').exists() else []
    forms = [row['message'] for row in records if row['direction'] == 'from_server'
             and row['message'].get('method') == 'elicitation/create']
    scopes = [json.loads(form['params']['message'][form['params']['message'].index('{'):]) for form in forms]
    presentations = [row['message']['params']['arguments'] for row in records
                     if row['direction'] == 'to_server'
                     and row['message'].get('params', {}).get('name') == 'present_admission']
    scope_bindings = [{key: scope[key] for key in ('run_id', 'proposal_id', 'digest')} for scope in scopes]
    expected_events = next(item['expected_events'] for item in json.loads((REPO / 'fixtures/cases.json').read_text())['cases'] if item['name'] == name)
    oracle = json.loads((output / 'oracle.json').read_text())
    terminal = server.terminal
    proof.update({
        'case': name, 'binary_sha256': EXPECTED, 'oracle': oracle, 'terminal': terminal,
        'artifact_verified': server.artifact_verified, 'provider_calls': len(server.decisions),
        'adapter_errors': server.errors, 'external_model_calls': 0, 'shutdown': shutdown,
        'client_exit_code': child.returncode if child else None, 'error': error,
        'approval_source': 'native Codex TUI stdin; harness supplied no form response',
        'native_human': bool(proof['form_replies']),
        'candidate': binding.SOURCE, 'source_tree': binding.TREE, 'evidence_class': 'human_session',
        'startup_forms': sum(scope['kind'] == 'alpha' for scope in scopes),
        'approved_actions': [scope['description'] for scope in scopes],
        'limits': ['Local deterministic model adapters and original loopback fixtures.',
                   'Native user responses are recorded on the transparent MCP relay.',
                   'Chrome process and profile cleanup has no separate OS witness in this series.'],
    })
    proof['success'] = bool(
        error is None and proof['start_task_calls'] == 1 and len(proof['run_ids']) == 1
        and proof['startup_forms'] == 0 and proof['all_forms_beta']
        and presentations == scope_bindings
        and len({scope['proposal_id'] for scope in scopes}) == len(scopes)
        and [scope['description'] for scope in scopes] == priorities.SCOPES[name]
        and proof['form_count'] == len(proof['form_replies']) == len(scopes)
        and all(reply['result'] == {'action': 'accept', 'content': {'reviewed': True}} for reply in proof['form_replies'])
        and all(scope['run_id'] == proof['run_ids'][0] for scope in scopes)
        and verify.events_match(name, oracle, expected_events)
        and terminal and terminal['terminal'] == terminal['functional'] == 'verified'
        and server.artifact_verified and not server.errors and shutdown == 'normal_user_exit'
        and child.returncode == 0 and terminal['usage']['calls'] == len(server.decisions)
    )
    support.dump(output / 'summary.json', proof)
    if proof['success']:
        try:
            verify.verify_case(output, name, binary=Path(server.binary))
        except Exception:
            proof['success'] = False
            proof['verification_error'] = traceback.format_exc()
            support.dump(output / 'summary.json', proof)
    return proof


def run_case(binary, output, name, self_test):
    output.mkdir()
    project = output / 'project'
    project.mkdir()
    (output / 'runtime-tmp').mkdir()
    (output / 'codex-home').mkdir()
    (output / 'isolated-home').mkdir()
    fixture = subprocess.Popen([str(support.FIXTURE), str(output), name], stdout=subprocess.PIPE,
                               stderr=(output / 'fixture-stderr.log').open('w'), text=True)
    server = child = None
    registration = None
    error = None
    shutdown = None
    try:
        assert select.select([fixture.stdout], [], [], 5)[0], 'Fixture startup deadline'
        line = fixture.stdout.readline()
        assert line, 'Fixture exited before readiness'
        ready = json.loads(line)
        request = json.loads((output / 'request.json').read_text())
        if not self_test:
            registration = native_install.provision(output, binary, binding.codex_binary())
            binary = Path(registration['binary'])
        assert request['limits']['max_seconds'] == 75
        server = support.Server(('127.0.0.1', 0), WorkflowHandler)
        server.output, server.request, server.case = output, request, name
        server.binary = str(binary) if binary else None
        server.errors, server.decisions, server.chosen, server.presented = [], [], set(), []
        server.main_calls = server.host_calls = 0
        server.last_run = server.terminal = None
        server.start_issued = server.artifact_verified = False
        server.finished = threading.Event()
        threading.Thread(target=server.serve_forever, daemon=True).start()
        origin = 'http://127.0.0.1:' + str(server.server_port)
        support.dump(output / 'invocation.json', {
            'case': name, 'binary': str(binary) if binary else None, 'binary_sha256': sha(binary) if binary else None,
            'fixture_url': ready['url'], 'fixture_helper_sha256': sha(support.FIXTURE),
            'client': None if self_test else subprocess.check_output([str(binding.codex_binary()), '--version'], text=True, env=client_env(output)).strip(),
            'codex_binary_sha256': sha(binding.codex_binary()),
            'candidate': binding.SOURCE, 'source_tree': binding.TREE,
            'package_sha256': binding.ARCHIVE_SHA, 'fixture_sources': binding.verify_binding(),
            'codex_home': str(output / 'codex-home'),
            'native_runtime_inputs_sha256': sha(binding.ROOT / 'runtime-inputs.json'),
            'install_binding_sha256': sha(output / 'install-binding.json') if registration else None,
            'native_human': 'pending' if not self_test else False, 'external_model_calls': 0,
            'self_test': self_test, 'deadline_seconds': request['limits']['max_seconds'],
            'sources': {file.name: sha(file) for file in ROOT.glob('*.py')},
        })
        if self_test:
            opener = build_opener(ProxyHandler({}))
            assert opener.open(ready['url'], timeout=3).status == 200
            while not (output / 'oracle.json').exists():
                time.sleep(0.01)
            assert json.loads((output / 'oracle.json').read_text())['observed'] == []
            choices = {f'c{index}': label for index, label in enumerate(priorities.PRIORITIES[name])}
            payload = {'model': 'nimble-latest', 'state': {'goal': request['goal'], 'page': {'url': ready['url']}},
                       'questions': {'action': {'criteria': choices}}}
            reply = opener.open(Request(origin + '/v1/systemone', data=json.dumps(payload).encode(),
                                        headers={'Content-Type': 'application/json'}), timeout=3)
            selected = json.load(reply)['answers']['action']['choice']
            assert choices[selected] == priorities.PRIORITIES[name][0]
            assert not server.errors and not server.start_issued
            return {'case': name, 'self_test': True, 'success': True, 'native_human': False,
                    'codex_started': False, 'mcp_started': False, 'target_effects': 0}

        commands = codex_command(binary, output, project, origin)
        support.dump(output / 'codex-command.json', commands)
        print('Формы этого сценария: ' + ', затем '.join(priorities.SCOPES[name]), flush=True)
        print('После успешного результата нажмите Ctrl-D для завершения сеанса.', flush=True)
        child = subprocess.Popen(['/usr/bin/script', '--quiet', '--flush', '--return',
                                  '--log-out', str(output / 'terminal.txt'), '--command', shlex.join(commands)],
                                 cwd=project, start_new_session=True, env=client_env(output))
        support.dump(output / 'runtime.json', {'wrapper_pid': os.getpid(), 'cli_pid': child.pid})
        deadline = time.monotonic() + 210
        prompted = False
        while child.poll() is None and time.monotonic() < deadline:
            if server.finished.wait(0.1) and not prompted:
                print('\nРезультат сохранён. Нажмите Ctrl-D в Codex, чтобы перейти дальше.', flush=True)
                prompted = True
            time.sleep(0.05)
        if child.poll() is None:
            raise TimeoutError('Native TUI did not exit within the bounded qualification window')
        shutdown = 'normal_user_exit'
    except Exception:
        error = traceback.format_exc()
        (output / 'harness-error.txt').write_text(error)
    finally:
        if child and child.poll() is None:
            shutdown = 'forced_after_harness_failure'
            os.killpg(child.pid, signal.SIGTERM)
            try:
                child.wait(timeout=10)
            except subprocess.TimeoutExpired:
                os.killpg(child.pid, signal.SIGKILL)
                child.wait()
        if server:
            server.shutdown()
            server.server_close()
        (output / 'stop-fixture').touch()
        fixture.wait(timeout=10)
        if registration:
            native_install.uninstall(output, binding.BINARY)
    if self_test:
        raise RuntimeError(error or 'Self-test failed')
    assert server is not None, error
    return final_proof(output, server, name, child, shutdown, error)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', type=Path)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--cases', nargs='+', choices=CASES, default=list(CASES))
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument('--self-test', action='store_true')
    modes.add_argument('--human-session', action='store_true')
    args = parser.parse_args()
    output = args.output.resolve()
    assert OWNER in output.parents and not output.exists(), 'Choose a new output directory under this harness owner'
    binding.verify_binding()
    assert sha(support.FIXTURE) == FIXTURE_SHA
    binary = args.binary.resolve(strict=True) if args.binary else None
    if not args.self_test:
        assert platform.system() == 'Linux' and platform.machine() == 'x86_64'
        assert binary and sha(binary) == EXPECTED
        binding.chrome_binary()
        assert sha(binding.codex_binary()) == binding.CODEX_SHA
        assert sys.stdin.isatty() and sys.stdout.isatty(), 'A visible native terminal is required'
    output.mkdir()
    summaries = []
    for index, name in enumerate(args.cases, 1):
        if not args.self_test:
            print(f'\n{index}/{len(args.cases)}. {TITLES[name]}', flush=True)
            input('Нажмите Enter, когда готовы начать этот сценарий. ')
            support.dump(output / f'{name}-human-ready.json', {'case': name, 'source': 'native terminal stdin', 'wall_ns': time.time_ns()})
        result = run_case(binary, output / name, name, args.self_test)
        summaries.append(result)
        support.dump(output / 'summary.json', {'success': all(row['success'] for row in summaries),
                     'self_test': args.self_test, 'cases': summaries, 'external_model_calls': 0,
                     'status': 'READINESS_ONLY' if args.self_test else 'HUMAN_SESSION',
                     'human_T16': 'PENDING' if args.self_test else 'requires_independent_verification',
                     'source_commit': binding.SOURCE, 'source_tree': binding.TREE})
        print(f'{name}: ' + ('PASS' if result['success'] else 'FAIL'), flush=True)
        if not result['success']:
            break
    raise SystemExit(0 if len(summaries) == len(args.cases) and all(row['success'] for row in summaries) else 1)


if __name__ == '__main__':
    main()
