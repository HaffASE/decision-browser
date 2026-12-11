"""Independent raw-wire audit of the seven first real task runs, never rerun a task."""
import base64
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import runpy
import socket
import subprocess
from urllib.parse import urlsplit

HERE=Path(__file__).resolve().parent
ROOT=Path(os.environ['T16_SEVEN_EVIDENCE']).resolve().parent
FINAL=HERE
CASES=('calendar','hotel','autocomplete','consent','delayed_menu','below_fold','article')
PRIORITIES=runpy.run_path(str(FINAL/'priorities.py'))
SOURCE='818cff58f1db11a4ad80440168cd6987c4cea61c'
TREE='a83a674f10d9f9527a5e733b73ace7a9232b3787'
ARCHIVE_SHA='051a18ade918fbbce182467207193784c3c5b12e55c60d54e0013c897c8d5dad'
BINARY_SHA='ef6917768b2aaff88e746eff65f788b727c7fabe89dad4cb6184f322107b0795'


def read(path):
    return json.loads(path.read_text())


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def objects(value):
    if isinstance(value,dict):
        yield value
        for item in value.values():
            yield from objects(item)
    elif isinstance(value,list):
        for item in value:
            yield from objects(item)


def validate_fixture_form(proposal, request, run_id, answered_at):
    parsed=urlsplit(request['start_url'])
    assert parsed.scheme=='http' and parsed.hostname=='127.0.0.1' and parsed.port
    assert proposal['run_id']==run_id and proposal['kind']=='beta'
    assert proposal['operation']=='click' and proposal['classification']=='unresolved'
    assert proposal['action_confirmation_eligible'] is True
    assert proposal['url']==proposal['destination_url']==request['start_url']
    assert proposal['document_origin']==proposal['destination_origin']==f'http://127.0.0.1:{parsed.port}'
    assert len(proposal['digest'])==64 and set(proposal['digest'])<=set('0123456789abcdef')
    assert answered_at<proposal['expires_at']


