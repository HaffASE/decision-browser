"""Independent offline replay of installed DB package, task and fixture evidence."""
import argparse
import base64
import json
from pathlib import Path
from urllib.parse import urlsplit

from db_support import (BENCHMARK_COUNT_PREFIX,BENCHMARK_DENIAL_MARKER,BENCHMARK_LIMIT_MARKER,
    CASE_NAMES,CHROME_VERSION,PLATFORMS,expected_target,file_sha,limits_for,sha,validate_proof)
from fixture import OwnedCase


def require(value,code):
    if not value:raise AssertionError(code)


def read(path):
    require(path.is_file() and not path.is_symlink() and path.stat().st_size<=16*1024*1024,'invalid_evidence_'+path.name)
    return json.loads(path.read_bytes())


def evidence_records(evidence):
    require(isinstance(evidence,list) and len(evidence)<=32 and all(isinstance(item,str) for item in evidence),'result_evidence_schema')
    prefix='evidence_records:v1='
    bundles=[item for item in evidence if item.startswith(prefix)]
    require(len(bundles)<=1,'duplicate_evidence_bundle')
    if not bundles:return evidence
    require(evidence[0]==bundles[0],'evidence_bundle_not_first')
    records=json.loads(bundles[0][len(prefix):])
    require(isinstance(records,list) and len(records)>32 and all(isinstance(item,str) for item in records),'invalid_authoritative_evidence_records')
    return records


def benchmark_markers(records,kind):
    if kind=='stock_boundary':
        require(not any(item.startswith('benchmark:started_operations') for item in records),'stock_negative_was_feature_build')
        return
    count=24 if kind=='diagnostic_boundary' else 2
    require(records.count(BENCHMARK_COUNT_PREFIX+str(count))==1 and records.count(BENCHMARK_LIMIT_MARKER)==1,
        'authoritative_native_operation_count_missing_or_duplicated')
    if kind=='diagnostic_boundary':require(records.count(BENCHMARK_DENIAL_MARKER)==1,'authoritative_native_step_veto_missing_or_duplicated')


def document_oracle(independent,kind):
    executed=24 if kind=='diagnostic_boundary' else expected_target(kind)
    require(independent['kind']==kind and independent['errors']==[] and independent['fixture_posts']==[]
        and all(value is True for value in independent['cleanup'].values()),'fixture_or_listener_failure')
    gets=independent['fixture_gets'];expected_pages=list(range(executed+1))
    require([row['page'] for row in gets]==expected_pages and [row['ordinal'] for row in gets]==list(range(1,len(gets)+1)),'actual_fixture_get_sequence')
    owned=OwnedCase(kind,Path('.'))
    for row in gets:
        body=owned.page(row['page'])
        require(row['status']==200 and row['completed'] is True and row['path']==f'/page/{row["page"]}'
            and row['body_sha256']==sha(body) and row['body_bytes']==len(body),'actual_document_response')
        require(row['started_monotonic_ns']>=int(independent['started_at']*1e9),'fixture_before_original_start')
    require(all(path=='/favicon.ico' for path in independent['other_gets']),'unexpected_fixture_route')
    return gets


