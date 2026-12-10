"""One native stock Jev case on an explicit owned Chrome and loopback fixture."""
import argparse
from contextlib import contextmanager
import hashlib
from http.client import HTTPConnection
from importlib.metadata import version
import json
import os
from pathlib import Path
import platform
import shutil
import signal
import subprocess
import sys
import time
from urllib.parse import urlsplit

from websockets.sync.client import connect
from fixture import OwnedFixture
from jev_support import CASES,CHROME_VERSION,PLATFORMS,chrome_arguments


def save(root,name,value):
    with (root/name).open('x') as output:
        json.dump(value,output,indent=2);output.write('\n')


def read_json(port,route):
    connection=HTTPConnection('127.0.0.1',port,timeout=3)
    try:
        connection.request('GET',route);response=connection.getresponse()
        assert response.status==200
        return json.loads(response.read())
    finally:connection.close()


def chrome_environment(environment,platform_name):
    child=dict(environment)
    if platform_name=='macos':child.pop('HOME',None)
    return child


def scoped_environment(runtime):
    for name in ('h','x','s','k','t','log'):(runtime/name).mkdir(mode=0o700)
    environment={key:os.environ[key] for key in ('PATH','LANG','TERM') if key in os.environ}
    environment.update(HOME=str(runtime/'h'),CODEX_HOME=str(runtime/'s'),TMPDIR=str(runtime/'t'),
        XDG_CONFIG_HOME=str(runtime/'x'),XDG_STATE_HOME=str(runtime/'s'),XDG_CACHE_HOME=str(runtime/'k'),
        BH_HOME=str(runtime/'bh'),BH_RUNTIME_DIR=str(runtime/'r'),BH_TMP_DIR=str(runtime/'log'),
        BU_NAME='t19-owned-native-step',JEV_RA_VIEWPORT='900x557',JEV_RA_LOCALE='',TZ='UTC',PYTHONDONTWRITEBYTECODE='1')
    return environment


def target_witness(port,target_id):
    target,=[row for row in read_json(port,'/json/list') if row.get('id')==target_id and row.get('type')=='page']
    endpoint=target['webSocketDebuggerUrl'];address=urlsplit(endpoint)
    assert address.scheme=='ws' and address.hostname=='127.0.0.1' and address.port==port
    expression="""({target_url:location.href,title:document.title,status:document.querySelector('#status')?.textContent,
      body_marker:(document.body?.innerText||'').slice(0,700),ready_state:document.readyState,
      viewport:{inner_width:innerWidth,inner_height:innerHeight,device_pixel_ratio:devicePixelRatio},
      navigator_language:navigator.language,navigator_languages:Array.from(navigator.languages),
      timezone:Intl.DateTimeFormat().resolvedOptions().timeZone,locale:Intl.DateTimeFormat().resolvedOptions().locale})"""
    with connect(endpoint,open_timeout=3,close_timeout=1) as socket:
        socket.send(json.dumps({'id':1,'method':'Runtime.evaluate','params':{'expression':expression,'returnByValue':True}}))
        deadline=time.monotonic()+4
        while time.monotonic()<deadline:
            value=json.loads(socket.recv(timeout=max(.001,deadline-time.monotonic())))
            if value.get('id')==1:
                assert 'error' not in value and 'exceptionDetails' not in value['result']
                return dict(value['result']['result']['value'],target_id=target_id)
    raise TimeoutError('independent own-target DOM read timed out')


