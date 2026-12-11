import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import threading
import time
import tomllib
from contextlib import contextmanager
from db_mcp import Mcp
from db_support import SOURCE,TREE,LIMITS,sha,save
from db_observer import observe
from supervisor import DeadlineElapsed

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


def record_error(evidence,error):
    value={'type':type(error).__name__,'message':str(error),'monotonic_ns':time.monotonic_ns()}
    save(evidence,'original-error-before-cleanup.json',value)
    return value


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
