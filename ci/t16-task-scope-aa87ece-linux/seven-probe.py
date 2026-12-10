"""Original seven fixtures through installed Codex; automated fixture consent only."""
import base64
from collections import Counter
from contextlib import contextmanager
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import runpy
import select
import socket
import subprocess
import sys
import threading
import time
import tomllib
import traceback
from urllib.parse import urlsplit

import priorities

HERE = Path(__file__).resolve().parent
OUT = Path(os.environ.get('T16_SEVEN_EVIDENCE', str(HERE / 'first-attempts'))).resolve()
PROBE = runpy.run_path(str(HERE / 'app-server-installed-probe.py'))
ALL_CASES = ('calendar', 'hotel', 'autocomplete', 'consent', 'delayed_menu', 'below_fold', 'article')
CASES = tuple(os.environ.get('T16_CASES', ','.join(ALL_CASES)).split(','))
assert CASES and len(set(CASES)) == len(CASES) and set(CASES) <= set(ALL_CASES)
FIXTURE_SHA = '85ea13cf3c2f3d449ba55fa689ce4b5c8503fde5e99cb2b923d0ce3b012aa914'


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def save(path, value):
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + '\n')


def process_table():
    rows = subprocess.check_output(['ps', '-ax', '-o', 'pid=', '-o', 'ppid=', '-o', 'command='], text=True)
    return {int(p): {'ppid': int(pp), 'command': cmd} for line in rows.splitlines()
            for p, pp, cmd in [line.strip().split(None, 2)]}


def chrome_capture(runtime):
    profile, = runtime.glob('decision-browser-rust-cdp-*')
    assert profile.is_dir() and not profile.is_symlink()
    table = process_table()
    pids = {p for p, row in table.items() if f'--user-data-dir={profile}' in row['command']}
    primary = [p for p in pids if ' --type=' not in table[p]['command']]
    assert len(primary) == 1 and ('Google Chrome' in table[primary[0]]['command'] or 'chrome' in table[primary[0]]['command'])
    while True:
        descendants = {p for p, row in table.items() if row['ppid'] in pids}
        if descendants <= pids:
            break
        pids |= descendants
    lines = (profile / 'DevToolsActivePort').read_text().splitlines()
    return {'profile': str(profile), 'pids': sorted(pids), 'primary_pid': primary[0],
            'port': int(lines[0]), 'observed_at': time.time(),
            'command_sha256': {str(p): hashlib.sha256(table[p]['command'].encode()).hexdigest() for p in pids}}


def cleanup_state(witness, runtime):
    table = process_table()
    profiles = list(runtime.glob('decision-browser-rust-cdp-*'))
    alive = [] if not witness else [p for p in witness['pids'] if p in table]
    refused = witness is None
    if witness:
        try:
            with socket.create_connection(('127.0.0.1', witness['port']), timeout=.2):
                pass
        except ConnectionRefusedError:
            refused = True
    return {'profiles_remaining': [str(p) for p in profiles], 'observed_pids_remaining': alive,
            'devtools_connection_refused': refused, 'complete': not profiles and not alive and refused}


class ProviderHandler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        try:
            assert self.path == '/v1/systemone' and not self.headers.get('Authorization')
            size = int(self.headers['Content-Length'])
            assert 0 < size <= 1048576
            data = json.loads(self.rfile.read(size))
            assert data['model'] == 'nimble-latest'
            assert data['state']['goal'] == self.server.request['goal']
            assert self.server.request['start_url'] in json.dumps(data['state']['page'])
            assert len(self.server.decisions) < self.server.request['limits']['max_provider_calls']
            choices = data['questions']['action']['criteria']
            key, label = priorities.match_choice(choices, priorities.PRIORITIES[self.server.case], self.server.chosen)
            response = {'model': 'nimble-latest', 'usage': {'input_tokens': 1, 'output_tokens': 1},
                'answers': {'action': {'type': 'choice', 'choice': key, 'confidence': 1,
                'probabilities': {item: float(item == key) for item in choices}}}}
            self.server.decisions.append({'request': data, 'response': response, 'choice': label})
            save(self.server.output / 'browser-decisions.json', self.server.decisions)
            raw = json.dumps(response).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)
        except Exception as error:
            self.server.errors.append(repr(error))
            self.send_error(422)


