"""One installed native macOS DB hard-control observation, preserving original output."""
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
from db_support import CHROME_SHA,CHROME_VERSION,JOB,LIMITS,REF,SOURCE,TREE,classify_observation,extract_package,file_sha,save,sha,validate_build
from db_observer import observe

def host_facts():
    env=os.environ
    assert platform.system()=='Darwin' and platform.machine()=='arm64' and os.getuid()!=0
    assert sys.version_info[:3]==(3,13,5) and platform.mac_ver()[0].split('.')[0]=='15'
    assert env['RUNNER_OS']=='macOS' and env['RUNNER_ARCH']=='ARM64' and env['RUNNER_ENVIRONMENT']=='github-hosted'
    assert env['GITHUB_REPOSITORY']=='HaffASE/decision-browser' and env['GITHUB_REF']==REF and env['GITHUB_JOB']==JOB
    assert env['GITHUB_RUN_ATTEMPT']=='1' and not env.get('GH_TOKEN') and not env.get('GITHUB_TOKEN')
    assert version('websockets')=='15.0.1'
    return {'system':'Darwin','machine':'arm64','macos':platform.mac_ver()[0],'uid':os.getuid(),
            'python':platform.python_version(),'github_run_id':int(env['GITHUB_RUN_ID']),'github_job':env['GITHUB_JOB'],
            'github_ref':env['GITHUB_REF'],'github_sha':env['GITHUB_SHA'],'runner_environment':'github-hosted'}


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
            if process.stdin and not process.stdin.closed:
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


def bounded_tool(mcp,deadline,name,args):
    deadline.require_open('before_'+name)
    if not hasattr(mcp,'dispatch'): mcp.dispatch=[]
    record={'tool':name,'sent_monotonic_ns':time.monotonic_ns(),'elapsed_seconds':deadline.elapsed()}
    mcp.dispatch.append(record)
    try:
        result=mcp.tool(name,args,deadline.remaining())
        record['returned_monotonic_ns']=time.monotonic_ns()
        try: deadline.require_open('after_'+name)
        except Exception:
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


class OriginalWindow:
    """Use the meter's actual original start; never create a second clock origin."""
    def __init__(self,started_at):self.started_at=started_at;self.seconds=75.0
    def elapsed(self):return time.monotonic()-self.started_at
    def remaining(self):return max(0.0,self.seconds-self.elapsed())
    def require_open(self,stage):
        elapsed=self.elapsed()
        if elapsed>=self.seconds:
            from supervisor import DeadlineElapsed
            raise DeadlineElapsed(stage,elapsed)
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


def run_wall(case,extracted,runtime,evidence,environment,processes,proof,proof_sha):
    project=runtime/'project';project.mkdir();registration=project/'.codex/config.toml';registration.parent.mkdir()
    registration.write_text('project_doc_max_bytes = 65536\n')
    installed=None;mcp=None;run_id=None;first_error=None;result=None;uninstalled=False;canceled=None;snapshots=[]
    try:
        command('install',[extracted,'install','codex','--project',project,'--admission','task_scope','--json'],environment,project,evidence)
        config=tomllib.loads(registration.read_text());record=config['mcp_servers']['decision_browser']
        installed=Path(record['command']).resolve(strict=True)
        assert installed.is_relative_to(runtime) and sha(installed.read_bytes())==proof['binary_sha256']
        assert record['args']==['serve','--admission','task_scope'] and config['project_doc_max_bytes']==65536
        save(evidence,'installed.json',{'installed_sha256':sha(installed.read_bytes()),'registration':record,'launched_registered_command':True,'build_proof_sha256':proof_sha,'source_commit':SOURCE,'source_tree':TREE,'archive_sha256':proof['archive_sha256']})
        environment.update(DECISION_BROWSER_PROVIDER='local',DECISION_BROWSER_MODEL=case.model,
            DECISION_BROWSER_ENDPOINT=case.provider_url,DECISION_BROWSER_CONFIG_FILE=str(runtime/'no-provider.json'))
        with owned([installed,*record['args']],'mcp',environment,runtime,evidence,processes,stdio=True) as process:
            mcp=Mcp(process)
            hello=mcp.call('initialize',{'protocolVersion':'2025-11-25','capabilities':{},'clientInfo':{'name':'native-owned-db-deadline','version':'1'}},15)
            assert hello['serverInfo']=={'name':'decision-browser','version':'0.4.0'}
            save(evidence,'initialize.json',hello)
            mcp.send(method='notifications/initialized');listing=mcp.call('tools/list',{},15)
            capabilities=mcp.tool('capabilities',{},10)
            assert capabilities['provider']=='local' and capabilities['provider_ready'] and capabilities['admission_mode']=='task_scope' and capabilities['api_key_present'] is False
            save(evidence,'tools-list.json',listing);save(evidence,'capabilities.json',capabilities)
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
                while snapshot['result']['terminal'] in ('queued','running') or 'total' not in snapshot['result']['timings']:
                    assert snapshot['result']['run_id']==run_id and snapshot['pending_proposal'] is None
                    deadline.require_open('before_get_task_wait');time.sleep(min(0.02,deadline.remaining()))
                    snapshot=bounded_tool(mcp,deadline,'get_task',{'run_id':run_id});snapshots.append(snapshot)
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
                save(evidence,'browser-observation.json',browser);save(evidence,'snapshots.json',snapshots)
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