def validate(root,kind):
    native=read(root/'native-case.json');host=read(root/'native-host.json');platform_name=native['platform'];pin=PLATFORMS[platform_name]
    proof=read(root/'package-proof.json');validate_proof(proof,kind,platform_name)
    if kind=='stock_boundary':require(host['github_run_id'] is None,'private_path_stock_reference_not_local_only')
    require(host['system']==pin['system'] and host['machine']==pin['machine'] and host['python']=='3.13.5'
        and host['platform']==platform_name and host['uid']!=0,'native_host_mismatch')
    require(native['case_kind']==kind and native['native_attempts']==1 and native['original_error'] is None,'original_native_case_failed')
    require(native['forms_answered']==native['external_provider_calls']==native['paid_calls']==native['scored_trials']==0,'outside_keyless_unscored_scope')
    require(native['package_proof_sha256']==file_sha(root/'package-proof.json'),'package_proof_binding')
    install=read(root/'installed.json');registration=install['registration']
    require(install['installed_binary_sha256']==install['extracted_binary_sha256']==proof['binary_sha256']
        and install['archive_sha256']==proof['archive_sha256'] and install['package_proof_sha256']==native['package_proof_sha256'],
        'installed_binary_or_archive_binding')
    runtime=Path(native['owned_runtime'])
    require(runtime.is_absolute() and runtime.parent==Path('/private/tmp' if platform_name=='macos' else '/tmp')
        and runtime.name.startswith('di.') and Path(registration['command']).is_relative_to(runtime),'private_install_scope')
    require(registration['args']==['serve','--admission','task_scope'] and install['launched_registered_command'] is True,'registered_policy_changed')
    process=native['mcp_process']
    require(process['command']==[registration['command'],*registration['args']] and process['exit_code']==0,'registered_native_worker_not_cleanly_run')
    require(set(process['environment_keys'])<= {'PATH','LANG','TERM','HOME','CODEX_HOME','TMPDIR','XDG_CONFIG_HOME','XDG_STATE_HOME','XDG_CACHE_HOME','TZ',
        'DECISION_BROWSER_CONFIG_FILE','DECISION_BROWSER_CHROME','DECISION_BROWSER_PROVIDER','DECISION_BROWSER_MODEL','DECISION_BROWSER_ENDPOINT'},'unexpected_printed_environment_keys')
    capabilities=read(root/'capabilities.json')
    require(capabilities['provider']=='local' and capabilities['provider_ready'] is True and capabilities['api_key_present'] is False
        and capabilities['admission_mode']=='task_scope','local_default_admission_not_proven')
    request=read(root/'request.json')
    require(request['mode']=='isolated' and request['limits']==limits_for(kind) and request['values']=={}
        and request['privacy']=={'send_images':False} and request['visual'] is False,'request_scope_changed')
    terminal=read(root/'original-native-terminal.json')
    require(terminal==native['original_terminal'] and terminal['result']['run_id']==native['run_id'],'original_terminal_changed')
    result=terminal['result'];snapshots=read(root/'snapshots.json')
    require(snapshots and snapshots[-1]==terminal and all(row['result']['run_id']==native['run_id'] and row.get('pending_proposal') is None for row in snapshots),'retained_run_or_admission_mismatch')
    messages=read(root/'mcp-messages.json')
    tools=[row['message']['params'] for row in messages if row['direction']=='to_server' and row['message'].get('method')=='tools/call']
    starts=[row for row in tools if row['name']=='start_task']
    require(len(starts)==1 and starts[0]['arguments']=={'request':request},'native_start_retried_or_changed')
    require(all(row['arguments']=={'run_id':native['run_id']} for row in tools if row['name']=='get_task'),'different_run_polled')
    require(not any(row['name'] in ('present_admission','cancel_task') for row in tools),'approval_or_cancellation_on_claimed_pass')
    require(not any('method' in row['message'] and 'id' in row['message'] for row in messages if row['direction']=='from_server'),'unexpected_host_request')
    independent=read(root/'independent-case.json');target=expected_target(kind)
    executed=24 if kind=='diagnostic_boundary' else target
    gets=document_oracle(independent,kind)
    rows=independent['provider_http'];expected_calls=25 if kind in ('diagnostic_boundary','stock_boundary') else 2
    require(len(rows)==expected_calls and [row['page'] for row in rows]==list(range(expected_calls)),'synthetic_decision_count_or_page_order')
    require(sum(row['request_bytes'] for row in rows)<=131072 and all(row['http_status']==200 and row['reply_released'] is True for row in rows),'local_provider_envelope_failed')
    for row in rows:
        raw=(root/f'provider-request-{row["ordinal"]}.json').read_bytes();reply=(root/f'provider-response-{row["ordinal"]}.json').read_bytes()
        require(len(raw)==row['request_bytes'] and sha(raw)==row['request_sha256'] and len(reply)==row['response_bytes'] and sha(reply)==row['response_sha256'],'raw_wire_body_binding')
        payload=json.loads(raw);response=json.loads(reply)
        require(payload['state']['goal']==request['goal'] and response['model']==payload['model'],'offered_request_model_or_goal')
        require(row['selected_label']==f'Click "Continue to checkpoint {row["page"]+1}"; path "/page/{row["page"]+1}"','synthetic_choice_not_exact_offered_forward_anchor')
        page=payload['state']['page']['page'];require(page['url']==independent['start_url'].rsplit('/',1)[0]+f'/{row["page"]}','provider_page_not_owned_sequence')
    require(result['usage']['calls']==expected_calls and result['usage']['steps']==executed,'native_call_or_step_accounting')
    require(result['last_url']==independent['start_url'].rsplit('/',1)[0]+f'/{executed}','native_last_url_not_executed_page')
    records=evidence_records(result['evidence'])
    benchmark_markers(records,kind)
    if kind=='diagnostic_boundary':
        require(result['terminal']=='limit_exceeded' and result['reason']=='budget_limit' and result['artifact_ids']==[],'native_boundary_terminal_mismatch')
        require(not any(row['page']==25 for row in gets),'twenty_fifth_dispatch_reached_fixture')
    else:
        require(result['terminal']==result['functional']=='verified' and result['reason'] is None,'native_below_or_negative_goal_not_verified')
        require(len(native['artifacts'])==1 and result['artifact_ids']==[native['artifacts'][0]['artifact_id']],'native_artifact_missing')
        artifact=native['artifacts'][0];raw=(root/artifact['file']).read_bytes();envelope=read(root/'artifact-1-range.json')
        require(json.loads(raw)=={'checks_passed':2} and sha(raw)==artifact['sha256']==envelope['sha256']==envelope['chunk_sha256']
            and envelope['eof'] is True and envelope['offset']==0 and envelope['total_bytes']==len(raw)
            and base64.b64decode(envelope['content'],validate=True)==raw,'original_native_artifact_range')
    browser=read(root/'browser-observation.json')
    require(browser['renderer_limit'] is None and browser['cdp_version']['Browser']=='Chrome/'+CHROME_VERSION
        and browser['viewport']=={'inner_width':900,'inner_height':557,'device_pixel_ratio':1}
        and browser['timezone']=='UTC' and browser['navigator_language'] and browser['navigator_languages'] and browser['locale'],'actual_normal_chrome_realm_missing')
    profile=Path(browser['profile']);require(profile.is_relative_to(runtime/'t') and profile.name.startswith('decision-browser-rust-cdp-'),'browser_profile_outside_owned_runtime')
    require(browser['processes'] and all(row['ancestor_mcp_pid']==process['pid'] and row['executable_sha256']==pin['chrome_sha256'] for row in browser['processes']),'browser_not_owned_installed_worker_descendant')
    for row in browser['processes']:
        arguments=row['arguments']
        require(row['command']==' '.join(arguments) and arguments[0]==row['executable']
            and arguments.count('--user-data-dir='+str(profile))==1
            and '--no-sandbox' not in arguments and '--disable-setuid-sandbox' not in arguments,'raw_chrome_command_profile_or_sandbox')
    cleanup=read(root/'runtime-cleanup.json')
    require(native['uninstalled'] is True and native['profiles_remaining']==native['owned_processes_remaining']==[]
        and cleanup['registration_removed'] is True and cleanup['runtime_removed'] is True and cleanup['owner_identity_verified'] is True
        and cleanup['remaining_owned_processes']==[] and cleanup['user_registries_read_or_written'] is False
        and cleanup['input_archive_sha256_after']==proof['archive_sha256'],'native_profile_registration_or_worker_cleanup')
    for action in ('install','uninstall'):require(read(root/(action+'-command.json'))['exit_code']==0,'standard_installer_lifecycle_failed')
    source=Path(__file__).resolve().parent
    for name,value in native['source_hashes'].items():require('/' not in name and file_sha(source/name)==value,'probe_source_changed_'+name)
    return {'run_id':native['run_id'],'platform':platform_name,'host':host,'runtime':str(runtime),'profile':str(profile),
        'archive_sha256':proof['archive_sha256'],'binary_sha256':proof['binary_sha256'],'native_case_sha256':file_sha(root/'native-case.json'),
        'native_terminal_sha256':file_sha(root/'original-native-terminal.json'),'fixture_gets':len(gets),'synthetic_choices':len(rows),
        'executed_operations':executed,'marker_scope':'authoritative evidence_records bundle once, or original unbundled records',
        'normal_admission':'isolated task_scope, zero host requests/forms','full_T19':False,'scored_trials':0}


