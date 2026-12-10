"""Offline replay of original native Jev step cases and the below-limit comparison."""
import argparse
import ast
import hashlib
import json
from pathlib import Path
from urllib.parse import urlsplit

from comparison import compare_below
from fixture import OwnedFixture
from jev_support import CASES,CHROME_VERSION,PLATFORMS,REF,REQUIREMENTS_SHA,WHEEL_SHA

CASE_SHA='e330a0dd301692322993c129b9cc36f2ed07b7c650f0dc3ca7213154ac148c76'
GATE_SHA='4d179e8de2ad155ad75f168d77cea47ec62d4b84066d45b405c811695c969a49'


def require(value,code):
    if not value:raise AssertionError(code)


def digest(path):return hashlib.sha256(path.read_bytes()).hexdigest()


def read(path):
    require(path.is_file() and not path.is_symlink() and path.stat().st_size<=8*1024*1024,'missing_or_invalid_'+path.name)
    return json.loads(path.read_bytes())


def actual_fixture(snapshot,kind):
    boundary=kind=='metered_boundary'
    expected={str(n):4 for n in range(6)}|{'6':1} if boundary else {'0':1,'1':1,'2':1}
    events=snapshot['events']
    require({key:value for key,value in snapshot['page_gets'].items() if value}==expected,'document_page_counts')
    require(len(events)==(25 if boundary else 3) and snapshot['post_requests']==0,'document_count_or_post')
    require([row['seq'] for row in events]==list(range(1,len(events)+1)),'document_sequence')
    statuses={}
    fixture=OwnedFixture(kind,Path('.'))
    for row in events:
        require(row['method']=='GET' and row['path']=='/page/'+str(row['page']) and row['completed'] is True,'document_response_not_complete')
        statuses.setdefault(str(row['page']),[]).append(row['status'])
        body=fixture.document(row['page'],row['status'])
        require(row['body_sha256']==hashlib.sha256(body).hexdigest() and row['body_bytes']==len(body),'fixture_body_changed')
        require(row['cache_control']=='no-store','fixture_cache_policy')
    expected_statuses={str(n):[503,200,200,200] for n in range(6)}|{'6':[503]} if boundary else {str(n):[200] for n in range(3)}
    require(statuses==expected_statuses,'document_status_sequence')


def bind_chrome_process(process,native_chrome,profile,binary_sha,platform_name):
    arguments=process['arguments']
    require(process['pid']==native_chrome['pid'] and process['executable_sha256']==binary_sha,'actual_chrome_pid_or_hash')
    require(arguments==native_chrome['command'] and process['command']==' '.join(arguments)
        and arguments[0]==process['executable'] and arguments.count('--user-data-dir='+str(profile))==1,'raw_command_argv_profile_binding')
    require(not any(flag in arguments for flag in ('--no-sandbox','--disable-setuid-sandbox','--disable-web-security')),'sandbox_relaxation_detected')
    require(native_chrome['home_present'] is (platform_name!='macos') and 'TZ' in native_chrome['environment_keys'],'chrome_environment_mismatch')


