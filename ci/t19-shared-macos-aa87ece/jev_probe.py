"""Stock native Jev wall75/wire observations; no provider-policy edits."""
import argparse
from contextlib import contextmanager
import hashlib
from http.client import HTTPConnection
from importlib.metadata import version
import json
import os
from pathlib import Path
import platform
import signal
import shutil
import subprocess
import sys
import time
from urllib.parse import urlsplit
from websockets.sync.client import connect
from deadline_case import DeadlineCase
from wire_cap_case import WireCapCase, SECONDS
from supervisor import DeadlineElapsed
from jev_mcp import Mcp
from jev_support import CHROME_SHA, LIMITS, chrome_arguments, classify_observation


def save(root,name,value):
    with (root/name).open('x') as output:
        json.dump(value,output,indent=2)
        output.write('\n')


def read_json(port,path):
    connection=HTTPConnection('127.0.0.1',port,timeout=2)
    try:
        connection.request('GET',path);response=connection.getresponse();assert response.status==200
        return json.loads(response.read())
    finally: connection.close()

def scoped_environment(runtime):
    env={key:os.environ[key] for key in ('PATH','LANG','TERM') if key in os.environ}
    for name in ('h','x','s','k','t','log'): (runtime/name).mkdir(mode=0o700)
    env.update(HOME=str(runtime/'h'),TMPDIR=str(runtime/'t'),XDG_CONFIG_HOME=str(runtime/'x'),
               XDG_STATE_HOME=str(runtime/'s'),XDG_CACHE_HOME=str(runtime/'k'),CODEX_HOME=str(runtime/'s'),TZ='UTC',JEV_RA_LOCALE='',PYTHONDONTWRITEBYTECODE='1')
    return env

@contextmanager
def owned(command_args,role,environment,runtime,evidence,processes,stdio=False):
    with (evidence/(role+'.stderr')).open('x') as stderr:
        process=subprocess.Popen(list(map(str,command_args)),env=chrome_environment(environment) if role=='chrome' else dict(environment),cwd=runtime,
            stdin=subprocess.PIPE if stdio else subprocess.DEVNULL,stdout=subprocess.PIPE if stdio else subprocess.DEVNULL,
            stderr=stderr,text=True,bufsize=1,start_new_session=True)
        record={'role':role,'pid':process.pid,'command':list(map(str,command_args)),'environment_keys':sorted(chrome_environment(environment) if role=='chrome' else environment),'home_present':role!='chrome' and 'HOME' in environment}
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

def run_wall(case,chrome,runtime,evidence,environment,processes):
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
                    observe_browser(port,case.fixture_url,chrome,profile,runtime,evidence,processes)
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

def run_wire(case,chrome,runtime,evidence,environment,processes):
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
                    observe_browser(port,case.fixture_url,chrome,profile,runtime,evidence,processes)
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


def chrome_environment(environment):
    child = dict(environment)
    child.pop('HOME', None)
    return child