def assess(root,kind):
    proof={'status':'INCOMPLETE_NATIVE_INSTALLED_DB_STEP_CASE','case_kind':kind,'errors':[]}
    try:proof['observed']=validate(root,kind);proof['status']='PASS_NATIVE_INSTALLED_DB_STEP_CASE'
    except Exception as error:proof['errors'].append({'type':type(error).__name__,'code':str(error)})
    return proof


def assess_suite(root):
    names=('ordinary_below','diagnostic_boundary')
    results={name:assess(root/name,name) for name in names}
    if (root/'stock_boundary').is_dir():results['stock_boundary']=assess(root/'stock_boundary','stock_boundary')
    proof={'status':'INCOMPLETE_NATIVE_INSTALLED_DB_STEP_SUITE','cases':results,'errors':[]}
    try:
        require(all(value['status']=='PASS_NATIVE_INSTALLED_DB_STEP_CASE' for value in results.values()),'one_or_more_original_cases_incomplete')
        values=[value['observed'] for value in results.values()]
        require(len({value['run_id'] for value in values})==len(values) and len({value['profile'] for value in values})==len(values),'retained_run_or_profile_reused')
        first,second=(results[name]['observed'] for name in names)
        require(first['host']==second['host'] and first['archive_sha256']==second['archive_sha256'] and first['binary_sha256']==second['binary_sha256'],'feature_cases_not_same_host_and_package')
        proof['status']='PASS_NATIVE_INSTALLED_DB_STEP_SUITE'
    except Exception as error:proof['errors'].append({'type':type(error).__name__,'code':str(error)})
    return proof


def retain(path,value):
    if path.exists():require(read(path)==value,'retained_verification_changed')
    else:
        with path.open('x') as output:json.dump(value,output,indent=2);output.write('\n')


def main():
    parser=argparse.ArgumentParser();group=parser.add_mutually_exclusive_group(required=True)
    group.add_argument('--evidence',type=Path);group.add_argument('--suite',type=Path)
    parser.add_argument('--case',choices=CASE_NAMES);args=parser.parse_args()
    if args.suite:
        require(args.case is None,'case_not_for_suite');root=args.suite.resolve(strict=True);value=assess_suite(root)
        retain(root/'suite-verification.json',value);expected='PASS_NATIVE_INSTALLED_DB_STEP_SUITE'
    else:
        require(args.case in CASE_NAMES,'case_required');root=args.evidence.resolve(strict=True);value=assess(root,args.case)
        retain(root/'verification.json',value);expected='PASS_NATIVE_INSTALLED_DB_STEP_CASE'
    print(json.dumps(value));return 0 if value['status']==expected else 1


if __name__=='__main__':raise SystemExit(main())
