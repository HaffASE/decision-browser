"""Passive CDP witness limited to a fresh profile and exact MCP descendants."""
from http.client import HTTPConnection
import json
from pathlib import Path
import shlex
import subprocess
import time
from urllib.parse import urlsplit

from db_support import CHROME_SHA,CHROME_VERSION,file_sha


def process_table():
    raw=subprocess.check_output(['ps','-ax','-ww','-o','pid=','-o','ppid=','-o','command='],text=True,timeout=5)
    return parse_process_table(raw)


def parse_process_table(raw):
    rows=[]
    for line in raw.splitlines():
        parts=line.strip().split(None,2)
        if len(parts)==3 and parts[0].isdigit() and parts[1].isdigit():
            rows.append({'pid':int(parts[0]),'ppid':int(parts[1]),'command':parts[2]})
    return rows


def exact_browser_rows(rows,parent,profile,chrome):
    descendants=set();pending=[parent]
    while pending:
        current=pending.pop()
        for row in rows:
            if row['ppid']==current and row['pid'] not in descendants and row['pid']!=parent:
                descendants.add(row['pid']);pending.append(row['pid'])
    found=[]
    prefix=str(chrome)+' '
    for row in rows:
        if row['pid'] not in descendants or not row['command'].startswith(prefix):continue
        arguments=[str(chrome),*shlex.split(row['command'][len(prefix):])]
        if '--user-data-dir='+str(profile) not in arguments:continue
        assert '--no-sandbox' not in arguments and '--disable-setuid-sandbox' not in arguments
        # Linux Chrome subprocesses can share the executable and user-data directory.
        if any(argument == '--type' or argument.startswith('--type=') for argument in arguments[1:]):
            continue
        found.append(dict(row,profile=str(profile),executable=str(chrome),arguments=arguments,
                          observed_monotonic=time.monotonic(),ancestor_mcp_pid=parent))
    assert len(found)<=1,'multiple_exact_owned_chrome_processes'
    return found


def read_json(port,path):
    connection=HTTPConnection('127.0.0.1',port,timeout=0.5)
    try:
        connection.request('GET',path);response=connection.getresponse();assert response.status==200
        return json.loads(response.read())
    finally:connection.close()


def apply_renderer(result,value,origin):
    address=urlsplit(value['url'])
    assert (address.scheme,address.hostname,address.port)==origin
    viewport=value['viewport']
    assert type(viewport['innerWidth']) is int and 0<viewport['innerWidth']<=16384
    assert type(viewport['innerHeight']) is int and 0<viewport['innerHeight']<=16384
    assert type(viewport['devicePixelRatio']) in (int,float) and 0<viewport['devicePixelRatio']<=16
    assert value['readyState'] in ('interactive','complete')
    for name in ('navigatorLanguage','timezone','intlLocale'):
        assert isinstance(value[name],str) and 0<len(value[name])<=128
    assert isinstance(value['navigatorLanguages'],list) and value['navigatorLanguages']
    assert all(isinstance(item,str) and 0<len(item)<=128 for item in value['navigatorLanguages'])
    result.update(renderer=value,target_url=value['url'],
        viewport={'inner_width':viewport['innerWidth'],'inner_height':viewport['innerHeight'],
                  'device_pixel_ratio':viewport['devicePixelRatio']},
        timezone=value['timezone'],navigator_language=value['navigatorLanguage'],
        navigator_languages=value['navigatorLanguages'],locale=value['intlLocale'],renderer_limit=None)


def observe(runtime,chrome,parent,stop,result):
    from websockets.sync.client import connect
    expected=urlsplit(result['expected_url']);origin=(expected.scheme,expected.hostname,expected.port)
    seen={};last_error=None
    while not stop.is_set():
        for profile in (runtime/'t').glob('decision-browser-rust-cdp-*'):
            try:
                assert profile.is_dir() and not profile.is_symlink() and profile.resolve().is_relative_to(runtime/'t')
                owned=exact_browser_rows(process_table(),parent,profile,chrome)
                if len(owned)!=1:continue
                for row in owned:seen[row['pid']]=row
                result.update(profile=str(profile),processes=list(seen.values()))
                port=int((profile/'DevToolsActivePort').read_text().splitlines()[0]);assert 0<port<65536
                browser=read_json(port,'/json/version');assert browser['Browser']=='Chrome/'+CHROME_VERSION
                result['cdp_version']=browser
                for target in read_json(port,'/json/list'):
                    address=urlsplit(target.get('url',''))
                    if target.get('type')!='page' or (address.scheme,address.hostname,address.port)!=origin:continue
                    endpoint=target['webSocketDebuggerUrl'];address=urlsplit(endpoint)
                    assert (address.scheme,address.hostname,address.port)==('ws','127.0.0.1',port)
                    with connect(endpoint,open_timeout=0.5,close_timeout=0.1,proxy=None) as socket:
                        expression="({url:location.href,title:document.title,status:document.querySelector('#status')?.textContent,readyState:document.readyState,navigatorLanguage:navigator.language,navigatorLanguages:Array.from(navigator.languages),timezone:Intl.DateTimeFormat().resolvedOptions().timeZone,intlLocale:Intl.DateTimeFormat().resolvedOptions().locale,viewport:{innerWidth,innerHeight,devicePixelRatio}})"
                        socket.send(json.dumps({'id':1,'method':'Runtime.evaluate','params':{'expression':expression,'returnByValue':True}}))
                        while True:
                            reply=json.loads(socket.recv(timeout=0.5))
                            if reply.get('id')==1:break
                        assert 'error' not in reply and 'exceptionDetails' not in reply['result']
                        value=reply['result']['result']['value']
                    apply_renderer(result,value,origin)
            except Exception as error:last_error=type(error).__name__+': '+str(error)
        stop.wait(0.02)
    for row in seen.values():
        row['executable_sha256']=file_sha(Path(row['executable']))
        assert row['executable_sha256']==CHROME_SHA
    result['processes']=list(seen.values())
    if result.get('renderer') is None:result['renderer_limit']='No ordinary owned same-origin renderer observed before cleanup.'
    result['cdp_limit']=None if result.get('cdp_version') else 'No ordinary CDP version observed before cleanup.'
    result['last_observer_error']=last_error
