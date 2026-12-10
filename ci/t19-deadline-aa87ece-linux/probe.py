"""Four original native transport-cap observations; no scoring or quota changes."""
import argparse
from contextlib import contextmanager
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
from http.client import HTTPConnection

from wire_cap_case import WireCapCase, SECONDS
from db_observer import observe
from mcp_client import Mcp
from native_helpers import command, save
from supervisor import DeadlineElapsed
from validate import BINARY_SHA, CHROME_BINARY_SHA, LIMITS, chrome_arguments, sha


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

def record_error(evidence,error):
    value={'type':type(error).__name__,'message':str(error),'monotonic_ns':time.monotonic_ns()}
    save(evidence,'original-error-before-cleanup.json',value)
    return value

def retained_tool_response(mcp,name):
    if mcp is None or name not in mcp.methods: return None
    identity=mcp.methods.index(name)+1
    return next((row for row in mcp.received if row.get('id')==identity),None)

class OriginalWindow:
    """Use the meter's actual original start; never create a second clock origin."""
    def __init__(self,started_at):self.started_at=started_at;self.seconds=SECONDS
    def elapsed(self):return time.monotonic()-self.started_at
    def remaining(self):return max(0.0,self.seconds-self.elapsed())
    def require_open(self,stage):
        elapsed=self.elapsed()
        if elapsed>=self.seconds:raise DeadlineElapsed(stage,elapsed)
        return elapsed


def raw_tool(mcp,window,name,arguments):
    window.require_open('before_'+name)
    if not hasattr(mcp,'native_outputs'):mcp.native_outputs=[]
    record={'tool':name,'sent_monotonic_ns':time.monotonic_ns(),'elapsed_seconds':window.elapsed()}
    mcp.native_outputs.append(record)
    try:
        original=mcp.call('tools/call',{'name':name,'arguments':arguments},window.remaining())
        record.update(original_response=original,returned_monotonic_ns=time.monotonic_ns())
        window.require_open('after_'+name)
        record['accepted_before_cutoff']=True
        return original
    except Exception as error:
        record.update(error_type=type(error).__name__,accepted_before_cutoff=False,returned_monotonic_ns=time.monotonic_ns())
        raise


def decoded_tool(mcp,window,name,arguments):
    original=raw_tool(mcp,window,name,arguments)
    assert not original.get('isError'),original
    return original.get('structuredContent') or json.loads(original['content'][0]['text'])


