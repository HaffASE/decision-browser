"""One real private installed DB MCP task against an owned synthetic listener."""
import argparse
import base64
from contextlib import contextmanager
from importlib.metadata import version
import json
import os
from pathlib import Path
import platform
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import tomllib

from db_mcp import Mcp
from db_observer import observe
from db_support import CASE_NAMES,CHROME_SHA,PLATFORM_NAME,PLATFORMS,extract_package,file_sha,limits_for,save,sha,validate_proof
from fixture import OwnedCase


def command(name,arguments,environment,cwd,evidence):
    values=list(map(str,arguments))
    with (evidence/(name+'.stdout')).open('x') as stdout,(evidence/(name+'.stderr')).open('x') as stderr:
        result=subprocess.run(values,env=environment,cwd=cwd,stdin=subprocess.DEVNULL,stdout=stdout,stderr=stderr,timeout=40)
    save(evidence,name+'-command.json',{'command':values,'exit_code':result.returncode})
    assert result.returncode==0,name+'_command_failed'


@contextmanager
def owned(arguments,environment,cwd,evidence):
    with (evidence/'mcp.stderr').open('x') as stderr:
        process=subprocess.Popen(list(map(str,arguments)),env=environment,cwd=cwd,stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,stderr=stderr,text=True,bufsize=1,start_new_session=True)
        record={'pid':process.pid,'command':list(map(str,arguments)),'environment_keys':sorted(environment)}
        try:yield process,record
        finally:
            if not process.stdin.closed:
                process.stdin.close()
                try:process.wait(timeout=8)
                except subprocess.TimeoutExpired:pass
            signals=[]
            if process.poll() is None:
                os.killpg(process.pid,signal.SIGTERM);signals.append('SIGTERM_owned_mcp_process_group')
                try:process.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid,signal.SIGKILL);signals.append('SIGKILL_owned_mcp_process_group')
            process.wait(timeout=8);record.update(exit_code=process.returncode,cleanup_signals=signals)


