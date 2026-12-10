"""Exact previously prepared scoped Linux DB process/CDP observer."""
from http.client import HTTPConnection
import json
from pathlib import Path
import time
from urllib.parse import urlsplit
from websockets.sync.client import connect
from validate import sha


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
                        if renderer.get('status')=='Arrived': result['renderer']=renderer
            except Exception as error: last_error=type(error).__name__+': '+str(error)
        stop.wait(0.002)
    digests={row['executable']:None for row in processes.values()}
    for executable in digests: digests[executable]=sha(Path(executable).read_bytes())
    for row in processes.values(): row['executable_sha256']=digests[row['executable']]
    result['processes']=list(processes.values())
    result['renderer_limit']=None if result['renderer'] is not None else 'Owned browser closed before an Arrived renderer could be read over ordinary CDP.'
    result['cdp_limit']=None if result['cdp_version'] is not None else 'No ordinary CDP version observed before owned cleanup.'
    result['last_observer_error']=last_error
