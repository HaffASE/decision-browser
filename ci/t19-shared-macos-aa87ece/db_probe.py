"""One installed native DB realm on the supplied shared macOS fixture and Chrome."""
import argparse
import base64
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from importlib.metadata import version
import json
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import tomllib

from db_mcp import Mcp
from db_support import (CHROME_SHA,CHROME_VERSION,GOAL,JOB,LIMITS,MODEL,REF,SOURCE,TREE,
                        done_response,extract_package,file_sha,save,sha,valid_renderer,validate_build,watch)


def command(arguments,cwd,environment,timeout=40):
    result=subprocess.run(list(map(str,arguments)),cwd=cwd,env=environment,capture_output=True,text=True,timeout=timeout)
    return {'command':list(map(str,arguments)),'exit_code':result.returncode,'stdout':result.stdout,'stderr':result.stderr}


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


def realm_from(native,observer,cleanup,bindings,gets,failure):
    original_run_id=os.environ.get('GITHUB_RUN_ID','')
    value=observer['snapshots'][-1] if observer.get('snapshots') else None
    visible=False
    if value is not None:
        try:valid_renderer(value,bindings['fixture_url']);visible=True
        except (AssertionError,KeyError,TypeError):pass
    count=sum(row['path']=='/toy/' for row in gets)
    verified=native is not None and native['result']['terminal']==native['result']['functional']=='verified'
    hashes=all(isinstance(bindings.get(key),str) and re.fullmatch('[a-f0-9]{64}',bindings[key])
               for key in ('binary_sha256','build_proof_sha256','fixture_sha256'))
    passed=(failure is None and verified and visible and hashes and cleanup.get('verified') is True and count>0
            and bindings.get('start_task_calls')==1 and bindings.get('chrome_sha256')==CHROME_SHA
            and observer.get('status')=='OBSERVED_VISIBLE_READY_ON_OWNED_TARGET'
            and observer.get('browser_version_raw',{}).get('Browser')=='Chrome/'+CHROME_VERSION
            and observer.get('chrome_executable_sha256')==CHROME_SHA)
    viewport=value.get('viewport',{}) if value is not None else {}
    return {'engine':'decision-browser','status':'PASS_NATIVE_REALM' if passed else 'INCOMPLETE_NATIVE_REALM',
        'chrome_version':CHROME_VERSION if observer.get('browser_version_raw',{}).get('Browser')=='Chrome/'+CHROME_VERSION else None,
        'chrome_sha256':bindings.get('chrome_sha256'),'binary_sha256':bindings.get('binary_sha256'),
        'build_proof_sha256':bindings.get('build_proof_sha256'),'fixture_sha256':bindings.get('fixture_sha256'),
        'viewport':{'inner_width':viewport.get('innerWidth'),'inner_height':viewport.get('innerHeight'),'device_pixel_ratio':viewport.get('devicePixelRatio')},
        'navigator_language':value.get('navigatorLanguage') if value else None,
        'navigator_languages':value.get('navigatorLanguages',[]) if value else [],'timezone':value.get('timezone') if value else None,
        'fixture_gets':count,'fixture_ready':visible,'cleanup_verified':cleanup.get('verified') is True,
        'github_run_id':int(original_run_id) if original_run_id.isdecimal() else None,'github_job':os.environ.get('GITHUB_JOB'),
        'source_commit':SOURCE,'source_tree':TREE,'native_attempts':bindings.get('start_task_calls',0),
        'failure':failure,'external_provider_calls':0,'paid_calls':0,'scored_t19_pairs':0}