def main():
    parser=argparse.ArgumentParser()
    for name in ('chrome','runtime','evidence'):parser.add_argument('--'+name,type=Path,required=True)
    parser.add_argument('--case',choices=CASES,required=True)
    parser.add_argument('--platform',choices=tuple(PLATFORMS),required=True)
    args=parser.parse_args()
    assert sys.version_info[:3]==(3,13,5) and os.getuid()!=0
    pin=PLATFORMS[args.platform]
    assert platform.system()==pin['system'] and platform.machine()==pin['machine']
    assert version('jev-ra')=='0.2.8' and version('browser-harness')=='0.1.13'
    runtime,evidence,chrome=args.runtime.resolve(strict=True),args.evidence.resolve(strict=True),args.chrome.resolve(strict=True)
    assert runtime.parent==Path('/tmp').resolve() and runtime.name.startswith('js.')
    chrome_sha=hashlib.sha256(chrome.read_bytes()).hexdigest();assert chrome_sha==pin['binary_sha256']
    identity=runtime.stat();profile=runtime/'c'
    assert not profile.exists()
    environment=scoped_environment(runtime)
    # Only this native process receives this newly constructed private environment.
    os.environ.clear();os.environ.update(environment)
    cases=Path(__file__).resolve().parent.parent/'cases'
    sys.path.insert(0,str(cases))
    from native_cases import run_case
    from jev_ra.browser.session import Session
    from jev_ra.config import Config,Viewport,Budgets
    records=[];sessions=[];report=None;first_error=None;port=None;emergency_closes=[]
    browser={'platform':args.platform,'owned_runtime':str(runtime),'profile':str(profile),
             'fresh_profile_prelaunch_absent':True,'processes':[],'cdp_version':None,
             'initial':None,'before_close':None,'before_close_calls':0,'observer_errors':[]}

    @contextmanager
    def owned(command,role):
        child=chrome_environment(environment,args.platform) if role=='chrome' else dict(environment)
        with (evidence/(role+'.stderr')).open('x') as stderr:
            process=subprocess.Popen(list(map(str,command)),cwd=runtime,env=child,stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,stderr=stderr,start_new_session=True)
            row={'role':role,'pid':process.pid,'command':list(map(str,command)),
                 'environment_keys':sorted(child),'home_present':'HOME' in child}
            records.append(row)
            try:yield process
            finally:
                signals=[]
                if process.poll() is None:
                    os.killpg(process.pid,signal.SIGTERM);signals.append('SIGTERM_owned_process_group')
                    try:process.wait(timeout=8)
                    except subprocess.TimeoutExpired:
                        os.killpg(process.pid,signal.SIGKILL);signals.append('SIGKILL_owned_process_group')
                process.wait(timeout=8);row.update(exit_code=process.returncode,cleanup_signals=signals)

    def wait_for(process,predicate):
        due=time.monotonic()+20
        while time.monotonic()<due:
            assert process.poll() is None
            if predicate():return
            time.sleep(.02)
        raise TimeoutError('owned native bootstrap timed out')

    try:
        with OwnedFixture(args.case,evidence) as fixture:
            config=Config(endpoint=fixture.base_url+'/forbidden-provider',model='t19-owned-native-step',api_key=None,
                locale='',viewport=Viewport(900,557),budgets=Budgets(24,12,75))
            with owned(chrome_arguments(chrome,profile),'chrome') as chrome_process:
                active=profile/'DevToolsActivePort'
                wait_for(chrome_process,lambda:active.is_file() and active.stat().st_size)
                port=int(active.read_text().splitlines()[0]);browser['cdp_version']=read_json(port,'/json/version')
                assert browser['cdp_version']['Browser']=='Chrome/'+CHROME_VERSION
                line=subprocess.check_output(['ps','-ww','-p',str(chrome_process.pid),'-o','pid=','-o','command='],text=True).strip()
                pid,raw=line.split(None,1);argv=list(map(str,chrome_arguments(chrome,profile)))
                assert int(pid)==chrome_process.pid and raw==' '.join(argv)
                browser['processes']=[{'pid':chrome_process.pid,'executable':str(chrome),'arguments':argv,
                    'command':raw,'executable_sha256':chrome_sha}]
                environment['BU_CDP_URL']=f'http://127.0.0.1:{port}'
                os.environ['BU_CDP_URL']=environment['BU_CDP_URL']
                with owned([sys.executable,'-m','browser_harness.daemon'],'daemon') as daemon:
                    wait_for(daemon,lambda:(runtime/'r/bu.sock').is_socket())
                    assert int((runtime/'r/bu.pid').read_text().split()[0])==daemon.pid
                    def factory(received_config):
                        assert received_config is config and not sessions
                        session=Session(config=received_config);sessions.append(session)
                        try:browser['initial']=target_witness(port,session.target_id)
                        except Exception as error:
                            browser['observer_errors'].append({'phase':'initial','type':type(error).__name__,'message':str(error)})
                            raise
                        return session
                    def before_close(session):
                        browser['before_close_calls']+=1
                        assert len(sessions)==1 and session is sessions[0] and browser['before_close_calls']==1
                        try:browser['before_close']=target_witness(port,session.target_id)
                        except Exception as error:
                            browser['observer_errors'].append({'phase':'before_close','type':type(error).__name__,'message':str(error)})
                            raise
                    fixture.observer=before_close
                    try:
                        report=run_case(args.case,session_factory=factory,fixture=fixture,config=config,evidence_dir=evidence/'case')
                    finally:
                        for session in sessions:
                            if session.target_id:
                                try:session.close();emergency_closes.append({'closed':True})
                                except Exception as error:emergency_closes.append({'closed':False,'type':type(error).__name__,'message':str(error)})
                if (evidence/'case/case.json').is_file():
                    with (evidence/'case.json').open('xb') as output:output.write((evidence/'case/case.json').read_bytes())
    except Exception as error:
        first_error={'type':type(error).__name__,'message':str(error)}
        save(evidence,'original-launcher-native-error.json',first_error)
    finally:
        if (evidence/'case/case.json').is_file() and not (evidence/'case.json').exists():
            with (evidence/'case.json').open('xb') as output:output.write((evidence/'case/case.json').read_bytes())
        save(evidence,'browser-observation.json',browser)
        ps=subprocess.check_output(['ps','-ax','-ww','-o','pid=','-o','command='],text=True)
        remaining=[row.strip() for row in ps.splitlines() if str(runtime) in row and str(os.getpid())!=row.split()[0]]
        current=runtime.stat()
        assert (current.st_uid,current.st_dev,current.st_ino)==(identity.st_uid,identity.st_dev,identity.st_ino)
        if not remaining and profile.exists():
            assert not profile.is_symlink();shutil.rmtree(profile)
        save(evidence,'native-case.json',{'case_kind':args.case,'platform':args.platform,'native_attempts':1,
            'owned_runtime':str(runtime),'profile':str(profile),'chrome_sha256':chrome_sha,'processes':records,
            'bootstrap_error':first_error,'case_status':report.get('status') if report else None,
            'emergency_session_closes':emergency_closes,'owned_processes_remaining':remaining,
            'profile_removed':not profile.exists(),'stock_session_count':len(sessions),
            'product_configured_limits':{'max_steps':24,'max_decisions':12,'max_seconds':75,'synthetic_bytes':131072},
            'external_provider_calls':0,'paid_calls':0,'scored_pairs':0})
        for path in (runtime/'log').glob('*.log'):(evidence/('native-'+path.name)).write_bytes(path.read_bytes())
    return 0 if first_error is None and report and report['status']=='PASS_NATIVE_DIAGNOSTIC_CASE' and not remaining and not profile.exists() and not emergency_closes else 1


if __name__=='__main__':raise SystemExit(main())
