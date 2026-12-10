"""One original native late case at the common 75-second response/observation cutoff."""
import argparse
import base64
from contextlib import contextmanager
from http.client import HTTPConnection
from importlib.metadata import version
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import threading
import time
import tomllib

from deadline_case import DeadlineCase as Wall75DeadlineCase
from db_observer import observe
from mcp_client import Mcp
from native_helpers import command, save
from supervisor import DeadlineElapsed
from validate import BINARY_SHA, CHROME_BINARY_SHA, LIMITS, chrome_arguments, classify_observation, sha


def read_json(port,path):
    connection=HTTPConnection('127.0.0.1',port,timeout=2)
    try:
        connection.request('GET',path);response=connection.getresponse();assert response.status==200
        return json.loads(response.read())
    finally: connection.close()


def scoped_environment(runtime):
    env={key:os.environ[key] for key in ('PATH','LANG','LC_ALL') if key in os.environ}
    for name in ('h','x','s','k','t','log'): (runtime/name).mkdir(mode=0o700)
    env.update(HOME=str(runtime/'h'),TMPDIR=str(runtime/'t'),XDG_CONFIG_HOME=str(runtime/'x'),
               XDG_STATE_HOME=str(runtime/'s'),XDG_CACHE_HOME=str(runtime/'k'),PYTHONDONTWRITEBYTECODE='1')
    return env


@contextmanager
def owned(command_args,role,environment,runtime,evidence,processes,stdio=False):
    with (evidence/(role+'.stderr')).open('x') as stderr:
        process=subprocess.Popen(list(map(str,command_args)),env=dict(environment),cwd=runtime,
            stdin=subprocess.PIPE if stdio else subprocess.DEVNULL,stdout=subprocess.PIPE if stdio else subprocess.DEVNULL,
            stderr=stderr,text=True,bufsize=1,start_new_session=True)
        record={'role':role,'pid':process.pid,'command':list(map(str,command_args)),'environment_keys':sorted(environment)}
        processes.append(record)
        try: yield process
        finally:
            if process.stdin:
                process.stdin.close()
                try: process.wait(timeout=8)
                except subprocess.TimeoutExpired: pass
            signals=[]
            if process.poll() is None:
                os.killpg(process.pid,signal.SIGTERM);signals.append('SIGTERM_owned_process_group')
                try: process.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid,signal.SIGKILL);signals.append('SIGKILL_owned_process_group')
            process.wait(timeout=8);record.update(exit_code=process.returncode,cleanup_signals=signals)


def bootstrap_wait(process,predicate):
    deadline=time.monotonic()+20
    while time.monotonic()<deadline:
        assert process.poll() is None
        if predicate(): return
        time.sleep(0.02)
    raise TimeoutError('owned_native_bootstrap_timeout_before_diagnostic_start')


def bounded_tool(mcp,deadline,name,args):
    deadline.require_open('before_'+name)
    if not hasattr(mcp,'dispatch'): mcp.dispatch=[]
    record={'tool':name,'sent_monotonic_ns':time.monotonic_ns(),'elapsed_seconds':deadline.elapsed()}
    mcp.dispatch.append(record)
    try:
        result=mcp.tool(name,args,deadline.remaining())
        record['returned_monotonic_ns']=time.monotonic_ns()
        try: deadline.require_open('after_'+name)
        except DeadlineElapsed:
            record['rejected_output_after_cutoff']=result
            raise
        return result
    except Exception as error:
        record.update(error_type=type(error).__name__,returned_monotonic_ns=time.monotonic_ns())
        raise


def record_error(evidence,error):
    value={'type':type(error).__name__,'message':str(error),'monotonic_ns':time.monotonic_ns()}
    save(evidence,'original-error-before-cleanup.json',value)
    return value


def retained_tool_response(mcp,name):
    if mcp is None or name not in mcp.methods: return None
    identity=mcp.methods.index(name)+1
    return next((row for row in mcp.received if row.get('id')==identity),None)


