import hashlib
from http.client import HTTPConnection
from importlib.metadata import version
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import time
from contextlib import contextmanager
from urllib.parse import urlsplit
from websockets.sync.client import connect
from jev_mcp import Mcp
from jev_support import CHROME_SHA,LIMITS,chrome_arguments
from supervisor import DeadlineElapsed
SECONDS=75.0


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
    if sys.platform == 'darwin':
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