@contextmanager
def fixture(name, output):
    executable = Path(os.environ.get('T16_FIXTURE', str(HERE / 'fixture-helper')))
    assert sha(executable) == os.environ.get('T16_FIXTURE_SHA', FIXTURE_SHA)
    with (output / 'fixture-stderr.log').open('w') as err:
        child = subprocess.Popen([str(executable), str(output), name], stdout=subprocess.PIPE, stderr=err, text=True)
        try:
            assert select.select([child.stdout], [], [], 5)[0], 'fixture readiness deadline'
            ready = json.loads(child.stdout.readline())
            request = json.loads((output / 'request.json').read_text())
            assert ready['url'] == request['start_url']
            yield request
        finally:
            (output / 'stop-fixture').touch()
            assert child.wait(timeout=10) == 0


def events_match(name, oracle, expected):
    if not oracle['success'] or oracle['expected'] != expected:
        return False
    observed = oracle['observed']
    if name != 'hotel':
        return observed == expected
    canonical = lambda items: Counter(json.dumps(x, sort_keys=True) for x in items)
    return bool(observed and len(observed) == len(expected) and observed[-1] == expected[-1]
                and canonical(observed[:-1]) == canonical(expected[:-1]))


def exercise(app, thread, caps, provider, runtime, output, request, name):
    forms, calls, snapshots = [], [], []
    witness = None
    current = None
    run_id = None
    def args(tool, arguments):
        calls.append({'tool': tool, 'arguments': arguments})
        return {'threadId': thread, 'server': 'decision_browser', 'tool': tool, 'arguments': arguments}
    def call(tool, arguments):
        envelope = app.call('mcpServer/tool/call', args(tool, arguments))
        assert envelope.get('isError', False) is False, envelope
        return envelope['structuredContent']
    try:
        assert caps['provider'] == 'local' and caps['provider_ready'] is True and caps['api_key_present'] is False, caps
        save(output / 'capabilities-before-start.json', caps)
        current = call('start_task', {'request': request})
        run_id = current['result']['run_id']
        save(output / 'started.json', current)
        assert current['pending_proposal'] is None and current['result']['terminal'] != 'awaiting_human_admission'
        deadline = time.monotonic() + request['limits']['max_seconds'] + 15
        while time.monotonic() < deadline:
            current = call('get_task', {'run_id': run_id})
            snapshots.append(current)
            assert current['result']['run_id'] == run_id
            proposal = current.get('pending_proposal')
            if proposal:
                parsed = urlsplit(request['start_url'])
                assert parsed.scheme == 'http' and parsed.hostname == '127.0.0.1' and parsed.port
                assert proposal['run_id'] == run_id and proposal['kind'] == 'beta'
                assert proposal['description'] == priorities.SCOPES[name][len(forms)]
                assert proposal['operation'] == 'click' and proposal['classification'] == 'unresolved'
                assert proposal['action_confirmation_eligible'] is True
                assert proposal['url'] == proposal['destination_url'] == request['start_url']
                assert proposal['document_origin'] == proposal['destination_origin'] == f'http://127.0.0.1:{parsed.port}'
                assert proposal['expires_at'] > time.time() and len(proposal['digest']) == 64
                assert proposal['proposal_id'] not in [f['proposal']['proposal_id'] for f in forms]
                if witness is None:
                    witness = chrome_capture(runtime)
                    save(output / 'chrome-before.json', witness)
                binding = {key: proposal[key] for key in ('run_id', 'proposal_id', 'digest')}
                present = app.request('mcpServer/tool/call', args('present_admission', binding))
                while True:
                    event = app.receive(15)
                    if 'method' not in event or 'id' not in event:
                        assert event.get('id') != present, 'presentation returned before form'
                        continue
                    assert event['method'] == 'mcpServer/elicitation/request'
                    params = event['params']
                    assert params['threadId'] == thread and params['serverName'] == 'decision_browser' and params['mode'] == 'form'
                    schema = params['requestedSchema']
                    assert schema == {'type':'object','properties':{'reviewed':{'type':'boolean','title':'Allow this browser action scope?'}},'required':['reviewed']}
                    displayed = json.loads(params['message'][params['message'].index('{'):])
                    assert displayed == proposal
                    records = [json.loads(line) for line in (output / 'mcp-stdio.jsonl').read_text().splitlines()]
                    raw_forms = [r['message'] for r in records if r['direction']=='from_server' and r['message'].get('method')=='elicitation/create'
                                 and r['message']['params']['message']==params['message']]
                    raw_form, = raw_forms
                    assert raw_form['params']['requestedSchema'] == {**schema, 'additionalProperties':False}
                    response = {'action':'accept','content':{'reviewed':True}}
                    forms.append({'proposal':proposal,'app_server_form':event,'raw_form':raw_form,
                                  'response':response,'source':'AUTOMATED_FIXTURE_CONSENT','answered_at':time.time()})
                    save(output / 'forms.json', forms)
                    app.proc.stdin.write(json.dumps({'id':event['id'],'result':response})+'\n')
                    app.proc.stdin.flush()
                    break
                while True:
                    response_event = app.receive(15)
                    assert not ('method' in response_event and 'id' in response_event), 'unexpected additional form'
                    if response_event.get('id') == present and 'method' not in response_event:
                        assert 'error' not in response_event and response_event['result']['isError'] is False
                        break
            terminal = current['result']
            if terminal['terminal'] not in {'queued','running','awaiting_human_admission'} and 'total' in terminal.get('timings',{}):
                break
            time.sleep(.05)
        terminal = current['result']
        save(output / 'terminal.json', terminal)
        assert terminal['terminal'] == terminal['functional'] == 'verified', terminal
        assert len(forms) == len(priorities.SCOPES[name])
        assert terminal['usage']['calls'] == len(provider.decisions) and not provider.errors
        artifacts = []
        for index, ident in enumerate(terminal['artifact_ids']):
            artifact = call('read_artifact', {'run_id':run_id,'artifact_id':ident,'channel':'structured'})
            raw = base64.b64decode(artifact['content'],validate=True)
            assert artifact['eof'] is True and artifact['offset']==0 and artifact['total_bytes']==len(raw)
            assert artifact['sha256'] == artifact['chunk_sha256'] == hashlib.sha256(raw).hexdigest()
            assert json.loads(raw) == {'checks_passed':len(request['checks'])}
            (output/f'artifact-{index}.json').write_bytes(raw)
            artifacts.append(artifact)
        assert artifacts
        due = time.monotonic()+8
        while True:
            cleanup = cleanup_state(witness,runtime)
            if cleanup['complete'] or time.monotonic()>due:
                break
            time.sleep(.05)
        save(output/'cleanup.json',cleanup)
        assert cleanup['complete'] and app.proc.poll() is None
        return {'case':name,'run_id':run_id,'terminal':terminal,'forms':forms,'artifacts':artifacts,
                'provider_calls':len(provider.decisions),'browser_choices':[d['choice'] for d in provider.decisions],
                'cleanup':cleanup,'start_task_calls':sum(c['tool']=='start_task' for c in calls),
                'startup_forms':0,'answer_source':'AUTOMATED_FIXTURE_CONSENT','native_human':False}
    finally:
        if run_id and current and current['result']['terminal'] in {'queued','running','awaiting_human_admission'}:
            call('cancel_task',{'run_id':run_id})
            due=time.monotonic()+10
            while time.monotonic()<due:
                current=call('get_task',{'run_id':run_id})
                if 'total' in current['result'].get('timings',{}) and cleanup_state(witness,runtime)['complete']:
                    break
                time.sleep(.05)
            save(output/'failure-cleanup-terminal.json',current)
            save(output/'failure-cleanup.json',cleanup_state(witness,runtime))
        save(output/'calls.json',calls)
        save(output/'snapshots.json',snapshots)
        save(output/'app-server-events.json',app.received)