def run_wire(case,extracted,runtime,evidence,environment,processes,proof,proof_sha):
    project=runtime/'project';project.mkdir();registration=project/'.codex/config.toml';registration.parent.mkdir()
    registration.write_text('project_doc_max_bytes = 65536\n')
    installed=None;mcp=None;run_id=None;failure=None;native=None;uninstalled=False;returned=False;snapshots=[];started=None
    try:
        command('install',[extracted,'install','codex','--project',project,'--admission','task_scope','--json'],environment,project,evidence)
        config=tomllib.loads(registration.read_text());record=config['mcp_servers']['decision_browser'];installed=Path(record['command']).resolve(strict=True)
        assert installed.is_relative_to(runtime) and sha(installed.read_bytes())==proof['binary_sha256'] and record['args']==['serve','--admission','task_scope']
        assert config['project_doc_max_bytes']==65536
        save(evidence,'installed.json',{'installed_sha256':sha(installed.read_bytes()),'registration':record,'launched_registered_command':True,'build_proof_sha256':proof_sha,'source_commit':SOURCE,'source_tree':TREE,'archive_sha256':proof['archive_sha256']})
        environment.update(DECISION_BROWSER_PROVIDER='local',DECISION_BROWSER_MODEL=case.model,DECISION_BROWSER_ENDPOINT=case.provider_url,
            DECISION_BROWSER_CONFIG_FILE=str(runtime/'no-provider.json'))
        with owned([installed,*record['args']],'mcp',environment,runtime,evidence,processes,stdio=True) as process:
            mcp=Mcp(process)
            hello=mcp.call('initialize',{'protocolVersion':'2025-11-25','capabilities':{},'clientInfo':{'name':'native-owned-wire-cap-db','version':'1'}},15)
            assert hello['serverInfo']=={'name':'decision-browser','version':'0.4.0'}
            mcp.send(method='notifications/initialized');save(evidence,'tools-list.json',mcp.call('tools/list',{},15))
            capabilities=mcp.tool('capabilities',{},10);save(evidence,'capabilities.json',capabilities)
            assert capabilities['provider']=='local' and capabilities['provider_ready'] and capabilities['admission_mode']=='task_scope' and capabilities['api_key_present'] is False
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



def command(label,arguments,environment,cwd,evidence):
    with owned(arguments,label,environment,cwd,evidence,[],stdio=True) as process:
        output,_=process.communicate(timeout=40)
        (evidence/(label+'.stdout')).write_text(output)
        # communicate closes stdin; prevent a second close in the context exit.
        process.stdin=None
        save(evidence,label+'-command.json',{'command':list(map(str,arguments)),
             'exit_code':process.returncode,'environment_keys':sorted(environment)})
        assert process.returncode==0,label+' failed'


def scoped_environment(runtime,chrome):
    for name in ('home','state','cache','config','t'):(runtime/name).mkdir(mode=0o700)
    environment={key:os.environ[key] for key in ('PATH','LANG','TERM') if key in os.environ}
    environment.update(HOME=str(runtime/'home'),CODEX_HOME=str(runtime/'state'),TMPDIR=str(runtime/'t'),
        XDG_CONFIG_HOME=str(runtime/'config'),XDG_STATE_HOME=str(runtime/'state'),XDG_CACHE_HOME=str(runtime/'cache'),
        TZ='UTC',PYTHONDONTWRITEBYTECODE='1',DECISION_BROWSER_CHROME=str(chrome),
        DECISION_BROWSER_CONFIG_FILE=str(runtime/'no-provider.json'))
    return environment


def scoped_leftovers(runtime):
    from db_observer import process_table
    rows=process_table()
    # The only inspected resources are this independently marked, fresh root.
    return [row for row in rows if str(runtime) in row['command'] and row['pid']!=os.getpid()]