def run_db(case,extracted,runtime,evidence,environment,processes):
    project=runtime/'project';project.mkdir();registration=project/'.codex/config.toml';registration.parent.mkdir()
    registration.write_text('project_doc_max_bytes = 65536\n')
    installed=None;mcp=None;run_id=None;first_error=None;result=None;uninstalled=False;canceled=None
    try:
        command('install',[extracted,'install','codex','--project',project,'--admission','task_scope','--json'],environment,project,evidence)
        config=tomllib.loads(registration.read_text());record=config['mcp_servers']['decision_browser']
        installed=Path(record['command']).resolve(strict=True)
        assert installed.is_relative_to(runtime) and sha(installed.read_bytes())==BINARY_SHA
        assert record['args']==['serve','--admission','task_scope'] and config['project_doc_max_bytes']==65536
        save(evidence,'installed.json',{'installed_sha256':sha(installed.read_bytes()),'registration':record,'launched_registered_command':True})
        environment.update(DECISION_BROWSER_PROVIDER='local',DECISION_BROWSER_MODEL=case.model,
            DECISION_BROWSER_ENDPOINT=case.provider_url,DECISION_BROWSER_CONFIG_FILE=str(runtime/'no-provider.json'))
        with owned([installed,*record['args']],'mcp',environment,runtime,evidence,processes,stdio=True) as process:
            mcp=Mcp(process)
            hello=mcp.call('initialize',{'protocolVersion':'2025-11-25','capabilities':{},'clientInfo':{'name':'native-owned-db-deadline','version':'1'}},15)
            mcp.send(method='notifications/initialized');listing=mcp.call('tools/list',{},15)
            capabilities=mcp.tool('capabilities',{},10)
            assert capabilities['provider']=='local' and capabilities['provider_ready'] and capabilities['admission_mode']=='task_scope'
            save(evidence,'tools-list.json',listing)
            request={'goal':case.goal,'start_url':case.fixture_url,'mode':'isolated','values':{},'privacy':{'send_images':False},
                     'visual':False,'checks':[{'kind':'text','target':'#status','expected':'Arrived'}],'limits':LIMITS}
            save(evidence,'request.json',request)
            browser={'expected_url':case.target_url,'processes':[],'cdp_version':None,'renderer':None,'renderer_limit':None}
            stop=threading.Event()
            observer=threading.Thread(target=observe,args=(runtime,Path(environment['DECISION_BROWSER_CHROME']).resolve(),process.pid,stop,browser),daemon=True)
            observer.start()
            try:
                deadline=case.start()
                snapshot=bounded_tool(mcp,deadline,'start_task',{'request':request})
                save(evidence,'first-start-output.json',snapshot);run_id=snapshot['result']['run_id'];snapshots=[snapshot]
                while snapshot['result']['terminal'] in ('queued','running'):
                    assert snapshot['result']['run_id']==run_id and snapshot['pending_proposal'] is None
                    deadline.require_open('before_get_task_wait');time.sleep(min(0.02,deadline.remaining()))
                    snapshot=bounded_tool(mcp,deadline,'get_task',{'run_id':run_id});snapshots.append(snapshot)
                save(evidence,'snapshots.json',snapshots)
                deadline.accept_terminal(snapshot)
                assert snapshot['result']['terminal']==snapshot['result']['functional']=='verified',snapshot
                identifier,=snapshot['result']['artifact_ids']
                artifact=bounded_tool(mcp,deadline,'read_artifact',{'run_id':run_id,'artifact_id':identifier,'channel':'structured','offset':0,'limit':65536})
                raw=base64.b64decode(artifact['content'],validate=True);assert json.loads(raw)=={'checks_passed':1}
                assert artifact['sha256']==artifact['chunk_sha256']==sha(raw) and artifact['eof']
                (evidence/'artifact.bin').write_bytes(raw)
                result={'snapshot':snapshot,'artifact':artifact,'hello':hello,'capabilities':capabilities,'run_id':run_id,'request':request}
            except Exception as error:
                first_error=record_error(evidence,error)
                if run_id:
                    try:
                        canceled=mcp.tool('cancel_task',{'run_id':run_id},10)
                        save(evidence,'scoped-cancel-output.json',canceled)
                        cleanup_deadline=time.monotonic()+10
                        cleanup_observations=[canceled]
                        while canceled['result']['terminal'] in ('queued','running'):
                            assert time.monotonic()<cleanup_deadline, 'scoped_cancel_cleanup_timeout'
                            time.sleep(0.02)
                            canceled=mcp.tool('get_task',{'run_id':run_id},max(0.001,cleanup_deadline-time.monotonic()))
                            cleanup_observations.append(canceled)
                        save(evidence,'scoped-cancel-cleanup-observations.json',cleanup_observations)
                    except Exception as cancel_error: save(evidence,'scoped-cancel-error.json',{'type':type(cancel_error).__name__,'message':str(cancel_error)})
            finally:
                stop.set();observer.join(timeout=10);assert not observer.is_alive()
                save(evidence,'browser-observation.json',browser)
    finally:
        if mcp: save(evidence,'mcp-messages.json',mcp.received)
        if installed:
            command('uninstall',[extracted,'uninstall','codex','--project',project,'--json'],environment,project,evidence)
            config=tomllib.loads(registration.read_text())
            uninstalled='decision_browser' not in config.get('mcp_servers',{}) and config['project_doc_max_bytes']==65536
        save(evidence,'registration-cleanup.json',{'uninstalled':uninstalled})
    return {'engine':'decision-browser','native_result':result,'original_error':first_error,
            'methods':mcp.methods if mcp else [],'dispatch':getattr(mcp,'dispatch',[]),'registration_uninstalled':uninstalled,
            'native_cleanup_output':canceled,'native_cleanup_output_scope':'scoped cancel/status only; never accepted task success'}