def validate(root,kind,platform_name):
    native=read(root/'native-case.json');case=read(root/'case.json');browser=read(root/'browser-observation.json')
    fixture=read(root/'fixture-events.json');cleanup=read(root/'runtime-cleanup.json')
    host=read(root/'native-host.json');launcher=read(root/'launcher-result.json');pin=PLATFORMS[platform_name]
    require(host['platform']==platform_name and host['system']==pin['system'] and host['machine']==pin['machine']
        and host['python']=='3.13.5' and host['uid']!=0,'native_host_mismatch')
    require(host['github_job']==pin['job'] and host['github_ref']==REF and host['run_attempt']==1
        and host['runner_environment']=='github-hosted' and str(host['github_run_id']).isdigit(),'venue_mismatch')
    require(native['case_kind']==case['case_kind']==launcher['case_kind']==kind and native['platform']==platform_name,'case_identity_mismatch')
    require(native['native_attempts']==1 and native['stock_session_count']==1 and native['bootstrap_error'] is None,'native_case_not_single_original')
    require(launcher['native_probe_exit_code']==0 and launcher['runner_error'] is None and launcher['cleanup_verified'],'original_native_probe_failed')
    require((root/'case.json').read_bytes()==(root/'case/case.json').read_bytes(),'original_case_copy_changed')
    require(case['status']=='PASS_NATIVE_DIAGNOSTIC_CASE' and case['assertions'] and all(value is True for value in case['assertions'].values()),'native_case_assertions_failed')
    require(case['gate_sha256']==GATE_SHA and case['factory_types']==['jev_ra.browser.session.Session'],'stock_session_or_gate_changed')
    require(case['cleanup_error'] is None and case['realm_observer_error'] is None and case['native_default_prefetch'] is True,'native_policy_or_observer_failed')
    require(native['product_configured_limits']=={'max_steps':24,'max_decisions':12,'max_seconds':75,'synthetic_bytes':131072},'configured_limits_changed')
    require(native['external_provider_calls']==native['paid_calls']==native['scored_pairs']==0,'outside_keyless_unscored_scope')
    require(case['scope']['native_delegate_required'] is True and case['scope']['real_provider_calls']==0
        and case['scope']['paid_or_scored_pairs']==0 and case['scope']['full_T19_proven'] is False,'case_scope_changed')
    require(case['fixture_before']['events']==[] and not any(case['fixture_before']['page_gets'].values())
        and case['fixture_before']['post_requests']==0,'fixture_not_fresh')
    actual_fixture(fixture['snapshot'],kind)
    require(case['fixture_after']==case['fixture_after_run']==fixture['snapshot'],'fixture_effects_changed_after_run')
    require(fixture['before_close_calls']==1 and fixture['other_gets']==[] and all(fixture['cleanup'].values()),'fixture_cleanup_or_unexpected_request')
    replies=case['synthetic_reply_counts']
    require(0<len(replies['requests'])<=12 and replies['serialized_template_bytes']<=131072 and replies['failures']==[]
        and replies['real_http_requests']==0 and replies['all_calls_admitted']==replies['all_replies_returned']==len(replies['requests']),'synthetic_reply_envelope')
    require(replies['serialized_template_bytes']==sum(row['bytes'] for row in replies['requests'])
        and all(row['reply_returned'] is True for row in replies['requests']),'synthetic_reply_accounting')
    calls=case['native_session_calls'];records=calls['records']
    require([row['ordinal'] for row in records]==list(range(1,len(records)+1))
        and all(row['outcome']=='native_returned' and row['ended_monotonic']>=row['started_monotonic'] for row in records),'native_delegate_outcomes')
    require(calls['counts']=={operation:sum(row['operation']==operation for row in records) for operation in ('open','act','reload','close')},'native_delegate_counts')
    if kind=='metered_boundary':
        require(case['native_result'] is None and case['native_mcp_error']['actual_native_mcp_tool_error'] is True
            and 't19_step_gate:steps_exhausted' in case['native_mcp_error']['message'],'original_gate_tool_error_missing')
        require(calls['counts']=={'open':1,'act':6,'reload':18,'close':1} and len(calls['faults'])==12,'boundary_native_call_counts')
        require(all(row['kind']=='injected_stale_after_successful_native_reload' and row['native_reload_physically_returned'] is True for row in calls['faults']),'fault_injection_not_explicit')
        gate=case['gate_snapshot']
        require(gate['started']==24 and gate['limit']==24 and gate['stop_reason']=='steps_exhausted'
            and gate['deadline_seconds']==75 and len(gate['records'])==24 and gate['denials'],'gate_boundary_mismatch')
        require([row['operation'] for row in gate['records']]==(['reload']*3+['act'])*6
            and all(row['reason']=='steps_exhausted' for row in gate['denials']),'gate_started_operation_sequence')
    else:
        require(case['native_mcp_error'] is None and case['native_result']['status']=='done'
            and case['native_result']['reason']=='goal_achieved' and len(case['native_result']['steps'])==2,'below_native_result_mismatch')
        require(calls['counts']=={'open':1,'act':2,'reload':0,'close':1} and calls['faults']==[],'below_native_call_counts')
        gate=case['gate_snapshot']
        if kind=='metered_below':require(gate['started']==2 and gate['stop_reason'] is None and len(gate['records'])==2,'below_meter_charges')
        else:require(gate is None,'stock_case_was_metered')
    runtime,profile=Path(native['owned_runtime']),Path(browser['profile'])
    expected_parent=Path('/private/tmp') if platform_name=='macos' else Path('/tmp')
    require(runtime.parent==expected_parent and runtime.name.startswith('js.') and profile==runtime/'c'
        and native['profile']==str(profile) and cleanup['runtime']==str(runtime),'profile_scope_mismatch')
    require(browser['fresh_profile_prelaunch_absent'] is True and browser['before_close_calls']==1
        and browser['observer_errors']==[] and browser['cdp_version']['Browser']=='Chrome/'+CHROME_VERSION,'native_browser_identity_or_observation')
    native_chrome,=[row for row in native['processes'] if row['role']=='chrome']
    process,=browser['processes']
    require(native['chrome_sha256']==pin['binary_sha256'],'configured_chrome_hash_mismatch')
    bind_chrome_process(process,native_chrome,profile,pin['binary_sha256'],platform_name)
    daemon,=[row for row in native['processes'] if row['role']=='daemon']
    require(daemon['home_present'] is True and all(row.get('exit_code') is not None for row in native['processes']),'owned_process_exit_or_home_missing')
    before=browser['before_close'];initial=browser['initial']
    require(initial['target_id']==before['target_id'] and initial['target_url']=='about:blank','session_target_changed')
    expected_page=6 if kind=='metered_boundary' else 2
    start=urlsplit(case['start_url']);target=urlsplit(before['target_url'])
    require(start.scheme==target.scheme=='http' and start.hostname==target.hostname=='127.0.0.1'
        and start.netloc==target.netloc and target.path==f'/page/{expected_page}','independent_final_document_mismatch')
    require(before['ready_state']=='complete' and before['viewport']=={'inner_width':900,'inner_height':557,'device_pixel_ratio':1}
        and before['timezone']=='UTC' and before['navigator_language'] and before['navigator_languages'] and before['locale'],'actual_renderer_proof_missing')
    require(before['status']==('503 Service Unavailable' if kind=='metered_boundary' else 'Ready complete'),'final_visible_status_mismatch')
    require(native['profile_removed'] is True and native['owned_processes_remaining']==[] and native['emergency_session_closes']==[]
        and cleanup['runtime_removed'] is True and cleanup['dependency_runtime_removed'] is True
        and cleanup['owner_identity_verified'] is True and cleanup['remaining_owned_processes']==[] and cleanup['cleanup_verified'] is True,'owned_cleanup_incomplete')
    dependencies=read(root/'dependencies/dependency-verification.json')
    require(dependencies['status']=='VERIFIED_PUBLIC_PYPI_WHEELS_AND_INSTALLED_SOURCES'
        and dependencies['jev_ra_wheel_sha256']==WHEEL_SHA and dependencies['hashes_required'] is True
        and dependencies['installed']['jev-ra']['version']=='0.2.8' and dependencies['installed']['browser-harness']['version']=='0.1.13','stock_dependency_proof_missing')
    command=read(root/'native-probe-command.json')
    arguments=command['command']
    require(command['native_attempts']==1 and command['exit_code']==0 and arguments[0]==dependencies['python_executable']
        and Path(arguments[0]).is_relative_to(Path(cleanup['dependency_runtime'])),'verified_venv_not_launched')
    require(arguments[arguments.index('--case')+1]==kind and arguments[arguments.index('--platform')+1]==platform_name
        and arguments[arguments.index('--runtime')+1]==str(runtime),'native_probe_command_scope_mismatch')
    require(daemon['command']==[arguments[0],'-m','browser_harness.daemon'],'verified_daemon_not_launched')
    sources=dependencies['installed']['jev-ra']['sources_sha256']
    for name,sha in {'jev_ra/browser/session.py':'937d50f9533e9e97b9466d7fb594729fc702fba0a966c010265525b08b237045',
                     'jev_ra/agent.py':'3a88cb3f86a411a3e620391750a0ac36ff5ed2aaa0984ceefc01fa9abb4a65c4',
                     'jev_ra/mcp_server.py':'77aeb3cf43d96cf4f67b39ccf47056df2b909f8486fe2dbffb4d6014f6345f58'}.items():
        require(sources[name]==sha,'stock_native_source_changed_'+name)
    payload=Path(__file__).resolve().parent.parent
    for relative,sha in launcher['source_hashes'].items():
        require('..' not in Path(relative).parts and (relative.startswith('launcher/') or relative.startswith('cases/')),'invalid_source_hash_path')
        require(digest(payload/relative)==sha,'source_hash_changed_'+relative)
    require(digest(payload/'cases/native_cases.py')==CASE_SHA and digest(payload/'cases/step_gate_v5.py')==GATE_SHA,'frozen_case_or_gate_changed')
    return {'profile':str(profile),'runtime':str(runtime),'native_case_sha256':digest(root/'native-case.json'),
        'case_sha256':digest(root/'case.json'),'fixture_gets':len(fixture['snapshot']['events']),
        'native_calls':calls['counts'],'host':host,'renderer':before}


