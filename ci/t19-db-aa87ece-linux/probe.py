"""Exactly one installed task_scope start on an owned inert loopback Ready page."""
import argparse
import base64
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from importlib.metadata import version
import json
import os
from pathlib import Path
from queue import Queue
import signal
import subprocess
import sys
import threading
import time
from urllib.parse import urlsplit

from websockets.sync.client import connect
from validate import BINARY_SHA, CHROME_BINARY_SHA, FIXTURE_SHA, GOAL, LIMITS, sha

MODEL='t19-owned-ready'


def save(root,name,value):
    with (root/name).open('x') as output: json.dump(value,output,indent=2);output.write('\n')


class Mcp:
    def __init__(self,process):
        self.process=process;self.messages=[];self.queue=Queue();self.sequence=0;self.calls=[]
        threading.Thread(target=self.read,daemon=True).start()
    def read(self):
        try:
            for line in self.process.stdout:
                value=json.loads(line);self.messages.append({'direction':'from_server','message':value});self.queue.put(value)
        finally: self.queue.put(None)
    def send(self,**message):
        value={'jsonrpc':'2.0',**message};self.messages.append({'direction':'to_server','message':value})
        self.process.stdin.write(json.dumps(value)+'\n');self.process.stdin.flush()
    def call(self,method,params,timeout=10):
        self.sequence+=1;identity=self.sequence;self.calls.append(method if method!='tools/call' else params['name'])
        self.send(id=identity,method=method,params=params)
        response=self.queue.get(timeout=timeout)
        assert isinstance(response,dict) and 'method' not in response, 'unexpected_server_request_or_eof'
        assert response.get('id')==identity and 'error' not in response,response
        return response['result']
    def tool(self,name,args):
        result=self.call('tools/call',{'name':name,'arguments':args})
        assert not result.get('isError'),result
        return result.get('structuredContent') or json.loads(result['content'][0]['text'])


def read_json(port,path):
    conn=HTTPConnection('127.0.0.1',port,timeout=0.5)
    try:
        conn.request('GET',path);response=conn.getresponse();assert response.status==200
        return json.loads(response.read())
    finally: conn.close()


def cdp(socket,method,params):
    socket.send(json.dumps({'id':1,'method':method,'params':params}))
    while True:
        value=json.loads(socket.recv(timeout=0.5))
        if value.get('id')==1:
            assert 'error' not in value,value
            return value['result']


def owned_descendants(parent):
    pending=[parent];found=set()
    while pending:
        current=pending.pop()
        for task in (Path('/proc')/str(current)/'task').glob('*'):
            try: children=[int(value) for value in (task/'children').read_text().split()]
            except (FileNotFoundError,ProcessLookupError,PermissionError): continue
            for child in children:
                if child not in found: found.add(child);pending.append(child)
    return found


def observe(runtime,chrome,parent,stop,result):
    """Read only this fresh TMPDIR's profiles and their matching Linux processes."""
    processes={};versions=set();last_error=None
    while not stop.is_set():
        for profile in (runtime/'t').glob('decision-browser-rust-cdp-*'):
            if not profile.is_dir(): continue
            for pid in owned_descendants(parent):
                proc=Path('/proc')/str(pid)
                if pid in processes: continue
                try:
                    args=(proc/'cmdline').read_bytes().split(b'\0')
                    if ('--user-data-dir='+str(profile)).encode() not in args: continue
                    executable=(proc/'exe').resolve(strict=True)
                    assert executable==chrome, 'unexpected_owned_browser_executable'
                    processes[int(proc.name)]={'pid':int(proc.name),'profile':str(profile),'executable':str(executable),
                        'arguments':[arg.decode() for arg in args if arg], 'observed_monotonic':time.monotonic()}
                except (FileNotFoundError,ProcessLookupError,PermissionError): pass
            try:
                lines=(profile/'DevToolsActivePort').read_text().splitlines();port=int(lines[0])
                if port not in versions:
                    version=read_json(port,'/json/version');result['cdp_version']=version;versions.add(port)
                for target in read_json(port,'/json/list'):
                    if target.get('type')!='page' or target.get('url')!=result['expected_url']: continue
                    url=target['webSocketDebuggerUrl'];parsed=urlsplit(url)
                    assert parsed.scheme=='ws' and parsed.hostname=='127.0.0.1' and parsed.port==port
                    with connect(url,open_timeout=0.5,close_timeout=0.1,proxy=None) as socket:
                        expression="JSON.stringify({url:location.href,title:document.title,status:document.querySelector('#status')?.textContent,viewport:{width:innerWidth,height:innerHeight},locale:navigator.language,languages:Array.from(navigator.languages),timezone:Intl.DateTimeFormat().resolvedOptions().timeZone,dpr:devicePixelRatio})"
                        value=cdp(socket,'Runtime.evaluate',{'expression':expression,'returnByValue':True})
                        renderer=json.loads(value['result']['value'])
                        if renderer.get('status')=='Ready': result['renderer']=renderer
            except Exception as error: last_error=type(error).__name__+': '+str(error)
        stop.wait(0.002)
    digests={row['executable']:None for row in processes.values()}
    for executable in digests: digests[executable]=sha(Path(executable).read_bytes())
    for row in processes.values(): row['executable_sha256']=digests[row['executable']]
    result['processes']=list(processes.values())
    result['renderer_limit']=None if result['renderer'] is not None else 'Owned browser closed before a Ready renderer could be read over ordinary CDP.'
    result['cdp_limit']=None if result['cdp_version'] is not None else 'No ordinary CDP version observed before owned cleanup.'
    result['last_observer_error']=last_error