def run_jev(case,chrome,runtime,evidence,environment,processes):
    assert version('jev-ra')=='0.2.8' and version('browser-harness')=='0.1.13'
    profile=runtime/'c';daemon_runtime=runtime/'r';port=None;mcp=None;first_error=None;result=None
    environment.update(BH_HOME=str(runtime/'bh'),BH_RUNTIME_DIR=str(daemon_runtime),BH_TMP_DIR=str(runtime/'log'),
        BU_NAME='t19-native-deadline',JEV_RA_MODEL=case.model,JEV_RA_API_KEY=case.dummy_token,JEV_RA_ENDPOINT=case.provider_url,
        JEV_RA_MAX_STEPS='24',JEV_RA_MAX_DECISIONS='12',JEV_RA_TIMEOUT_S='75')
    with owned(chrome_arguments(chrome,profile),'chrome',environment,runtime,evidence,processes) as chrome_process:
        active=profile/'DevToolsActivePort';bootstrap_wait(chrome_process,lambda:active.is_file() and active.stat().st_size)
        port=int(active.read_text().splitlines()[0]);version_response=read_json(port,'/json/version')
        assert version_response['Browser']=='Chrome/160.0.8195.19';save(evidence,'browser-version.json',version_response)
        environment['BU_CDP_URL']=f'http://127.0.0.1:{port}'
        with owned([sys.executable,'-m','browser_harness.daemon'],'daemon',environment,runtime,evidence,processes) as daemon:
            bootstrap_wait(daemon,lambda:(daemon_runtime/'bu.sock').is_socket())
            assert int((daemon_runtime/'bu.pid').read_text().split()[0])==daemon.pid
            with owned([Path(sys.executable).parent/'jev-ra-mcp'],'mcp',dict(environment,JEV_RA_VIEWPORT='900x557'),runtime,evidence,processes,stdio=True) as process:
                mcp=Mcp(process)
                hello=mcp.call('initialize',{'protocolVersion':'2025-11-25','capabilities':{},'clientInfo':{'name':'native-owned-jev-deadline','version':'1'}},15)
                assert hello['serverInfo']=={'name':'jev-ra','version':'0.2.8'}
                mcp.send(method='notifications/initialized');listing=mcp.call('tools/list',{},15);save(evidence,'tools-list.json',listing)
                try:
                    deadline=case.start()
                    opened=bounded_tool(mcp,deadline,'browser_open',{'url':case.fixture_url})
                    save(evidence,'first-open-output.json',opened);assert opened['url']==case.fixture_url
                    native=bounded_tool(mcp,deadline,'browser_run',{'goal':case.goal,'values':{},'max_steps':24})
                    save(evidence,'first-run-output.json',native);deadline.accept_terminal(native)
                    assert native['status']=='done' and native['reason']=='goal_achieved',native
                    targets=read_json(port,'/json/list');save(evidence,'targets-after-result.json',targets)
                    assert any(row.get('url')==case.target_url for row in targets)
                    result={'browser_open':opened,'browser_run':native,'hello':hello,'actual_target_url':case.target_url}
                except Exception as error: first_error=record_error(evidence,error)
                finally:
                    try: save(evidence,'scoped-close-output.json',mcp.tool('browser_close',{},10))
                    except Exception as close_error: save(evidence,'scoped-close-error.json',{'type':type(close_error).__name__,'message':str(close_error)})
                    save(evidence,'mcp-messages.json',mcp.received)
                    save(evidence,'original-native-run-output-during-cleanup.json',{
                        'response':retained_tool_response(mcp,'browser_run'),
                        'scope':'raw original browser_run response observed during cleanup, or null if client never returned'})
    return {'engine':'jev-ra','native_result':result,'original_error':first_error,'methods':mcp.methods if mcp else [],
            'dispatch':getattr(mcp,'dispatch',[]),
            'native_cleanup_output':retained_tool_response(mcp,'browser_run'),
            'native_cleanup_output_scope':'raw original response during cleanup; never accepted task success',
            'viewport_configuration':{'JEV_RA_VIEWPORT':'900x557','scope':'mcp_child_only'}}


