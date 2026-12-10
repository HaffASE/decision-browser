"""Exact public packet and four shortened native deadline first-case proofs."""
import argparse
import hashlib
import json
from pathlib import Path
import re

SOURCE='aa87ece2878ded0b08362456d49e79d7a4ffd799'
TREE='7b18e392343d29fada3923189b6623b280e08cb1'
REF='refs/heads/codex/t19-deadline-aa87ece-linux-keyless-wall75-20261210'
JOB='t19-deadline-linux-amd64'
EVIDENCE_NAME='t19-deadline-linux-evidence'
PACKAGE='decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz'
BUNDLE='decision-browser-0.4.0-x86_64-unknown-linux-gnu'
ARCHIVE_SHA='9814068cc83f7098362b94ee9b5dcfe1bebfccbdabba0ca8c64e01f5cc6c9005'
BINARY_SHA='6bead67b8636ad274cd43b6a3f8deef4e67c6112449b37741bced9cff9727bdf'
CHROME_ARCHIVE_SHA='ba295919382ff9695960754ef033405f1143183b7e2801aeafa73371850e7e88'
CHROME_BINARY_SHA='eee6647fcd39aee31cbc3e343fc9bf36193baf72d7d984bd6cbf4d131711fcf9'
WHEEL_SHA='e16a07fe2a4fe74f377937658bf4ea2f00bb6fa10cfc10228578e7b60fecd1ed'
LOCK_SHA='9dbfe69596f35e8a65cb241cdbcf295c22b684964ce572f68b4280da28f78835'
LIMITS={'max_steps':24,'max_provider_calls':12,'max_seconds':75,'max_input_bytes':131072}


def sha(data): return hashlib.sha256(data).hexdigest()

def read(path): return json.loads(path.read_bytes())


def chrome_arguments(binary,profile):
    return [str(binary),'--headless=new','--remote-debugging-port=0','--remote-debugging-address=127.0.0.1','--user-data-dir='+str(profile),
            '--no-first-run','--no-default-browser-check','--disable-background-networking','--disable-component-update',
            '--disable-sync','--metrics-recording-only','--window-size=900,700','about:blank']


def requirements(data):
    declarations={};current=None
    for line in data.decode().splitlines():
        if not line: continue
        head=re.fullmatch(r'([A-Za-z0-9_-]+)==([A-Za-z0-9_.+-]+) \\',line)
        if head:
            name,version=head.groups();name=name.replace('_','-').lower();assert name not in declarations
            declarations[name]={'version':version,'sha256':[]};current=name;continue
        digest=re.fullmatch(r'    --hash=sha256:([a-f0-9]{64})(?: \\)?',line)
        assert digest and current is not None
        declarations[current]['sha256'].append(digest.group(1))
    assert declarations and all(row['sha256'] for row in declarations.values())
    return declarations


def handoff(payload):
    pins=read(payload/'payload-pins.json');assert pins['source_commit']==SOURCE and pins['source_tree']==TREE
    assert {p.name for p in payload.iterdir()}==set(pins['files'])|{'payload-pins.json'}
    for name,digest in pins['files'].items():
        path=payload/name;assert path.is_file() and not path.is_symlink() and sha(path.read_bytes())==digest,name
    lock=(payload/'requirements-linux.txt').read_bytes();assert sha(lock)==LOCK_SHA
    packages=requirements(lock);assert packages['jev-ra']=={'version':'0.2.8','sha256':[WHEEL_SHA]}
    assert packages['browser-harness']['version']=='0.1.13'
    return pins