def run_case(name):
    output=OUT/name
    output.mkdir(mode=0o700)
    result=None
    try:
        with fixture(name,output) as request:
            with ThreadingHTTPServer(('127.0.0.1',0),ProviderHandler) as provider:
                provider.case,provider.request,provider.output=name,request,output
                provider.decisions,provider.errors,provider.chosen=[],[],set()
                worker=threading.Thread(target=provider.serve_forever,daemon=True)
                worker.start()
                try:
                    profile=output/'provider.json'
                    save(profile,{'version':1,'provider':'local','model':'nimble-latest','endpoint':f'http://127.0.0.1:{provider.server_port}/v1/systemone'})
                    profile.chmod(0o600)
                    with PROBE['installed_candidate'](profile) as (codex,project,env,expected):
                        assert PROBE['command']([codex,'--version'],project,env).strip()=='codex-cli 0.175.0'
                        config=project/'.codex/config.toml'
                        record=tomllib.loads(config.read_text())['mcp_servers']['decision_browser']
                        installed=Path(record['command'])
                        assert sha(installed)==PROBE['BINARY_SHA'] and record['args']==['serve','--admission','task_scope']
                        save(output/'installed.json',{'binary_sha256':sha(installed),'args':record['args'],'package_sha256':PROBE['ARCHIVE_SHA']})
                        managed_bytes = config.read_bytes()
                        save(output/'installer-registration.json', {'sha256':hashlib.sha256(managed_bytes).hexdigest(), 'registration':record})
                        local_env = {key:env[key] for key in ('DECISION_BROWSER_CONFIG_FILE','DECISION_BROWSER_CHROME','TMPDIR')}
                        relay = {'command':sys.executable,'args':[str(HERE/'mcp_recording_proxy.py'),str(output/'mcp-stdio.jsonl'),str(installed),*record['args']], 'env':local_env}
                        toml = '{' + ','.join(json.dumps(key)+'='+json.dumps(value) for key,value in relay.items() if key!='env')
                        toml += ',env={' + ','.join(json.dumps(key)+'='+json.dumps(value) for key,value in local_env.items()) + '}}'
                        override = project.parent/'test-relay-config.txt'
                        override.write_text('mcp_servers.decision_browser='+toml)
                        env['T16_APPSERVER_CONFIG_OVERRIDE']=str(override)
                        save(output/'relay-config.json', {'installed_registration_unmodified':config.read_bytes()==managed_bytes,'relay':relay})
                        observed,_=PROBE['verify_app_server'](codex,project,env,expected,
                            lambda app,thread,caps:exercise(app,thread,caps,provider,Path(env['TMPDIR']),output,request,name))
                        assert config.read_bytes() == managed_bytes
                        save(output/'registration-preserved.json', {'same_bytes':True,'sha256':hashlib.sha256(managed_bytes).hexdigest()})
                        result={**observed,'codex_binary_sha256':sha(Path(codex).resolve()),'status':'OBSERVED'}
                finally:
                    provider.shutdown();worker.join(timeout=5)
                    save(output/'provider-errors.json',provider.errors)
        oracle=json.loads((output/'oracle.json').read_text())
        expected=next(c['expected_events'] for c in json.loads((HERE/'frozen/fixtures/cases.json').read_text())['cases'] if c['name']==name)
        assert events_match(name,oracle,expected),oracle
        result.update(oracle=oracle,status='PASS')
        save(output/'summary.json',result)
        print(json.dumps({'case':name,'status':'PASS','run_id':result['run_id'],'forms':len(result['forms']),'oracle':oracle}),flush=True)
        return result
    except Exception as error:
        save(output/'summary.json',{'case':name,'status':'FAIL_FIRST_ATTEMPT','error':repr(error),'observed':result})
        (output/'traceback.txt').write_text(traceback.format_exc())
        raise