def main():
    parser=argparse.ArgumentParser()
    for key in ('candidate','build-proof','chrome','fixture','evidence'):parser.add_argument('--'+key,type=Path,required=True)
    args=parser.parse_args()
    assert all(getattr(args,key).is_absolute() for key in ('candidate','build_proof','chrome','fixture','evidence'))
    assert not args.evidence.exists() and not args.evidence.is_symlink()
    evidence=args.evidence.parent.resolve(strict=True)/args.evidence.name;evidence.mkdir(mode=0o700)
    save(evidence,'db_started.json',{'status':'STARTED_ORIGINAL_DB_REALM_PENDING','source_commit':SOURCE,'source_tree':TREE,
         'native_attempts_planned':1,'github_run_id':os.environ.get('GITHUB_RUN_ID'),'github_job':os.environ.get('GITHUB_JOB')})
    scratch=None;owner=None;owner_sha=None;identity=None;bootstrap=None;installed=None;install_attempted=False
    registration=None;project=None;environment=None;server=None;worker=None;watcher=None;process=None;stderr=None;mcp=None;run_id=None
    stop=threading.Event();observer_done=threading.Event()
    observer={'status':'NOT_OBSERVED','snapshots':[],'processes':[]}
    observed={'gets':[],'provider_http':[],'provider_errors':[],'other_posts':[]};lock=threading.Lock()
    bindings={};snapshots=[];artifacts=[];native=None;failure=None;cleanup={'verified':False};fixture_url=None

    def first_error(error,stage):
        nonlocal failure
        if failure is None:
            failure={'type':type(error).__name__,'message':str(error),'stage':stage,'monotonic_ns':time.monotonic_ns()}
            save(evidence,'db_original_error_before_cleanup.json',failure)

    def cancel_and_settle():
        if mcp is None or run_id is None:return
        canceled=mcp.tool('cancel_task',{'run_id':run_id});canceled_rows=[canceled]
        due=time.monotonic()+18
        while canceled['result']['terminal'] in ('queued','running','awaiting_human_admission'):
            assert time.monotonic()<due,'owned_cancel_cleanup_timeout'
            time.sleep(0.05);canceled=mcp.tool('get_task',{'run_id':run_id},max(0.001,due-time.monotonic()));canceled_rows.append(canceled)
        save(evidence,'db_scoped_cancel_cleanup.json',canceled_rows)

    try:
        save(evidence,'db_host.json',host_facts())
        proof,proof_sha,archive=validate_build(args.candidate,args.build_proof)
        raw_proof=args.build_proof.read_bytes();assert sha(raw_proof)==proof_sha
        (evidence/'db_build_proof.json').write_bytes(raw_proof)
        bindings.update(build_proof_sha256=proof_sha,archive_sha256=proof['archive_sha256'])
        chrome=args.chrome.resolve(strict=True);assert chrome.is_file() and os.access(chrome,os.X_OK)
        bindings['chrome_sha256']=file_sha(chrome);assert bindings['chrome_sha256']==CHROME_SHA
        assert args.fixture.is_file() and not args.fixture.is_symlink();page=args.fixture.read_bytes();assert 0<len(page)<=65536
        bindings['fixture_sha256']=sha(page);(evidence/'db_fixture.html').write_bytes(page)
        scratch=Path(tempfile.mkdtemp(prefix='ds.',dir='/tmp')).resolve(strict=True);identity=scratch.stat()
        assert scratch.parent==Path('/tmp').resolve() and len(str(scratch/'t/com.google.Chrome.XXXXXXXX/SingletonSocket').encode())<108
        owner=scratch/'owner.json';owner.write_text(json.dumps({'path':str(scratch),'uid':identity.st_uid,'device':identity.st_dev,'inode':identity.st_ino},sort_keys=True)+'\n')
        owner_sha=file_sha(owner);save(evidence,'db_ownership.json',{'path':str(scratch),'uid':identity.st_uid,'device':identity.st_dev,'inode':identity.st_ino,'marker_sha256':owner_sha})
        bootstrap=extract_package(archive,scratch,proof)
        for name in ('project','home','state','cache','config','t'):(scratch/name).mkdir(mode=0o700)
        project=scratch/'project';(project/'.codex').mkdir();registration=project/'.codex/config.toml'
        registration.write_text('project_doc_max_bytes = 65536\n')
        environment={key:os.environ[key] for key in ('PATH','LANG','TERM') if key in os.environ}
        environment.update(HOME=str(scratch/'home'),CODEX_HOME=str(scratch/'state'),TMPDIR=str(scratch/'t'),XDG_CONFIG_HOME=str(scratch/'config'),
            XDG_STATE_HOME=str(scratch/'state'),XDG_CACHE_HOME=str(scratch/'cache'),TZ='UTC',DECISION_BROWSER_CONFIG_FILE=str(scratch/'no-provider-profile.json'))
        install_attempted=True
        result=command([bootstrap,'install','codex','--project',project,'--admission','task_scope','--json'],project,environment)
        save(evidence,'db_install.json',result);assert result['exit_code']==0
        config=tomllib.loads(registration.read_text());record=config['mcp_servers']['decision_browser'];installed=Path(record['command']).resolve(strict=True)
        assert installed.is_relative_to(scratch) and file_sha(installed)==proof['binary_sha256']
        assert record['args']==['serve','--admission','task_scope'] and config['project_doc_max_bytes']==65536
        bindings['binary_sha256']=file_sha(installed)
        save(evidence,'db_registration.json',{'registration':record,'installed_binary_sha256':bindings['binary_sha256'],'from_project_installer':True})

        class Handler(BaseHTTPRequestHandler):
            def log_message(self,*_):pass
            def setup(self):super().setup();self.connection.settimeout(3)
            def reply(self,status,body,kind):
                self.send_response(status);self.send_header('Content-Type',kind);self.send_header('Content-Length',str(len(body)));self.end_headers()
                try:self.wfile.write(body)
                except (BrokenPipeError,ConnectionResetError):pass
            def do_GET(self):
                with lock:observed['gets'].append({'path':self.path,'monotonic_ns':time.monotonic_ns()})
                self.reply(200 if self.path=='/toy/' else 404,page if self.path=='/toy/' else b'','text/html; charset=utf-8')
            def do_POST(self):
                if self.path!='/v1/systemone':
                    with lock:observed['other_posts'].append({'path':self.path,'monotonic_ns':time.monotonic_ns()})
                    self.reply(405,b'','text/plain');return
                try:
                    assert self.client_address[0]=='127.0.0.1' and self.headers.get('Authorization') is None
                    size=int(self.headers['Content-Length']);assert 0<size<=131072
                    raw=self.rfile.read(size);assert len(raw)==size;payload=json.loads(raw)
                    answer=done_response(payload,fixture_url)
                    with lock:
                        assert len(observed['provider_http'])<12 and sum(row['bytes'] for row in observed['provider_http'])+size<=131072
                        ordinal=len(observed['provider_http'])+1
                        observed['provider_http'].append({'ordinal':ordinal,'bytes':size,'sha256':sha(raw),'operation':'DONE','monotonic_ns':time.monotonic_ns()})
                        (evidence/('db_provider_request_'+str(ordinal)+'.json')).write_bytes(raw)
                    observer_done.wait(timeout=4)
                    self.reply(200,json.dumps(answer).encode(),'application/json')
                except Exception as error:
                    with lock:observed['provider_errors'].append({'type':type(error).__name__,'message':str(error)})
                    self.reply(422,b'{"error":"owned_local_provider_failed"}','application/json')

        server=ThreadingHTTPServer(('127.0.0.1',0),Handler);server.daemon_threads=False;server.block_on_close=True
        worker=threading.Thread(target=server.serve_forever);worker.start()
        fixture_url=f'http://127.0.0.1:{server.server_port}/toy/';bindings['fixture_url']=fixture_url
        environment.update(DECISION_BROWSER_PROVIDER='local',DECISION_BROWSER_MODEL=MODEL,DECISION_BROWSER_ENDPOINT=f'http://127.0.0.1:{server.server_port}/v1/systemone',DECISION_BROWSER_CHROME=str(chrome))
        save(evidence,'db_inputs.json',dict(bindings,source_commit=SOURCE,source_tree=TREE,chrome=str(chrome),archive_filename=archive.name,environment_keys=sorted(environment)))
        request={'goal':GOAL,'start_url':fixture_url,'mode':'isolated','values':{},'checks':[{'kind':'text','target':'#status','expected':'Ready'},
                 {'kind':'route','target':'','expected':fixture_url}],'limits':LIMITS,'privacy':{'send_images':False},'visual':False}
        save(evidence,'db_request.json',request)
        watcher=threading.Thread(target=watch,args=(scratch,chrome,fixture_url,stop,observer_done,observer));watcher.start()
        stderr=(evidence/'db_mcp.stderr').open('x')
        process=subprocess.Popen([str(installed),*record['args']],cwd=project,env=environment,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=stderr,text=True,start_new_session=True)
        mcp=Mcp(process)
        hello=mcp.call('initialize',{'protocolVersion':'2025-11-25','capabilities':{},'clientInfo':{'name':'owned-shared-macos-db','version':'1'}})
        save(evidence,'db_initialize.json',hello);assert hello['serverInfo']=={'name':'decision-browser','version':'0.4.0'}
        mcp.send(method='notifications/initialized');save(evidence,'db_tools.json',mcp.call('tools/list',{}))
        capabilities=mcp.tool('capabilities',{});save(evidence,'db_capabilities.json',capabilities)
        assert capabilities['provider']=='local' and capabilities['provider_ready'] is True and capabilities['api_key_present'] is False
        assert capabilities['admission_mode']=='task_scope'
        current=mcp.tool('start_task',{'request':request});snapshots.append(current);run_id=current['result']['run_id']
        due=time.monotonic()+88
        while True:
            assert current['result']['run_id']==run_id and current.get('pending_proposal') is None, 'unexpected_admission_not_answered'
            terminal=current['result']['terminal'] not in ('queued','running','awaiting_human_admission')
            if terminal and 'total' in current['result']['timings']:break
            assert time.monotonic()<due,'original_native_ready_task_timeout'
            time.sleep(0.05);current=mcp.tool('get_task',{'run_id':run_id});snapshots.append(current)
        assert current['result']['terminal']==current['result']['functional']=='verified',current
        assert current['result']['usage']['steps']==0 and current['result']['usage']['calls']<=12 and current['result']['usage']['input_bytes']<=131072
        identifier,=current['result']['artifact_ids']
        envelope=mcp.tool('read_artifact',{'run_id':run_id,'artifact_id':identifier,'channel':'structured','offset':0,'limit':65536})
        raw=base64.b64decode(envelope['content'],validate=True)
        assert envelope['eof'] is True and envelope['offset']==0 and envelope['total_bytes']==len(raw)
        assert envelope['sha256']==envelope['chunk_sha256']==sha(raw) and json.loads(raw)=={'checks_passed':2}
        (evidence/'db_artifact_1.bin').write_bytes(raw);save(evidence,'db_artifact_1.json',envelope)
        artifacts.append({'id':identifier,'sha256':sha(raw),'bytes':len(raw)})
        native={'run_id':run_id,'result':current['result'],'artifacts':artifacts,'start_task_calls':mcp.calls.count('start_task'),
                'forms_answered':0,'external_provider_calls':0,'paid_calls':0,'scored_t19_pairs':0}
        observer_done.wait(timeout=3)
        assert observer['status']=='OBSERVED_VISIBLE_READY_ON_OWNED_TARGET','original_native_dom_witness_missing'
        assert observed['provider_errors']==observed['other_posts']==[]
        assert mcp.calls.count('start_task')==1
    except Exception as error:
        first_error(error,'native_db_realm')
        try:cancel_and_settle()
        except Exception as cancel_error:save(evidence,'db_cancel_error.json',{'type':type(cancel_error).__name__,'message':str(cancel_error)})
    finally:
        cleanup_errors=[]
        stop.set()
        if watcher:watcher.join(timeout=6)
        if process:
            try:
                process.stdin.close()
                if process.poll() is None:
                    try:process.wait(timeout=8)
                    except subprocess.TimeoutExpired:
                        os.killpg(process.pid,signal.SIGTERM)
                        try:process.wait(timeout=8)
                        except subprocess.TimeoutExpired:os.killpg(process.pid,signal.SIGKILL);process.wait(timeout=8)
                if mcp:mcp.reader.join(timeout=2)
            except Exception as error:cleanup_errors.append({'type':type(error).__name__,'message':str(error)})
        if stderr:stderr.close()
        if server:
            try:server.shutdown();server.server_close()
            except Exception as error:cleanup_errors.append({'type':type(error).__name__,'message':str(error)})
        if worker:worker.join(timeout=3)
        uninstall=None;registration_ok=False
        if install_attempted and bootstrap and project:
            try:
                uninstall=command([bootstrap,'uninstall','codex','--project',project,'--json'],project,environment)
                save(evidence,'db_uninstall.json',uninstall)
                remaining_config=tomllib.loads(registration.read_text())
                registration_ok=(uninstall['exit_code']==0 and 'decision_browser' not in remaining_config.get('mcp_servers',{}) and remaining_config.get('project_doc_max_bytes')==65536)
            except Exception as error:cleanup_errors.append({'type':type(error).__name__,'message':str(error)})
        profiles=list((scratch/'t').glob('decision-browser-rust-cdp-*')) if scratch else []
        remaining=[]
        try:
            if scratch:
                listing=subprocess.check_output(['ps','-ax','-o','pid=','-o','command='],text=True,timeout=5)
                for row in listing.splitlines():
                    if str(scratch) in row:
                        pid,command_line=row.strip().split(None,1)
                        remaining.append({'pid':int(pid),'command':command_line})
        except Exception as error:cleanup_errors.append({'type':type(error).__name__,'message':str(error)})
        removed=False
        if scratch and not remaining and not cleanup_errors:
            try:
                current=scratch.stat();assert not scratch.is_symlink()
                assert (current.st_uid,current.st_dev,current.st_ino)==(identity.st_uid,identity.st_dev,identity.st_ino) and file_sha(owner)==owner_sha
                shutil.rmtree(scratch);removed=not scratch.exists()
            except Exception as error:cleanup_errors.append({'type':type(error).__name__,'message':str(error)})
        cleanup={'verified':bool(process and process.returncode==0 and registration_ok and not profiles and not remaining and removed and not cleanup_errors
                   and (watcher is None or not watcher.is_alive()) and (worker is None or not worker.is_alive())),
                 'mcp_exit_code':process.returncode if process else None,'registration_uninstalled':registration_ok,
                 'profiles_remaining_before_harness_removal':list(map(str,profiles)),'owned_browser_processes_remaining':remaining,
                 'scratch_removed':removed,'observer_thread_stopped':watcher is None or not watcher.is_alive(),
                 'listener_thread_stopped':worker is None or not worker.is_alive(),'errors':cleanup_errors,'user_registries_accessed':False}
        if native is not None and not cleanup['verified'] and failure is None:first_error(RuntimeError('owned_cleanup_unverified'),'cleanup')
        save(evidence,'db_cleanup.json',cleanup);save(evidence,'db_observer.json',observer)
        save(evidence,'db_fixture_observations.json',observed);save(evidence,'db_snapshots.json',snapshots)
        save(evidence,'db_mcp_messages.json',mcp.messages if mcp else [])
        bindings['start_task_calls']=mcp.calls.count('start_task') if mcp else 0
        save(evidence,'db_result.json',{'native':native,'failure':failure,'bindings':bindings})
        realm=realm_from(native,observer,cleanup,bindings,observed['gets'],failure)
        save(evidence,'realm.json',realm)
    print(json.dumps(realm,sort_keys=True),flush=True)
    return 0 if realm['status']=='PASS_NATIVE_REALM' else 1


if __name__=='__main__':raise SystemExit(main())