def audit_case(name,table):
    folder=ROOT/'first-attempts'/name
    records=[json.loads(line) for line in (folder/'mcp-stdio.jsonl').read_text().splitlines()]
    incoming=[r['message'] for r in records if r['direction']=='to_server']
    outgoing=[r['message'] for r in records if r['direction']=='from_server']
    calls=[m for m in incoming if m.get('method')=='tools/call']
    starts=[m for m in calls if m['params']['name']=='start_task']
    assert len(starts)==1
    request=read(folder/'request.json')
    assert starts[0]['params']['arguments']=={'request':request}
    caps=read(folder/'capabilities-before-start.json')
    assert caps['admission_mode']=='task_scope' and caps['provider']=='local' and caps['provider_ready'] is True
    assert caps['api_key_present'] is False
    started=read(folder/'started.json')
    assert started['pending_proposal'] is None and started['result']['terminal']!='awaiting_human_admission'
    terminal=read(folder/'terminal.json')
    run=terminal['run_id']
    assert run==started['result']['run_id'] and terminal['terminal']==terminal['functional']=='verified'
    ids={o['run_id'] for m in outgoing for o in objects(m.get('result',{}).get('structuredContent',{})) if 'run_id' in o}
    assert ids=={run}
    forms=[m for m in outgoing if m.get('method')=='elicitation/create']
    parsed=[json.loads(f['params']['message'][f['params']['message'].index('{'):]) for f in forms]
    assert [p['description'] for p in parsed]==PRIORITIES['SCOPES'][name]
    assert all(p['kind']=='beta' and p['run_id']==run for p in parsed)
    assert len({p['proposal_id'] for p in parsed})==len(parsed)
    bindings=[{k:p[k] for k in ('run_id','proposal_id','digest')} for p in parsed]
    assert [m['params']['arguments'] for m in calls if m['params']['name']=='present_admission']==bindings
    pending=[o['pending_proposal'] for m in outgoing for o in objects(m.get('result',{}).get('structuredContent',{})) if isinstance(o.get('pending_proposal'),dict)]
    app_forms=read(folder/'forms.json')
    assert len(app_forms)==len(forms)
    for f,p,app in zip(forms,parsed,app_forms):
        validate_fixture_form(p,request,run,app['answered_at'])
        assert p in pending and app['proposal']==p and app['raw_form']==f
        assert app['source']=='AUTOMATED_FIXTURE_CONSENT'
        message=app['app_server_form']['params']['message']
        assert json.loads(message[message.index('{'):])==p
        replies=[m for m in incoming if m.get('id')==f['id'] and 'result' in m]
        assert len(replies)==1 and replies[0]['result']=={'action':'accept','content':{'reviewed':True}}
        assert app['answered_at']<p['expires_at']
        schema=f['params']['requestedSchema']
        assert schema['required']==['reviewed'] and schema['additionalProperties'] is False
        assert schema['properties']['reviewed']['type']=='boolean'
    oracle=read(folder/'oracle.json')
    spec=next(c for c in read(FINAL/'frozen/fixtures/cases.json')['cases'] if c['name']==name)
    assert oracle['success'] and oracle['expected']==spec['expected_events']
    observed=oracle['observed'];expected=spec['expected_events']
    if name=='hotel':
        canonical=lambda xs:Counter(json.dumps(x,sort_keys=True) for x in xs)
        assert len(observed)==len(expected) and observed[-1]==expected[-1]
        assert canonical(observed[:-1])==canonical(expected[:-1])
    else:
        assert observed==expected
    artifact_calls=[m for m in calls if m['params']['name']=='read_artifact']
    assert len(artifact_calls)==len(terminal['artifact_ids'])>0
    artifacts=[]
    for index,m in enumerate(artifact_calls):
        assert m['params']['arguments']=={'run_id':run,'artifact_id':terminal['artifact_ids'][index],'channel':'structured'}
        response,=[o['result'] for o in outgoing if o.get('id')==m['id'] and 'result' in o]
        assert response.get('isError',False) is False
        chunk=response['structuredContent'];raw=base64.b64decode(chunk['content'],validate=True)
        assert chunk['eof'] and chunk['offset']==0 and chunk['total_bytes']==len(raw)
        assert hashlib.sha256(raw).hexdigest()==chunk['sha256']==chunk['chunk_sha256']
        assert json.loads(raw)=={'checks_passed':len(request['checks'])}
        artifacts.append({'artifact_id':chunk['id'],'bytes':len(raw),'sha256':chunk['sha256']})
        (ROOT/f'audited-{name}-artifact-{index}.json').write_bytes(raw)
    witness=read(folder/'chrome-before.json')
    assert not Path(witness['profile']).exists() and not set(witness['pids'])&set(table)
    try:
        with socket.create_connection(('127.0.0.1',witness['port']),timeout=.2):
            raise AssertionError('owned DevTools listener remains')
    except ConnectionRefusedError:
        pass
    installed=read(folder/'installed.json')
    assert installed['binary_sha256']==BINARY_SHA and installed['package_sha256']==ARCHIVE_SHA
    assert installed['args']==['serve','--admission','task_scope']
    assert read(folder/'relay-config.json')['installed_registration_unmodified']
    relay=read(folder/'relay-config.json')['relay']
    assert set(relay['env'])=={'DECISION_BROWSER_CONFIG_FILE','DECISION_BROWSER_CHROME','TMPDIR'}
    profile=read(folder/'provider.json')
    endpoint=urlsplit(profile['endpoint'])
    assert profile['provider']=='local' and profile['model']=='nimble-latest'
    assert endpoint.scheme=='http' and endpoint.hostname=='127.0.0.1' and endpoint.port
    assert endpoint.path=='/v1/systemone'
    assert read(folder/'registration-preserved.json')['same_bytes'] is True
    cleanup=read(folder/'cleanup.json')
    assert cleanup['complete'] and cleanup['profiles_remaining']==cleanup['observed_pids_remaining']==[]
    assert cleanup['devtools_connection_refused'] is True
    assert not read(folder/'provider-errors.json')
    decisions=read(folder/'browser-decisions.json') if (folder/'browser-decisions.json').exists() else []
    assert terminal['usage']['calls']==len(decisions)
    if name=='hotel':
        assert sum(event['name']=='search' for event in observed)==1
        assert observed[-1]['name']=='property' and observed[-1]['data']['property']=='casa-flora'
    return {'case':name,'run_id':run,'terminal':'verified','forms':len(forms),'startup_forms':0,
            'steps':terminal['usage']['steps'],'local_provider_calls':len(decisions),
            'oracle':oracle,'artifacts':artifacts,'answer_source':'AUTOMATED_FIXTURE_CONSENT',
            'owned_profile_and_observed_pids_gone':True,'owned_devtools_refused':True,
            'raw_case_directory':str(folder.relative_to(ROOT)),
            'harness_first_summary_status':read(folder/'summary.json')['status'],
            'calendar_postprocessing_error_preserved':False,
            'raw_files_sha256':{p.name:sha(p) for p in folder.iterdir() if p.is_file()}}