def classify_observation(native,independent):
    """Preserve native stop semantics instead of treating every empty target as proof."""
    if native.get('bootstrap_error') is not None or not independent:
        return {'status':'INCOMPLETE_BOOTSTRAP_OR_CLEANUP','accepted_shared_cutoff':False}
    observed=native.get('observed') or {};error=observed.get('original_error')
    started=independent.get('started_monotonic_ns')
    if not isinstance(started,int) or not error:
        return {'status':'INCOMPLETE_NO_ORIGINAL_CUTOFF_OBSERVATION','accepted_shared_cutoff':False}
    elapsed=(error['monotonic_ns']-started)/1e9
    retained={'original_error_type':error['type'],'original_error_message':error['message'],'original_error_elapsed_seconds':elapsed,
              'native_client_disconnected_responses':[row['ordinal'] for row in independent.get('provider_http',[]) if row.get('client_write')=='client_disconnected']}
    accepted=any(event.get('accepted') for event in independent.get('deadline_events',[]))
    if elapsed<75.0 or accepted or observed.get('native_result') is not None:
        return dict(retained,status='INCOMPLETE_PREMATURE_NATIVE_TERMINAL_OR_ERROR',accepted_shared_cutoff=False)
    allowed=error['type']=='DeadlineElapsed' and error['message'].startswith('Original deadline elapsed during ')
    allowed=allowed or (error['type']=='TimeoutError' and error['message'].startswith('original ') and ' observation timeout ' in error['message'])
    return dict(retained,status='OBSERVED_COMMON_75_SECOND_CUTOFF' if allowed else 'INCOMPLETE_NATIVE_ERROR_AT_OR_AFTER_CUTOFF',accepted_shared_cutoff=allowed)


def raw_wait_phase(payload,engine):
    state=payload['state']
    history=state['page'].get('recent_actions',[]) if engine=='decision-browser' else state.get('recent_actions',[])
    if engine=='decision-browser':
        assert all(isinstance(item,str) for item in history)
        completed=sum(item=='Wait for a changing page' or item.startswith('Wait again.') for item in history)
    else:
        assert all(isinstance(item,dict) for item in history)
        completed=sum(item.get('kind')=='wait' for item in history)
    assert 0<=completed<=2
    return completed,history