def ready_response(payload):
    assert payload['model']==MODEL
    answers={}
    for name,question in payload['questions'].items():
        if question['type']=='noul': answers[name]={'noul':0.0};continue
        assert question['type']=='choice'
        choices=question['criteria']
        if name=='operation': chosen='DONE'
        else:
            candidates=[key for key,label in choices.items() if 'done' in str(label).lower() or 'goal is achieved' in str(label).lower()]
            assert len(candidates)==1,choices
            chosen,=candidates
        assert chosen in choices
        answers[name]={'choice':chosen,'confidence':1.0,'probabilities':{key:float(key==chosen) for key in choices}}
    return {'model':MODEL,'answers':answers,'usage':{'input_tokens':1,'output_tokens':1}}


def main():
    parser=argparse.ArgumentParser();parser.add_argument('--runtime',type=Path,required=True)
    parser.add_argument('--evidence',type=Path,required=True);parser.add_argument('--binary',type=Path,required=True);args=parser.parse_args()
    runtime=args.runtime.resolve(strict=True);evidence=args.evidence.resolve(strict=True);binary=args.binary.resolve(strict=True)
    assert version('websockets')=='15.0.1'
    assert sha(binary.read_bytes())==BINARY_SHA
    chrome=Path(json.loads((evidence/'chrome-input.json').read_bytes())['extracted']['binary']).resolve(strict=True)
    page=(Path(__file__).parent/'fixture.html').read_bytes();assert sha(page)==FIXTURE_SHA
    (evidence/'fixture.html').write_bytes(page)
    gets=[];posts=[];provider=[];errors=[];lock=threading.Lock()
    class Handler(BaseHTTPRequestHandler):
        def log_message(self,*_): pass
        def send_bytes(self,status,data,kind):
            self.send_response(status);self.send_header('Content-Type',kind);self.send_header('Content-Length',str(len(data)))
            self.end_headers();self.wfile.write(data)
        def do_GET(self):
            gets.append({'path':self.path,'monotonic':time.monotonic()})
            self.send_bytes(200 if self.path=='/toy/' else 404,page if self.path=='/toy/' else b'','text/html')
        def do_POST(self):
            if self.path!='/v1/systemone': posts.append({'path':self.path});self.send_error(405);return
            try:
                with lock:
                    size=int(self.headers['Content-Length']);assert 0<size<=131072
                    assert len(provider)<12 and sum(row['bytes'] for row in provider)+size<=131072
                    assert self.headers.get('Authorization') is None
                    raw=self.rfile.read(size);assert len(raw)==size
                    payload=json.loads(raw);response=ready_response(payload)
                    provider.append({'bytes':size,'sha256':sha(raw),'response':response})
                    (evidence/('provider-request-'+str(len(provider))+'.json')).write_bytes(raw)
                self.send_bytes(200,json.dumps(response).encode(),'application/json')
            except Exception as error:
                errors.append(type(error).__name__+': '+str(error));self.send_error(422)
    environment={key:os.environ[key] for key in ('PATH','LANG','LC_ALL','HOME','TMPDIR','XDG_CONFIG_HOME','XDG_STATE_HOME','XDG_CACHE_HOME') if key in os.environ}
    observation={'expected_url':None,'processes':[],'cdp_version':None,'renderer':None,'renderer_limit':None}
    original_error=None;process=None;mcp=None;stop=threading.Event();observer=None;result=None
    server=ThreadingHTTPServer(('127.0.0.1',0),Handler)
    worker=threading.Thread(target=server.serve_forever,daemon=True);worker.start()
    try:
        url=f'http://127.0.0.1:{server.server_port}/toy/';observation['expected_url']=url
        environment.update(DECISION_BROWSER_PROVIDER='local',DECISION_BROWSER_MODEL=MODEL,
            DECISION_BROWSER_ENDPOINT=f'http://127.0.0.1:{server.server_port}/v1/systemone',DECISION_BROWSER_CHROME=str(chrome),
            DECISION_BROWSER_CONFIG_FILE=str(runtime/'no-provider-profile.json'))
        stderr=(evidence/'mcp.stderr').open('x')
        process=subprocess.Popen([str(binary),'serve','--admission','task_scope'],env=environment,cwd=runtime,
            stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=stderr,text=True,bufsize=1,start_new_session=True)
        mcp=Mcp(process)
        hello=mcp.call('initialize',{'protocolVersion':'2025-11-25','capabilities':{},'clientInfo':{'name':'owned-db-cft160-ready','version':'1'}})
        mcp.send(method='notifications/initialized');tools=mcp.call('tools/list',{})
        save(evidence,'tools-list.json',tools)
        capabilities=mcp.tool('capabilities',{})
        assert capabilities['provider']=='local' and capabilities['provider_ready'] and capabilities['admission_mode']=='task_scope'
        request={'goal':GOAL,'start_url':url,'mode':'isolated','values':{},'visual':False,'privacy':{'send_images':False},
                 'checks':[{'kind':'text','target':'#status','expected':'Ready'}],'limits':LIMITS}
        save(evidence,'request.json',request)
        observer=threading.Thread(target=observe,args=(runtime,chrome,process.pid,stop,observation),daemon=True);observer.start()
        started=time.monotonic();snapshot=mcp.tool('start_task',{'request':request});run_id=snapshot['result']['run_id']
        snapshots=[snapshot]
        while snapshot['result']['terminal'] in ('queued','running'):
            assert time.monotonic()-started<85
            assert snapshot['result']['run_id']==run_id and snapshot['pending_proposal'] is None
            time.sleep(0.01);snapshot=mcp.tool('get_task',{'run_id':run_id});snapshots.append(snapshot)
        save(evidence,'snapshots.json',snapshots)
        assert snapshot['result']['terminal']==snapshot['result']['functional']=='verified',snapshot
        ident,=snapshot['result']['artifact_ids']
        artifact=mcp.tool('read_artifact',{'run_id':run_id,'artifact_id':ident,'channel':'structured','offset':0,'limit':65536})
        data=base64.b64decode(artifact['content'],validate=True);assert json.loads(data)=={'checks_passed':1}
        (evidence/'artifact.bin').write_bytes(data)
        result={'status':'PASS_ONE_NATIVE_INSTALLED_DB_READ_ONLY_TASK','native_attempts':1,'hello':hello,
                'capabilities':capabilities,'request':request,'run_id':run_id,'snapshot':snapshot,'artifact':artifact,
                'start_task_calls':mcp.calls.count('start_task'),'forms':0,'external_provider_calls':0,'paid_calls':0,
                'scored_t19_trials':0,'elapsed_seconds':time.monotonic()-started}
    except BaseException as error:
        original_error={'type':type(error).__name__,'message':str(error),'monotonic':time.monotonic()}
        save(evidence,'original-error-before-cleanup.json',original_error)
        raise
    finally:
        stop.set()
        if observer: observer.join(timeout=10);assert not observer.is_alive()
        if process:
            process.stdin.close()
            try: process.wait(timeout=8)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid,signal.SIGTERM)
                try: process.wait(timeout=8)
                except subprocess.TimeoutExpired: os.killpg(process.pid,signal.SIGKILL);process.wait(timeout=8)
            stderr.close()
        server.shutdown();server.server_close();worker.join(timeout=3)
        save(evidence,'browser-observation.json',observation)
        save(evidence,'mcp-messages.json',[] if mcp is None else mcp.messages)
        save(evidence,'fixture.json',{'page_sha256':sha(page),'fixture_gets':gets,'fixture_effect_posts':posts,'provider_http':provider,'provider_errors':errors})
        if result:
            result.update(original_error=original_error,fixture_gets=gets,fixture_effect_posts=posts,provider_http=provider,provider_errors=errors)
            save(evidence,'native-result.json',result)


if __name__=='__main__': main()