def observe_browser(port,expected_url,chrome,profile,runtime,evidence,processes):
    """Passive owned-target proof; receipt failure never replaces original native run."""
    observation = {'processes':[], 'cdp_version':None, 'profile':str(profile),
                   'target_url':None, 'renderer_limit':None}
    try:
        assert profile.parent == runtime and profile.name == 'c'
        record, = [row for row in processes if row['role'] == 'chrome']
        line = subprocess.check_output(['ps','-p',str(record['pid']),'-o','pid=','-o','command='],text=True).strip()
        pid,actual = line.split(None,1)
        assert int(pid) == record['pid'] and actual.startswith(str(chrome)+' ')
        assert '--user-data-dir='+str(profile) in actual and '--no-sandbox' not in actual
        observation['processes'] = [{'pid':int(pid),'command':actual,'executable_sha256':hashlib.sha256(chrome.read_bytes()).hexdigest()}]
        observation['cdp_version'] = read_json(port,'/json/version')
        target, = [row for row in read_json(port,'/json/list') if row.get('type') == 'page' and row.get('url') == expected_url]
        endpoint = target['webSocketDebuggerUrl']
        address = urlsplit(endpoint)
        assert address.scheme == 'ws' and address.hostname == '127.0.0.1' and address.port == port
        expression = """({target_url:location.href,title:document.title,status:document.querySelector('#status')?.textContent,
          body_marker:document.body.innerText.slice(0,512),ready_state:document.readyState,
          viewport:{inner_width:innerWidth,inner_height:innerHeight,device_pixel_ratio:devicePixelRatio},
          navigator_language:navigator.language,navigator_languages:Array.from(navigator.languages),
          timezone:Intl.DateTimeFormat().resolvedOptions().timeZone,locale:Intl.DateTimeFormat().resolvedOptions().locale})"""
        with connect(endpoint,open_timeout=2,close_timeout=1) as socket:
            socket.send(json.dumps({'id':1,'method':'Runtime.evaluate','params':{'expression':expression,'returnByValue':True}}))
            due = time.monotonic()+3
            while time.monotonic()<due:
                response = json.loads(socket.recv(timeout=max(.001,due-time.monotonic())))
                if response.get('id') == 1:
                    assert 'error' not in response and 'exceptionDetails' not in response['result']
                    observed = response['result']['result']['value']
                    assert observed['target_url'] == expected_url
                    observation.update(observed)
                    break
            else:
                raise TimeoutError('owned renderer observation exceeded3s')
    except Exception as error:
        observation['renderer_limit'] = {'type':type(error).__name__,'message':str(error)}
    save(evidence,'browser-observation.json',observation)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--chrome',type=Path,required=True)
    parser.add_argument('--case',choices=('wall75','attempts','bytes'),required=True)
    parser.add_argument('--runtime',type=Path,required=True)
    parser.add_argument('--evidence',type=Path,required=True)
    args = parser.parse_args()
    assert platform.system() == 'Darwin' and platform.machine() == 'arm64' and os.getuid() != 0
    assert sys.version_info[:3] == (3,13,5)
    assert args.chrome.is_absolute() and args.runtime.is_absolute() and args.evidence.is_absolute()
    runtime,evidence,chrome = args.runtime.resolve(strict=True),args.evidence.resolve(strict=True),args.chrome.resolve(strict=True)
    assert runtime.parent == Path('/tmp').resolve() and runtime.name.startswith('jd.')
    assert hashlib.sha256(chrome.read_bytes()).hexdigest() == CHROME_SHA
    identity = runtime.stat()
    save(evidence,'runtime-ownership.json',{'runtime':str(runtime),'uid':identity.st_uid,'device':identity.st_dev,'inode':identity.st_ino})
    environment = scoped_environment(runtime)
    processes,observed,bootstrap_error,case = [],None,None,None
    try:
        owned_case = DeadlineCase('jev',True,evidence,timeout_seconds=75.0) if args.case == 'wall75' else WireCapCase('jev',args.case,evidence)
        with owned_case as case:
            if args.case == 'wall75':
                observed = run_wall(case,chrome,runtime,evidence,environment,processes)
            else:
                (evidence/'fixture-start.html').write_bytes(case.page(0))
                observed = run_wire(case,chrome,runtime,evidence,environment,processes)
    except Exception as error:
        bootstrap_error = {'type':type(error).__name__,'message':str(error),'monotonic_ns':time.monotonic_ns()}
        save(evidence,'original-bootstrap-or-cleanup-error.json',bootstrap_error)
    finally:
        helper_name = 'deadline-case.json' if args.case == 'wall75' else 'wire-cap-case.json'
        snapshot = None
        if (evidence/helper_name).is_file():
            raw = (evidence/helper_name).read_bytes()
            snapshot = json.loads(raw)
            with (evidence/'independent-case.json').open('xb') as output:
                output.write(raw)
        ps = subprocess.check_output(['ps','-ax','-o','pid=','-o','command='],text=True)
        remaining = [row.strip() for row in ps.splitlines() if str(runtime) in row and str(os.getpid()) != row.split()[0]]
        current = runtime.stat()
        assert (current.st_uid,current.st_dev,current.st_ino) == (identity.st_uid,identity.st_dev,identity.st_ino)
        profile = runtime/'c'
        if not remaining and profile.exists():
            assert not profile.is_symlink()
            shutil.rmtree(profile)
        profiles = [str(profile)] if profile.exists() else []
        native = {'engine':'jev-ra','product_configured_limits':LIMITS,'native_attempts':1,
            'observed':observed,'bootstrap_error':bootstrap_error,'processes':processes,
            'owned_runtime':str(runtime),'profile':str(profile),
            'profiles_remaining':profiles,'owned_processes_remaining':remaining,
            'external_provider_calls':0,'paid_calls':0,'scored_t19_trials':0}
        if args.case == 'wall75':
            native.update(late=True,diagnostic_seconds=75.0,
                physical_input_claim_limit='Only observed target GET/write effects are bounded; no claim of absence of every physical CDP input.')
            native['native_observation'] = classify_observation(native,snapshot)
        else:
            native.update(mode=args.case,physical_dispatch_or_step_equivalence_proven=False)
        save(evidence,'native-case.json',native)
        save(evidence,'native-profile-cleanup.json',{'owned_runtime':str(runtime),'profile':str(profile),
            'profile_removed':not profile.exists(),'remaining_owned_processes':remaining,
            'known_processes_reaped':all('exit_code' in row for row in processes)})
        for path in (runtime/'log').glob('*.log'):
            (evidence/('native-'+path.name)).write_bytes(path.read_bytes())
        assert bootstrap_error is None and observed is not None and snapshot is not None and not remaining and not profiles


if __name__ == '__main__':
    main()