def main():
    parser=argparse.ArgumentParser();parser.add_argument('--engine',choices=('decision-browser','jev-ra'),required=True)
    parser.add_argument('--late',action='store_true');parser.add_argument('--runtime',type=Path,required=True)
    parser.add_argument('--evidence',type=Path,required=True);parser.add_argument('--product',type=Path,required=True)
    parser.add_argument('--chrome',type=Path,required=True);args=parser.parse_args()
    assert args.late, 'wall75_packet_has_only_two_late_cases'
    runtime=args.runtime.resolve(strict=True);evidence=args.evidence.resolve(strict=True)
    product=args.product.resolve(strict=True);chrome=args.chrome.resolve(strict=True)
    assert runtime.parent==Path('/tmp') and runtime.name.startswith('jd.') and os.getuid()!=0
    assert sha(product.read_bytes())==BINARY_SHA and sha(chrome.read_bytes())==CHROME_BINARY_SHA
    environment=scoped_environment(runtime);environment['DECISION_BROWSER_CHROME']=str(chrome)
    processes=[];observed=None;bootstrap_error=None;case=None
    try:
        with Wall75DeadlineCase('db' if args.engine=='decision-browser' else 'jev',args.late,evidence,timeout_seconds=75.0) as case:
            if args.engine=='decision-browser': observed=run_db(case,product,runtime,evidence,environment,processes)
            else: observed=run_jev(case,chrome,runtime,evidence,environment,processes)
    except Exception as error:
        bootstrap_error={'type':type(error).__name__,'message':str(error),'monotonic_ns':time.monotonic_ns()}
        save(evidence,'original-bootstrap-or-cleanup-error.json',bootstrap_error)
    finally:
        snapshot=case.snapshot() if case else None
        if snapshot is not None: save(evidence,'independent-case.json',snapshot)
        profiles=list((runtime/'t').glob('decision-browser-rust-cdp-*'))
        rows=subprocess.check_output(['ps','-ax','-o','pid=','-o','command='],text=True)
        remaining=[row.strip() for row in rows.splitlines() if str(runtime) in row and str(os.getpid())!=row.split()[0]]
        native={'engine':args.engine,'late':args.late,'diagnostic_seconds':75.0,'product_configured_limits':LIMITS,
            'native_attempts':1,'observed':observed,'bootstrap_error':bootstrap_error,'processes':processes,
            'profiles_remaining':list(map(str,profiles)),'owned_processes_remaining':remaining,
            'physical_input_claim_limit':'Only observed target GET/write effects are bounded; no claim of absence of every physical CDP input.',
            'external_provider_calls':0,'paid_calls':0,'scored_t19_trials':0}
        native['native_observation']=classify_observation(native,snapshot)
        save(evidence,'native-case.json',native)
        assert bootstrap_error is None and observed is not None and snapshot is not None and not remaining and not profiles


if __name__=='__main__': main()