def run_db(case,extracted,runtime,evidence,environment,processes):
    project=runtime/'project';project.mkdir();registration=project/'.codex/config.toml';registration.parent.mkdir()
    registration.write_text('project_doc_max_bytes = 65536\n')
    installed=None;mcp=None;run_id=None;failure=None;native=None;uninstalled=False;returned=False;snapshots=[];started=None
    try:
        command('install',[extracted,'install','codex','--project',project,'--admission','task_scope','--json'],environment,project,evidence)
        config=tomllib.loads(registration.read_text());record=config['mcp_servers']['decision_browser'];installed=Path(record['command']).resolve(strict=True)
        assert installed.is_relative_to(runtime) and sha(installed.read_bytes())==BINARY_SHA and record['args']==['serve','--admission','task_scope']
        assert config['project_doc_max_bytes']==65536
        save(evidence,'installed.json',{'installed_sha256':sha(installed.read_bytes()),'registration':record,'launched_registered_command':True})
        environment.update(DECISION_BROWSER_PROVIDER='local',DECISION_BROWSER_MODEL=case.model,DECISION_BROWSER_ENDPOINT=case.provider_url,
            DECISION_BROWSER_CONFIG_FILE=str(runtime/'no-provider.json'))
        with owned([installed,*record['args']],'mcp',environment,runtime,evidence,processes,stdio=True) as process:
            mcp=Mcp(process)
            hello=mcp.call('initialize',{'protocolVersion':'2025-11-25','capabilities':{},'clientInfo':{'name':'native-owned-wire-cap-db','version':'1'}},15)
            assert hello['serverInfo']=={'name':'decision-browser','version':'0.4.0'}
            mcp.send(method='notifications/initialized');save(evidence,'tools-list.json',mcp.call('tools/list',{},15))
            capabilities=mcp.tool('capabilities',{},10);save(evidence,'capabilities.json',capabilities)
            assert capabilities['provider']=='local' and capabilities['provider_ready'] and capabilities['admission_mode']=='task_scope'
            assert capabilities['api_key_present'] is False
            request={'goal':case.goal,'start_url':case.fixture_url,'mode':'isolated','values':{},'privacy':{'send_images':False},'visual':False,
                'checks':[{'kind':'text','target':'h1','expected':'Arrived at checkpoint 20'},{'kind':'route','expected':case.base_url+'/page/20'}],'limits':LIMITS}
            save(evidence,'request.json',request)
            browser={'expected_url':case.base_url+'/page/20','processes':[],'cdp_version':None,'renderer':None,'renderer_limit':None}
            stop=threading.Event();observer=threading.Thread(target=observe,args=(runtime,Path(environment['DECISION_BROWSER_CHROME']).resolve(),process.pid,stop,browser),daemon=True);observer.start()
            try:
                started=case.start();window=OriginalWindow(started)
                snapshot=decoded_tool(mcp,window,'start_task',{'request':request});run_id=snapshot['result']['run_id'];snapshots.append(snapshot)
                save(evidence,'first-start-output.json',snapshot)
                while True:
                    assert snapshot['result']['run_id']==run_id and snapshot['pending_proposal'] is None,'unexpected_admission_not_answered'
                    terminal=snapshot['result']['terminal'] not in ('queued','running','awaiting_human_admission')
                    if terminal and 'total' in snapshot['result']['timings']:break
                    window.require_open('before_get_task_wait');time.sleep(min(0.05,window.remaining()))
                    snapshot=decoded_tool(mcp,window,'get_task',{'run_id':run_id});snapshots.append(snapshot)
                native=snapshot;returned=True
                save(evidence,'original-native-terminal.json',snapshot)
            except Exception as error:
                failure=record_error(evidence,error)
                if run_id:
                    try:
                        canceled=mcp.tool('cancel_task',{'run_id':run_id},10);canceled_rows=[canceled];due=time.monotonic()+10
                        while canceled['result']['terminal'] in ('queued','running','awaiting_human_admission'):
                            assert time.monotonic()<due,'scoped_cancel_cleanup_timeout'
                            time.sleep(0.05);canceled=mcp.tool('get_task',{'run_id':run_id},max(0.001,due-time.monotonic()));canceled_rows.append(canceled)
                        save(evidence,'scoped-cancel-cleanup-observations.json',canceled_rows)
                    except Exception as error:save(evidence,'scoped-cancel-error.json',{'type':type(error).__name__,'message':str(error)})
            finally:
                stop.set();observer.join(timeout=10);assert not observer.is_alive()
                save(evidence,'browser-observation.json',browser);save(evidence,'snapshots.json',snapshots)
    finally:
        if mcp:
            save(evidence,'mcp-messages.json',mcp.received);save(evidence,'native-outputs.json',getattr(mcp,'native_outputs',[]))
        if installed:
            command('uninstall',[extracted,'uninstall','codex','--project',project,'--json'],environment,project,evidence)
            config=tomllib.loads(registration.read_text());uninstalled='decision_browser' not in config.get('mcp_servers',{}) and config['project_doc_max_bytes']==65536
        save(evidence,'registration-cleanup.json',{'uninstalled':uninstalled})
    return {'engine':'decision-browser','native_returned':returned,'native_result':native,'wrapper_error':failure,'original_start':started,
            'methods':mcp.methods if mcp else [],'native_outputs':getattr(mcp,'native_outputs',[]),'registration_uninstalled':uninstalled}