def main():
    from validate_inputs import verify_payload
    verify_payload(HERE)
    evidence = ROOT/'first-attempts'
    assert read(evidence/'preservation-before.json')==read(evidence/'preservation-after.json')
    table={int(row.split(None,1)[0]) for row in subprocess.check_output(['ps','-ax','-o','pid='],text=True).splitlines()}
    results=[audit_case(name,table) for name in CASES]
    assert len({r['run_id'] for r in results})==7
    assert all(r['harness_first_summary_status']=='PASS' for r in results)
    summary=read(evidence/'summary.json')
    assert summary['status']=='PASS_SYNTHETIC_NATIVE_CODEX_TASK_SCOPE_SEVEN'
    assert summary['source_commit']==SOURCE and summary['source_tree']==TREE
    assert summary['fixture_sha256']=='c254aeb696595f5d7f85370c09caa469d4e04f8df94f70f4ef35fd504476584a'
    assert summary['archive_sha256']==ARCHIVE_SHA and summary['registered_binary_sha256']==BINARY_SHA
    assert summary['answer_source']=='AUTOMATED_FIXTURE_CONSENT' and summary['native_human'] is False
    assert summary['human_T16']==summary['paid_T15']=='PENDING'
    assert summary['paid_calls']==summary['external_provider_calls']==summary['model_turns_started']==summary['startup_forms']==0
    assert all(r['codex_binary_sha256']=='fa832e9d70ff4dd36ae29ac1fa3bfa58f37d4a54e5c0ebfa7b05829bdadf28b0' for r in summary['cases'])
    allowed={'initialize','initialized','thread/start','mcpServerStatus/list','mcpServer/tool/call'}
    assert all(set(r['app_server_methods'])<=allowed and not r['unexpected_app_server_requests']
               and r['admission_mode']=='task_scope' and r['credential_present'] is False for r in summary['cases'])
    receipt={'status':'PASS_FIRST_REAL_TASKS_NATIVE_UBUNTU_CODEX_TASK_SCOPE_SEVEN',
             'source_commit':SOURCE,'source_tree':TREE,'cases':results,'first_real_tasks':7,'passed':7,
             'answer_source':'AUTOMATED_FIXTURE_CONSENT','human_T16':'PENDING','paid_T15':'PENDING',
             'native_human':False,'paid_calls':0,'external_provider_calls':0,'model_turns_started':0,
             'physical_input_command_counter':'NOT_INSTRUMENTED; product steps and fixture effects observed separately',
             'audit_sha256':sha(Path(__file__))}
    print(json.dumps(receipt,indent=2,sort_keys=True))


if __name__=='__main__':
    main()