def validate_case(root,engine):
    from deadline_case import GOAL, MODEL, START_PAGE, TARGET_PAGE, FIRST_DOCUMENT_AT_SECONDS, WAIT_RESPONSE_AT_SECONDS, LATE_CLICK_AT_SECONDS
    native=read(root/'native-case.json');independent=read(root/'independent-case.json')
    assert independent==read(root/'deadline-case.json')
    assert native['engine']==engine and native['late'] is True and native['native_attempts']==1
    assert native['diagnostic_seconds']==75.0 and native['product_configured_limits']==LIMITS
    assert native['bootstrap_error'] is None and native['owned_processes_remaining']==native['profiles_remaining']==[]
    assert native['external_provider_calls']==native['paid_calls']==native['scored_t19_trials']==0
    observed=native['observed'];assert observed and observed['native_result'] is None
    assert independent['engine']==('db' if engine=='decision-browser' else 'jev') and independent['late'] is True
    assert independent['timeout_seconds']==75.0 and independent['shortened_diagnostic'] is False and independent['injected_test_clock'] is False
    assert FIRST_DOCUMENT_AT_SECONDS==4.0 and WAIT_RESPONSE_AT_SECONDS==(28.0,52.0) and LATE_CLICK_AT_SECONDS==76.0
    assert independent['first_document_not_before_seconds']==FIRST_DOCUMENT_AT_SECONDS and independent['wait_reply_schedule_seconds']==list(WAIT_RESPONSE_AT_SECONDS)
    assert independent['click_reply_at_seconds']==76.0 and independent['goal']==GOAL and independent['model']==MODEL
    assert independent['start_page_sha256']==sha(START_PAGE) and independent['target_page_sha256']==sha(TARGET_PAGE)
    assert independent['fixture_effect_posts']==independent['provider_errors']==[]
    assert not any(row['path']=='/target' for row in independent['fixture_gets'])
    starts=[row for row in independent['fixture_gets'] if row['path']=='/start'];assert len(starts)==1
    assert starts[0]['response_finished_elapsed_seconds']>=FIRST_DOCUMENT_AT_SECONDS and starts[0]['response_status']==200
    assert all(row['monotonic_ns']>=independent['started_monotonic_ns'] for row in independent['fixture_gets'])
    listener=independent['listener_cleanup']
    assert listener['closed'] and listener['handlers_joined'] and listener['listener_thread_alive'] is False
    assert listener['finished_monotonic_ns']>=independent['started_monotonic_ns']+76_000_000_000
    gate=independent['gate'];requests=gate['requests'];rows=independent['provider_http']
    assert 3<=requests['admitted_model_handler_requests']<=12 and requests['admitted_model_handler_bytes']<=131072
    assert requests['incoming_requests']==len(rows) and requests['incoming_request_bytes']==sum(row['bytes'] for row in rows)
    assert requests['incoming_requests']>=requests['admitted_model_handler_requests']
    responses={row['incoming_ordinal']:row for row in gate['responses']}
    assert all(row['elapsed_seconds']<75.0 or row['released_to_caller'] is False for row in gate['responses'])
    phases=set();wait_history=[];withheld=[]
    for row in rows:
        raw=(root/('provider-request-'+str(row['ordinal'])+'.json')).read_bytes()
        assert sha(raw)==row['sha256'] and len(raw)==row['bytes']
        payload=json.loads(raw);assert payload['model']==MODEL and payload['state']['goal']==GOAL
        phase,history=raw_wait_phase(payload,engine)
        page=payload['state']['page']['page'] if engine=='decision-browser' else payload['state']['page']
        assert page['url']==independent['fixture_url']
        if 'operation' not in row:
            assert row['released_model_response'] is False and row['response_status']==409 and row.get('refusal')=='AdmissionDenied'
            continue
        assert row['completed_wait_actions']==phase
        phases.add(phase)
        expected='WAIT' if phase<2 else 'CLICK';due=(*WAIT_RESPONSE_AT_SECONDS,LATE_CLICK_AT_SECONDS)[phase]
        assert row['operation']==expected and row['scheduled_ready_elapsed_seconds']==due
        assert row['scripted_response_ready_elapsed_seconds']>=due
        active_seconds=(row['scripted_response_ready_monotonic_ns']-row['handler_started_monotonic_ns'])/1e9
        assert 0<=active_seconds<25.0, 'owned_handler_active_gap_reached_stock_25_second_request_ceiling'
        assert row['received_monotonic_ns']>=independent['started_monotonic_ns']
        answer=row['scripted_response']['answers']
        if engine=='decision-browser':
            criteria=payload['questions']['action']['criteria'];selected=answer['action']
            assert selected['type']=='choice' and selected['choice'] in criteria
            label=criteria[selected['choice']]
            assert label==('Wait for a changing page' if phase<2 else 'Click "Continue"; path "/target"')
        else:
            assert answer['operation']['choice']==expected and expected in payload['questions']['operation']['criteria']
        if phase<2:
            assert row['released_model_response'] is True and row['response_status']==200
            assert responses[row['ordinal']]['released_to_caller'] is True and responses[row['ordinal']]['elapsed_seconds']<75.0
        else:
            assert 'Ready: checkpoint 2 of 2' in page['text']
            assert row['released_model_response'] is False and row['response_status']==409 and row.get('refusal')=='DeadlineElapsed'
            assert responses[row['ordinal']]['released_to_caller'] is False and responses[row['ordinal']]['elapsed_seconds']>=76.0
            withheld.append(row['ordinal'])
        wait_history.append({'ordinal':row['ordinal'],'completed_wait_actions':phase,'raw_history':history,'operation':expected,
                             'scheduled_ready_elapsed_seconds':due,'actual_ready_elapsed_seconds':row['scripted_response_ready_elapsed_seconds'],
                             'released_model_response':row['released_model_response'],'client_write':row.get('client_write'),'handler_active_seconds':active_seconds})
    assert phases=={0,1,2} and withheld
    first='start_task' if engine=='decision-browser' else 'browser_open'
    assert observed['methods'].count(first)==1
    dispatch=observed['dispatch'];assert dispatch and dispatch[0]['tool']==first
    assert dispatch[0]['sent_monotonic_ns']>=independent['started_monotonic_ns'] and all(row['elapsed_seconds']<75.0 for row in dispatch)
    classification=classify_observation(native,independent)
    assert native['native_observation']==classification and classification['accepted_shared_cutoff'] is True, classification
    assert read(root/'original-error-before-cleanup.json')==observed['original_error']
    assert not any(event['accepted'] for event in independent['deadline_events'])
    if engine=='decision-browser':
        assert observed['registration_uninstalled'] is True
        installed=read(root/'installed.json');assert installed['installed_sha256']==BINARY_SHA and installed['launched_registered_command'] is True
        assert installed['registration']['args']==['serve','--admission','task_scope']
        request=read(root/'request.json');assert request['limits']==LIMITS and request['mode']=='isolated' and request['goal']==GOAL
        browser=read(root/'browser-observation.json');assert browser['processes'] and all(row['executable_sha256']==CHROME_BINARY_SHA for row in browser['processes'])
        assert browser['cdp_version']['Browser']=='Chrome/160.0.8195.19'
    else:
        assert observed['viewport_configuration']=={'JEV_RA_VIEWPORT':'900x557','scope':'mcp_child_only'}
        assert read(root/'browser-version.json')['Browser']=='Chrome/160.0.8195.19'
        chrome,=[row for row in native['processes'] if row['role']=='chrome']
        assert chrome['command']==chrome_arguments(chrome['command'][0],Path(chrome['command'][4].split('=',1)[1]))
    return {'engine':engine,'status':'PASS_NATIVE_COMMON_75_SECOND_RESPONSE_OBSERVATION_CUTOFF','observed_target_gets':0,
            'incoming_http_attempts':requests['incoming_requests'],'incoming_http_bytes':requests['incoming_request_bytes'],
            'admitted_model_handler_requests':requests['admitted_model_handler_requests'],'admitted_model_handler_bytes':requests['admitted_model_handler_bytes'],
            'raw_wait_history':wait_history,'withheld_click_ordinals':withheld,'native_observation':classification,
            'native_own_output_retained_during_cleanup':observed.get('native_cleanup_output'),
            'native_own_output_scope':'original native/cancel result retained separately from the external withheld response and wrapper timeout',
            'physical_input_claim_limit':native['physical_input_claim_limit']}