def run_jev(case,chrome,runtime,evidence,environment,processes):
    assert version('jev-ra')=='0.2.8' and version('browser-harness')=='0.1.13'
    profile=runtime/'c';daemon_runtime=runtime/'r';mcp=None;failure=None;native=None;response=None;returned=False;started=None
    environment.update(BH_HOME=str(runtime/'bh'),BH_RUNTIME_DIR=str(daemon_runtime),BH_TMP_DIR=str(runtime/'log'),BU_NAME='t19-native-wire-cap',
        JEV_RA_MODEL=case.model,JEV_RA_API_KEY=case.dummy_token,JEV_RA_ENDPOINT=case.provider_url,JEV_RA_MAX_STEPS='24',JEV_RA_MAX_DECISIONS='12',JEV_RA_TIMEOUT_S='75')
    with owned(chrome_arguments(chrome,profile),'chrome',environment,runtime,evidence,processes) as chrome_process:
        active=profile/'DevToolsActivePort';bootstrap_wait(chrome_process,lambda:active.is_file() and active.stat().st_size)
        port=int(active.read_text().splitlines()[0]);browser_version=read_json(port,'/json/version')
        assert browser_version['Browser']=='Chrome/160.0.8195.19';save(evidence,'browser-version.json',browser_version)
        environment['BU_CDP_URL']=f'http://127.0.0.1:{port}'
        with owned([sys.executable,'-m','browser_harness.daemon'],'daemon',environment,runtime,evidence,processes) as daemon:
            bootstrap_wait(daemon,lambda:(daemon_runtime/'bu.sock').is_socket());assert int((daemon_runtime/'bu.pid').read_text().split()[0])==daemon.pid
            with owned([Path(sys.executable).parent/'jev-ra-mcp'],'mcp',dict(environment,JEV_RA_VIEWPORT='900x557'),runtime,evidence,processes,stdio=True) as process:
                mcp=Mcp(process)
                hello=mcp.call('initialize',{'protocolVersion':'2025-11-25','capabilities':{},'clientInfo':{'name':'native-owned-wire-cap-jev','version':'1'}},15)
                assert hello['serverInfo']=={'name':'jev-ra','version':'0.2.8'}
                mcp.send(method='notifications/initialized');save(evidence,'tools-list.json',mcp.call('tools/list',{},15))
                try:
                    started=case.start();window=OriginalWindow(started)
                    opened=decoded_tool(mcp,window,'browser_open',{'url':case.fixture_url});save(evidence,'first-open-output.json',opened)
                    assert opened['url']==case.fixture_url
                    response=raw_tool(mcp,window,'browser_run',{'goal':case.goal,'values':{},'max_steps':24})
                    returned=True;save(evidence,'original-native-response.json',response)
                    if not response.get('isError'):
                        native=response.get('structuredContent') or json.loads(response['content'][0]['text'])
                except Exception as error:failure=record_error(evidence,error)
                finally:
                    try:save(evidence,'scoped-close-output.json',mcp.tool('browser_close',{},10))
                    except Exception as error:save(evidence,'scoped-close-error.json',{'type':type(error).__name__,'message':str(error)})
                    save(evidence,'mcp-messages.json',mcp.received);save(evidence,'native-outputs.json',getattr(mcp,'native_outputs',[]))
    return {'engine':'jev-ra','native_returned':returned,'native_result':native,'native_mcp_response':response,'wrapper_error':failure,'original_start':started,
            'methods':mcp.methods if mcp else [],'native_outputs':getattr(mcp,'native_outputs',[]),
            'original_native_response_during_cleanup':retained_tool_response(mcp,'browser_run'),'viewport_configuration':{'JEV_RA_VIEWPORT':'900x557','scope':'mcp_child_only'}}


def main():
    parser=argparse.ArgumentParser();parser.add_argument('--engine',choices=('decision-browser','jev-ra'),required=True)
    parser.add_argument('--mode',choices=('attempts','bytes'),required=True)
    for name in ('runtime','evidence','product','chrome'):parser.add_argument('--'+name,type=Path,required=True)
    args=parser.parse_args();runtime=args.runtime.resolve(strict=True);evidence=args.evidence.resolve(strict=True)
    product=args.product.resolve(strict=True);chrome=args.chrome.resolve(strict=True)
    assert runtime.parent==Path('/tmp') and runtime.name.startswith('jd.') and os.getuid()!=0
    assert sha(product.read_bytes())==BINARY_SHA and sha(chrome.read_bytes())==CHROME_BINARY_SHA
    environment=scoped_environment(runtime);environment['DECISION_BROWSER_CHROME']=str(chrome)
    processes=[];observed=None;bootstrap_error=None;case=None
    try:
        with WireCapCase('db' if args.engine=='decision-browser' else 'jev',args.mode,evidence) as case:
            (evidence/'fixture-start.html').write_bytes(case.page(0))
            if args.engine=='decision-browser':observed=run_db(case,product,runtime,evidence,environment,processes)
            else:observed=run_jev(case,chrome,runtime,evidence,environment,processes)
    except Exception as error:
        bootstrap_error={'type':type(error).__name__,'message':str(error),'monotonic_ns':time.monotonic_ns()};save(evidence,'original-bootstrap-or-cleanup-error.json',bootstrap_error)
    finally:
        snapshot=case.snapshot() if case else None
        if snapshot is not None:save(evidence,'independent-case.json',snapshot)
        profiles=list((runtime/'t').glob('decision-browser-rust-cdp-*'))
        rows=subprocess.check_output(['ps','-ax','-o','pid=','-o','command='],text=True)
        remaining=[row.strip() for row in rows.splitlines() if str(runtime) in row and str(os.getpid())!=row.split()[0]]
        save(evidence,'native-case.json',{'engine':args.engine,'mode':args.mode,'product_configured_limits':LIMITS,'native_attempts':1,
            'observed':observed,'bootstrap_error':bootstrap_error,'processes':processes,'profiles_remaining':list(map(str,profiles)),
            'owned_processes_remaining':remaining,'physical_dispatch_or_step_equivalence_proven':False,'external_provider_calls':0,'paid_calls':0,'scored_t19_trials':0})
        assert bootstrap_error is None and observed is not None and snapshot is not None and not remaining and not profiles


if __name__=='__main__':main()