def main():
    parser=argparse.ArgumentParser()
    for name in ('archive','package-proof','chrome','evidence'):parser.add_argument('--'+name,type=Path,required=True)
    parser.add_argument('--case',choices=CASE_NAMES,required=True)
    args=parser.parse_args()
    assert sys.version_info[:3]==(3,13,5) and os.getuid()!=0 and version('websockets')=='15.0.1'
    pin=PLATFORMS[PLATFORM_NAME]
    assert platform.system()==pin['system'] and platform.machine()==pin['machine']
    for path in (args.archive,args.package_proof,args.chrome,args.evidence):assert path.is_absolute()
    archive,proof_path,chrome=args.archive.resolve(strict=True),args.package_proof.resolve(strict=True),args.chrome.resolve(strict=True)
    proof_raw=proof_path.read_bytes();assert 0<len(proof_raw)<=2*1024*1024
    proof=json.loads(proof_raw);validate_proof(proof,args.case,PLATFORM_NAME)
    if args.case=='stock_boundary':assert os.environ.get('GITHUB_RUN_ID') is None,'known_private_path_stock_archive_is_local_only'
    assert file_sha(chrome)==CHROME_SHA
    evidence=args.evidence.resolve();evidence.mkdir(parents=True,exist_ok=True)
    assert not list(evidence.iterdir()),'fresh_evidence_required'
    (evidence/'package-proof.json').write_bytes(proof_raw)
    save(evidence,'native-host.json',{'system':platform.system(),'machine':platform.machine(),'python':platform.python_version(),
        'platform':PLATFORM_NAME,'uid':os.getuid(),'github_run_id':os.environ.get('GITHUB_RUN_ID'),
        'github_job':os.environ.get('GITHUB_JOB'),'github_sha':os.environ.get('GITHUB_SHA'),'github_ref':os.environ.get('GITHUB_REF')})
    runtime=Path(tempfile.mkdtemp(prefix='di.',dir='/tmp')).resolve(strict=True);identity=runtime.stat()
    for name in ('h','x','s','k','t','project'):(runtime/name).mkdir(mode=0o700)
    project=runtime/'project';(project/'.codex').mkdir()
    registration=project/'.codex/config.toml';registration.write_text('project_doc_max_bytes = 65536\n')
    environment={key:os.environ[key] for key in ('PATH','LANG','TERM') if key in os.environ}
    environment.update(HOME=str(runtime/'h'),CODEX_HOME=str(runtime/'s'),TMPDIR=str(runtime/'t'),
        XDG_CONFIG_HOME=str(runtime/'x'),XDG_STATE_HOME=str(runtime/'s'),XDG_CACHE_HOME=str(runtime/'k'),TZ='UTC',
        DECISION_BROWSER_CONFIG_FILE=str(runtime/'no-provider.json'),DECISION_BROWSER_CHROME=str(chrome))
    save(evidence,'runtime-ownership.json',{'runtime':str(runtime),'uid':identity.st_uid,'device':identity.st_dev,'inode':identity.st_ino,
        'archive_sha256':file_sha(archive),'chrome_sha256':file_sha(chrome),'environment_keys':sorted(environment)})
    bootstrap=installed=mcp=run_id=final=None;failure=None;uninstalled=False;worker_record=None;snapshots=[];artifacts=[]
    browser={'expected_url':None,'processes':[],'cdp_version':None,'renderer':None,'renderer_limit':None}
    try:
        bootstrap=extract_package(archive,runtime,proof,args.case,PLATFORM_NAME)
        command('install',[bootstrap,'install','codex','--project',project,'--admission','task_scope','--json'],environment,project,evidence)
        config=tomllib.loads(registration.read_text());record=config['mcp_servers']['decision_browser']
        installed=Path(record['command']).resolve(strict=True)
        assert installed.is_relative_to(runtime) and file_sha(installed)==proof['binary_sha256']
        assert record['args']==['serve','--admission','task_scope'] and config['project_doc_max_bytes']==65536
        save(evidence,'installed.json',{'registration':record,'installed_binary_sha256':file_sha(installed),
            'extracted_binary_sha256':file_sha(bootstrap),'archive_sha256':file_sha(archive),
            'package_proof_sha256':sha(proof_raw),'private_project':str(project),'launched_registered_command':True})
        with OwnedCase(args.case,evidence) as case:
            environment.update(DECISION_BROWSER_PROVIDER='local',DECISION_BROWSER_MODEL=case.model,DECISION_BROWSER_ENDPOINT=case.provider_url)
            request={'goal':case.goal,'start_url':case.start_url,'mode':'isolated','values':{},'privacy':{'send_images':False},'visual':False,
                'checks':[{'kind':'text','target':'#status','expected':f'Arrived at checkpoint {case.target}'},
                          {'kind':'route','target':'','expected':case.target_url}],'limits':limits_for(args.case)}
            save(evidence,'request.json',request);browser['expected_url']=case.target_url
            with owned([installed,*record['args']],environment,project,evidence) as (process,worker_record):
                mcp=Mcp(process)
                save(evidence,'initialize.json',mcp.call('initialize',{'protocolVersion':'2025-11-25','capabilities':{},
                    'clientInfo':{'name':'owned-installed-step-diagnostic','version':'1'}},15))
                mcp.send(method='notifications/initialized');save(evidence,'tools-list.json',mcp.call('tools/list',{},15))
                capabilities=mcp.tool('capabilities',{},10);save(evidence,'capabilities.json',capabilities)
                assert capabilities['provider']=='local' and capabilities['provider_ready'] is True and capabilities['api_key_present'] is False
                assert capabilities['admission_mode']=='task_scope'
                stop=threading.Event();observer=threading.Thread(target=observe,args=(runtime,chrome,process.pid,stop,browser),daemon=True)
                observer.start();started=case.start();deadline=started+75
                def remaining():
                    value=deadline-time.monotonic();assert value>0,'original_75_second_observer_elapsed';return value
                try:
                    current=mcp.tool('start_task',{'request':request},remaining());snapshots.append(current)
                    save(evidence,'first-start-output.json',current);run_id=current['result']['run_id']
                    while True:
                        assert current['result']['run_id']==run_id and current.get('pending_proposal') is None,'unexpected_admission_not_answered'
                        terminal=current['result']['terminal'] not in ('queued','running','awaiting_human_admission')
                        if terminal and 'total' in current['result']['timings']:break
                        time.sleep(min(.03,remaining()));current=mcp.tool('get_task',{'run_id':run_id},remaining());snapshots.append(current)
                    final=current;save(evidence,'original-native-terminal.json',final)
                    for identifier in current['result']['artifact_ids']:
                        envelope=mcp.tool('read_artifact',{'run_id':run_id,'artifact_id':identifier,'channel':'structured','offset':0,'limit':65536},remaining())
                        raw=base64.b64decode(envelope['content'],validate=True)
                        assert envelope['offset']==0 and envelope['total_bytes']==len(raw) and envelope['eof'] is True
                        assert envelope['sha256']==envelope['chunk_sha256']==sha(raw)
                        name=f'artifact-{len(artifacts)+1}.bin';(evidence/name).write_bytes(raw)
                        save(evidence,f'artifact-{len(artifacts)+1}-range.json',envelope)
                        artifacts.append({'artifact_id':identifier,'file':name,'sha256':sha(raw),'bytes':len(raw)})
                except Exception as error:
                    failure={'type':type(error).__name__,'message':str(error)};save(evidence,'original-error-before-cleanup.json',failure)
                    if run_id:
                        try:
                            canceled=mcp.tool('cancel_task',{'run_id':run_id},10);rows=[canceled];due=time.monotonic()+12
                            while canceled['result']['terminal'] in ('queued','running','awaiting_human_admission') or 'total' not in canceled['result']['timings']:
                                assert time.monotonic()<due,'scoped_cancel_cleanup_timeout'
                                time.sleep(.03);canceled=mcp.tool('get_task',{'run_id':run_id},max(.001,due-time.monotonic()));rows.append(canceled)
                            save(evidence,'scoped-cancel-cleanup.json',rows)
                        except Exception as cleanup_error:save(evidence,'scoped-cancel-error.json',{'type':type(cleanup_error).__name__,'message':str(cleanup_error)})
                finally:
                    stop.set();observer.join(timeout=10);assert not observer.is_alive()
                    save(evidence,'browser-observation.json',browser)
                    save(evidence,'snapshots.json',snapshots);save(evidence,'mcp-messages.json',mcp.messages)
    except Exception as error:
        if failure is None:
            failure={'type':type(error).__name__,'message':str(error)};save(evidence,'original-bootstrap-error.json',failure)
    finally:
        if bootstrap and installed:
            try:
                command('uninstall',[bootstrap,'uninstall','codex','--project',project,'--json'],environment,project,evidence)
                config=tomllib.loads(registration.read_text())
                uninstalled='decision_browser' not in config.get('mcp_servers',{}) and config['project_doc_max_bytes']==65536
            except Exception as error:save(evidence,'original-uninstall-error.json',{'type':type(error).__name__,'message':str(error)})
        profiles=list((runtime/'t').glob('decision-browser-rust-cdp-*'))
        ps=subprocess.check_output(['ps','-ax','-ww','-o','pid=','-o','command='],text=True)
        owned_rows=[row.strip() for row in ps.splitlines() if str(runtime) in row]
        current=runtime.stat();assert (current.st_uid,current.st_dev,current.st_ino)==(identity.st_uid,identity.st_dev,identity.st_ino)
        save(evidence,'native-case.json',{'case_kind':args.case,'platform':PLATFORM_NAME,'native_attempts':1,'run_id':run_id,
            'original_terminal':final,'original_error':failure,'artifacts':artifacts,'owned_runtime':str(runtime),
            'mcp_process':worker_record,'methods':mcp.methods if mcp else [],'uninstalled':uninstalled,
            'profiles_remaining':list(map(str,profiles)),'owned_processes_remaining':owned_rows,
            'package_proof_sha256':sha(proof_raw),'source_hashes':{path.name:file_sha(path) for path in Path(__file__).resolve().parent.iterdir()
                if path.is_file() and (path.suffix=='.py' or path.name=='db_websockets_requirements.txt')},
            'forms_answered':0,'external_provider_calls':0,'paid_calls':0,'scored_trials':0})
        if not owned_rows:shutil.rmtree(runtime)
        save(evidence,'runtime-cleanup.json',{'runtime':str(runtime),'owner_identity_verified':True,'runtime_removed':not runtime.exists(),
            'remaining_owned_processes':owned_rows,'registration_removed':uninstalled,'input_archive_sha256_after':file_sha(archive),
            'user_registries_read_or_written':False})
    from verify_installed import assess
    verified=assess(evidence,args.case);print(json.dumps(verified))
    return 0 if verified['status']=='PASS_NATIVE_INSTALLED_DB_STEP_CASE' else 1


if __name__=='__main__':raise SystemExit(main())