def validate(root):
    host=read(root/'native-host.json')
    assert host['system']=='Linux' and host['machine']=='x86_64' and host['ubuntu']=='22.04' and host['uid']!=0
    assert host['github_job']==JOB and host['github_run_attempt']==1 and host['source_commit']==SOURCE and host['source_tree']==TREE
    chrome=read(root/'chrome-input.json');assert chrome['download']['sha256']==CHROME_ARCHIVE_SHA
    assert chrome['extracted']['binary_sha256']==CHROME_BINARY_SHA and chrome['sandbox_disabled'] is False
    deps=read(root/'dependency-verification.json');assert deps['jev_ra_wheel_sha256']==WHEEL_SHA
    assert deps['installed']['jev-ra']['version']=='0.2.8' and deps['installed']['browser-harness']['version']=='0.1.13'
    cases=[validate_case(root/'cases'/(engine+'-late'),engine) for engine in ('decision-browser','jev-ra')]
    runs=read(root/'case-runs.json');assert len(runs)==2 and all(row['native_attempts']==1 and row['exit_code']==0 for row in runs)
    assert {row['name'] for row in runs}=={'decision-browser-late','jev-ra-late'} and len({row['runtime'] for row in runs})==2
    cleanup=read(root/'runtime-cleanup.json');assert cleanup['remaining_owned_processes']==[] and cleanup['all_owned_roots_removed'] is True
    return {'status':'PASS_TWO_NATIVE_COMMON_75_SECOND_RESPONSE_OBSERVATION_CUTOFFS','source_commit':SOURCE,'source_tree':TREE,
            'common_deadline_seconds':75.0,'product_configured_limits':LIMITS,'cases':cases,
            'positive_anchor_reference':'separate immutable V2 12-second candidate/native evidence',
            'direct_physical_input_cutoff_proven':False,'step_cap_or_general_t19_proven':False,'actual_paired_trials':0,'paid_calls':0,'external_provider_calls':0}


if __name__=='__main__':
    parser=argparse.ArgumentParser();parser.add_argument('--payload',type=Path,required=True);parser.add_argument('--evidence',type=Path);args=parser.parse_args()
    handoff(args.payload)
    if args.evidence:print(json.dumps(validate(args.evidence),indent=2))