def main():
    parser=argparse.ArgumentParser()
    for name in ('candidate','build-proof','chrome','evidence'):parser.add_argument('--'+name,type=Path,required=True)
    parser.add_argument('--case',choices=('wall75','attempts','bytes'),required=True)
    args=parser.parse_args()
    assert all(getattr(args,name).is_absolute() for name in ('candidate','build_proof','chrome','evidence'))
    assert not args.evidence.exists() and not args.evidence.is_symlink()
    evidence=args.evidence.parent.resolve(strict=True)/args.evidence.name;evidence.mkdir(mode=0o700)
    save(evidence,'db_started.json',{'status':'STARTED_ORIGINAL_DB_LIMIT_CASE_PENDING','case':args.case,
        'source_commit':SOURCE,'source_tree':TREE,'github_run_id':os.environ.get('GITHUB_RUN_ID'),
        'github_job':os.environ.get('GITHUB_JOB'),'native_attempts_planned':1})
    runtime=None;identity=None;owner_sha=None;processes=[];observed=None;bootstrap_error=None;case=None;snapshot=None
    cleanup_errors=[];remaining=[];profiles=[];removed=False;proof_sha=None;proof=None
    try:
        save(evidence,'host.json',host_facts())
        proof,proof_sha,archive=validate_build(args.candidate,args.build_proof)
        (evidence/'build-proof.json').write_bytes(args.build_proof.read_bytes())
        assert file_sha(evidence/'build-proof.json')==proof_sha
        chrome=args.chrome.resolve(strict=True);assert chrome.is_file() and os.access(chrome,os.X_OK) and file_sha(chrome)==CHROME_SHA
        runtime=Path(tempfile.mkdtemp(prefix='dl.',dir='/tmp')).resolve(strict=True);identity=runtime.stat()
        assert runtime.parent==Path('/tmp').resolve() and len(str(runtime/'t/com.google.Chrome.XXXXXXXX/SingletonSocket').encode())<108
        marker={'path':str(runtime),'uid':identity.st_uid,'device':identity.st_dev,'inode':identity.st_ino}
        save(runtime,'owner.json',marker);owner_sha=file_sha(runtime/'owner.json')
        save(evidence,'ownership.json',dict(marker,marker_sha256=owner_sha))
        extracted=extract_package(archive,runtime,proof);environment=scoped_environment(runtime,chrome)
        if args.case=='wall75':
            from deadline_case import DeadlineCase
            case=DeadlineCase('db',True,evidence,timeout_seconds=75.0)
        else:
            from wire_cap_case import WireCapCase
            case=WireCapCase('db',args.case,evidence)
        with case:
            if args.case!='wall75':(evidence/'fixture-start.html').write_bytes(case.page(0))
            run=run_wall if args.case=='wall75' else run_wire
            observed=run(case,extracted,runtime,evidence,environment,processes,proof,proof_sha)
    except Exception as error:
        bootstrap_error={'type':type(error).__name__,'message':str(error),'monotonic_ns':time.monotonic_ns()}
        save(evidence,'original-bootstrap-or-cleanup-error.json',bootstrap_error)
    finally:
        if case is not None:
            snapshot=case.snapshot();save(evidence,'independent-case.json',snapshot)
            auto=evidence/('deadline-case.json' if args.case=='wall75' else 'wire-cap-case.json')
            if not auto.is_file() or json.loads(auto.read_bytes())!=snapshot:
                cleanup_errors.append({'type':'IndependentReceiptMismatch','message':'Primitive auto receipt missing or differs from final snapshot'})
        if runtime is not None:
            try:
                profiles=list((runtime/'t').glob('decision-browser-rust-cdp-*'));remaining=scoped_leftovers(runtime)
                if not profiles and not remaining:
                    current=runtime.stat();assert not runtime.is_symlink()
                    assert (current.st_uid,current.st_dev,current.st_ino)==(identity.st_uid,identity.st_dev,identity.st_ino)
                    assert file_sha(runtime/'owner.json')==owner_sha
                    shutil.rmtree(runtime);removed=not runtime.exists()
            except Exception as error:cleanup_errors.append({'type':type(error).__name__,'message':str(error)})
        cleanup={'scratch_removed':removed,'profiles_remaining':list(map(str,profiles)),
            'owned_processes_remaining':remaining,'errors':cleanup_errors,'user_registries_accessed':False}
        save(evidence,'cleanup.json',cleanup)
        native={'engine':'decision-browser','product_configured_limits':LIMITS,
            'native_attempts':observed['methods'].count('start_task') if observed else 0,
            'observed':observed,'bootstrap_error':bootstrap_error,'processes':processes,
            'profiles_remaining':list(map(str,profiles)),'owned_processes_remaining':remaining,
            'owned_runtime':str(runtime) if runtime else None,'cleanup':cleanup,
            'source_commit':SOURCE,'source_tree':TREE,'build_proof_sha256':proof_sha,
            'binary_sha256':proof['binary_sha256'] if proof else None,
            'external_provider_calls':0,'paid_calls':0,'scored_t19_trials':0}
        if args.case=='wall75':
            native.update(late=True,diagnostic_seconds=75.0,
                physical_input_claim_limit='Only observed target GET/write effects are bounded; no claim of absence of every physical CDP input.')
        else:native.update(mode=args.case,physical_dispatch_or_step_equivalence_proven=False)
        if args.case=='wall75':native['native_observation']=classify_observation(native,snapshot)
        save(evidence,'native-case.json',native)
    ready=(bootstrap_error is None and observed is not None and snapshot is not None and removed
           and not cleanup_errors and not profiles and not remaining)
    print(json.dumps({'engine':'decision-browser','case':args.case,'status':'NATIVE_OBSERVATION_RETAINED' if ready else 'INCOMPLETE_NATIVE_OBSERVATION',
         'scope':'Unscored native hard-control evidence; final acceptance is independently validated.'}),flush=True)
    return 0 if ready else 1


if __name__=='__main__':raise SystemExit(main())