def assess(root,kind,platform_name):
    proof={'status':'INCOMPLETE_NATIVE_JEV_STEP_CASE','case_kind':kind,'platform':platform_name,'errors':[]}
    try:
        proof['observed']=validate(root,kind,platform_name)
        proof['status']='PASS_NATIVE_JEV_STEP_CASE'
    except Exception as error:
        proof['errors'].append({'type':type(error).__name__,'code':str(error)})
    return proof


def assess_suite(root,platform_name):
    results={kind:assess(root/kind,kind,platform_name) for kind in CASES}
    proof={'status':'INCOMPLETE_NATIVE_JEV_STEP_SUITE','platform':platform_name,'cases':results,'errors':[]}
    try:
        require(all(value['status']=='PASS_NATIVE_JEV_STEP_CASE' for value in results.values()),'one_or_more_native_cases_incomplete')
        observations=[value['observed'] for value in results.values()]
        require(len({value['profile'] for value in observations})==3 and len({value['runtime'] for value in observations})==3,'case_runtime_or_profile_reused')
        require(all(value['host']==observations[0]['host'] for value in observations),'cases_not_same_original_host_job')
        stock=read(root/'stock_below/case.json');metered=read(root/'metered_below/case.json')
        comparison=compare_below(stock,metered);proof['below_comparison']=comparison
        require(comparison['status']=='PASS_NATIVE_DIAGNOSTIC_COMPARISON','below_semantic_comparison_failed')
        proof['status']='PASS_NATIVE_JEV_STEP_SUITE'
    except Exception as error:
        proof['errors'].append({'type':type(error).__name__,'code':str(error)})
    return proof


def retain(path,proof):
    if path.exists():require(read(path)==proof,'existing_verification_differs')
    else:
        with path.open('x') as output:json.dump(proof,output,indent=2);output.write('\n')


def main():
    parser=argparse.ArgumentParser()
    group=parser.add_mutually_exclusive_group(required=True)
    group.add_argument('--evidence',type=Path);group.add_argument('--suite',type=Path)
    parser.add_argument('--case',choices=CASES)
    parser.add_argument('--platform',choices=tuple(PLATFORMS),required=True)
    args=parser.parse_args()
    if args.suite:
        require(args.case is None,'case_not_valid_for_suite')
        root=args.suite.resolve(strict=True);proof=assess_suite(root,args.platform)
        retain(root/'suite-verification.json',proof);expected='PASS_NATIVE_JEV_STEP_SUITE'
    else:
        require(args.case in CASES,'single_case_required')
        root=args.evidence.resolve(strict=True);proof=assess(root,args.case,args.platform)
        retain(root/'verification.json',proof);expected='PASS_NATIVE_JEV_STEP_CASE'
    print(json.dumps(proof))
    return 0 if proof['status']==expected else 1


if __name__=='__main__':raise SystemExit(main())