def preservation():
    home=Path.home()
    paths=['.codex/config.toml','.claude.json','.mcp.json','.agents/skills/decision-browser/SKILL.md','.claude/skills/decision-browser/SKILL.md']
    table=process_table()
    foreign={str(pid):hashlib.sha256(row['command'].encode()).hexdigest() for pid,row in table.items()
             if '/Google Chrome.app/Contents/MacOS/Google Chrome' in row['command'] and ' --type=' not in row['command']}
    return {'user_registry_sha256':{p:sha(home/p) if (home/p).is_file() else None for p in paths},'foreign_primary_chrome':foreign}


def main():
    assert not OUT.exists(), 'first attempts already exist'
    OUT.mkdir(parents=True)
    frozen=json.loads((HERE/'frozen-sources.json').read_text())
    assert frozen['source_commit']==PROBE['SOURCE']
    for entry in frozen['files']:
        assert sha(HERE/'frozen'/entry['path'])==entry['sha256']
    before=preservation();save(OUT/'preservation-before.json',before)
    results=[]
    try:
        for name in CASES:
            results.append(run_case(name))
    finally:
        after=preservation();save(OUT/'preservation-after.json',after)
        assert after==before,'user registry or foreign Chrome changed'
    assert len({r['run_id'] for r in results})==len(CASES)
    receipt={'status':('PASS_SYNTHETIC_NATIVE_CODEX_TASK_SCOPE_SEVEN' if CASES==ALL_CASES else 'PASS_SYNTHETIC_NATIVE_CODEX_TASK_SCOPE_SUBSET'),'source_commit':PROBE['SOURCE'],
             'source_tree':frozen['source_tree'],'archive_sha256':PROBE['ARCHIVE_SHA'],
             'registered_binary_sha256':PROBE['BINARY_SHA'],'fixture_sha256':os.environ.get('T16_FIXTURE_SHA',FIXTURE_SHA),
             'codex_version':'codex-cli 0.175.0','cases':results,'answer_source':'AUTOMATED_FIXTURE_CONSENT',
             'native_human':False,'human_T16':'PENDING','paid_T15':'PENDING','paid_calls':0,
             'external_provider_calls':0,'model_turns_started':0,'startup_forms':0,
             'original_rules_unchanged':True,'preservation':after,
             'sources':{p.name:sha(p) for p in HERE.glob('*.py')}}
    save(OUT/'summary.json',receipt)
    print(json.dumps({'status':receipt['status'],'passed':len(results)}),flush=True)


if __name__=='__main__':
    main()
