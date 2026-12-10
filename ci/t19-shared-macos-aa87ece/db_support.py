"""DB-only input validation and passive read-only owned-profile observation."""
import hashlib
from http.client import HTTPConnection
import json
import math
import os
from pathlib import Path, PurePosixPath
import re
import struct
import subprocess
import tarfile
import time
from urllib.parse import urlsplit

SOURCE='aa87ece2878ded0b08362456d49e79d7a4ffd799'
TREE='7b18e392343d29fada3923189b6623b280e08cb1'
REF='refs/heads/codex/t19-shared-aa87ece-macos-keyless-20261210'
JOB='t19-shared-macos-arm64'
BUNDLE='decision-browser-0.4.0-aarch64-apple-darwin'
ARCHIVE=BUNDLE+'.tar.gz'
CHROME_VERSION='160.0.8195.19'
CHROME_SHA='8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb'
MODEL='t19-owned-shared-ready'
GOAL='Read the Ready status on the owned shared fixture. The status is already Ready.'
LIMITS={'max_steps':24,'max_provider_calls':12,'max_seconds':75,'max_input_bytes':131072}
TITLE='Owned shared fixture'


def sha(data):return hashlib.sha256(data).hexdigest()


def file_sha(path):
    with path.open('rb') as source:return hashlib.file_digest(source,'sha256').hexdigest()


def save(root,name,value):
    with (root/name).open('x') as output:json.dump(value,output,indent=2);output.write('\n')


def validate_build(candidate,proof_path):
    assert candidate.is_absolute() and proof_path.is_absolute()
    assert candidate.is_dir() and not candidate.is_symlink() and proof_path.is_file() and not proof_path.is_symlink()
    raw=proof_path.read_bytes();assert 0<len(raw)<=1024*1024
    proof=json.loads(raw)
    assert proof['status']=='PASS' and proof['source_commit']==SOURCE and proof['source_tree']==TREE
    assert proof['smoke_pass'] is True and proof['archive_filename']==ARCHIVE and proof['bundle_root']==BUNDLE
    assert proof['archive_members']==8 and proof['private_paths_absent'] is True
    for name in ('archive_sha256','binary_sha256'):assert re.fullmatch('[a-f0-9]{64}',proof[name])
    expected={'format':1,'version':'0.4.0','target':'aarch64-apple-darwin','platform':'darwin','arch':'arm64','file':'decision-browser','sha256':proof['binary_sha256']}
    assert proof['bundle_manifest']==expected
    archive=candidate/ARCHIVE
    assert archive.is_file() and not archive.is_symlink() and archive.resolve(strict=True).is_relative_to(candidate.resolve(strict=True))
    assert 0<archive.stat().st_size<=64*1024*1024 and file_sha(archive)==proof['archive_sha256']
    return proof,sha(raw),archive


def extract_package(archive,destination,proof):
    assert destination.is_dir() and not destination.is_symlink() and not (destination/BUNDLE).exists()
    assert archive.is_file() and not archive.is_symlink() and file_sha(archive)==proof['archive_sha256']
    expected={BUNDLE,BUNDLE+'/bin',BUNDLE+'/bin/decision-browser',BUNDLE+'/LICENSE',BUNDLE+'/THIRD_PARTY_NOTICES.md',
              BUNDLE+'/README.md',BUNDLE+'/manifest.json',BUNDLE+'/SHA256SUMS'}
    with tarfile.open(archive,'r:gz') as package:
        members=package.getmembers();assert len(members)==8
        assert {entry.name.rstrip('/') for entry in members}==expected
        assert len({entry.name.rstrip('/') for entry in members})==8
        assert sum(entry.size for entry in members)<=96*1024*1024
        for entry in members:
            relative=PurePosixPath(entry.name)
            assert not relative.is_absolute() and '\\' not in entry.name
            assert all(part not in ('','.','..') for part in entry.name.rstrip('/').split('/'))
            assert entry.isfile() or entry.isdir()
            assert not entry.mode & 0o7000 and 0<=entry.size<=64*1024*1024
        def content(leaf):
            member=package.getmember(BUNDLE+'/'+leaf);assert member.isfile()
            return package.extractfile(member).read()
        assert json.loads(content('manifest.json'))==proof['bundle_manifest']
        binary=content('bin/decision-browser');assert sha(binary)==proof['binary_sha256']
        assert len(binary)>=32 and binary[:4]==b'\xcf\xfa\xed\xfe'
        assert struct.unpack_from('<I',binary,4)[0]==0x0100000c and struct.unpack_from('<I',binary,12)[0]==2
        assert package.getmember(BUNDLE+'/bin/decision-browser').mode & 0o111
        assert content('SHA256SUMS').decode().splitlines()==[proof['binary_sha256']+'  bin/decision-browser']
        package.extractall(destination,filter='data')
    binary=destination/BUNDLE/'bin/decision-browser';assert file_sha(binary)==proof['binary_sha256']
    return binary


def process_rows(profile):
    listing=subprocess.check_output(['ps','-ax','-o','pid=','-o','command='],text=True,timeout=5)
    rows=[]
    for line in listing.splitlines():
        if '--user-data-dir='+str(profile) not in line:continue
        pid,command=line.strip().split(None,1)
        rows.append({'pid':int(pid),'command':command,'command_sha256':sha(command.encode())})
    return rows


def local_json(port,path):
    connection=HTTPConnection('127.0.0.1',port,timeout=2)
    try:
        connection.request('GET',path);response=connection.getresponse();assert response.status==200
        return json.loads(response.read())
    finally:connection.close()


def valid_renderer(value,url):
    assert value['url']==url and value['title']==TITLE and value['status']=='Ready' and value['visible'] is True
    assert value['readyState'] in ('interactive','complete')
    viewport=value['viewport']
    assert type(viewport['innerWidth']) is int and 0<viewport['innerWidth']<=16384
    assert type(viewport['innerHeight']) is int and 0<viewport['innerHeight']<=16384
    assert type(viewport['devicePixelRatio']) in (int,float) and math.isfinite(viewport['devicePixelRatio']) and viewport['devicePixelRatio']>0
    for key in ('navigatorLanguage','timezone','intlLocale'):assert isinstance(value[key],str) and 0<len(value[key])<=128
    assert isinstance(value['navigatorLanguages'],list) and value['navigatorLanguages']
    assert all(isinstance(item,str) and 0<len(item)<=128 for item in value['navigatorLanguages'])
    return value


def watch(scratch,chrome,url,stop,done,observation):
    from websockets.sync.client import connect
    while not stop.is_set():
        profiles=list((scratch/'t').glob('decision-browser-rust-cdp-*'))
        if len(profiles)==1 and (profiles[0]/'DevToolsActivePort').is_file():
            try:
                profile=profiles[0]
                processes=[row for row in process_rows(profile) if row['command'].startswith(str(chrome)+' ')]
                assert len(processes)==1
                observation.update(processes=processes,profile=str(profile))
                assert all('--no-sandbox' not in row['command'] and '--disable-setuid-sandbox' not in row['command'] for row in processes)
                port=int((profile/'DevToolsActivePort').read_text().splitlines()[0])
                version=local_json(port,'/json/version');observation['browser_version_raw']=version
                assert version['Browser']=='Chrome/'+CHROME_VERSION
                matches=[target for target in local_json(port,'/json/list') if target.get('type')=='page' and target.get('url')==url]
                if len(matches)!=1:stop.wait(0.02);continue
                endpoint=matches[0]['webSocketDebuggerUrl'];address=urlsplit(endpoint)
                assert (address.scheme,address.hostname,address.port)==('ws','127.0.0.1',port)
                with connect(endpoint,open_timeout=2,close_timeout=1,proxy=None) as socket:
                    expression="({url:location.href,title:document.title,status:document.querySelector('#status')?.innerText,visible:(()=>{const e=document.querySelector('#status');if(!e)return false;const r=e.getBoundingClientRect();return r.width>0&&r.height>0})(),readyState:document.readyState,navigatorLanguage:navigator.language,navigatorLanguages:Array.from(navigator.languages),timezone:Intl.DateTimeFormat().resolvedOptions().timeZone,intlLocale:Intl.DateTimeFormat().resolvedOptions().locale,viewport:{innerWidth,innerHeight,devicePixelRatio}})"
                    socket.send(json.dumps({'id':1,'method':'Runtime.evaluate','params':{'expression':expression,'returnByValue':True}}))
                    while True:
                        reply=json.loads(socket.recv(timeout=2))
                        if reply.get('id')==1:break
                    assert 'error' not in reply and 'exceptionDetails' not in reply['result']
                    value=reply['result']['result']['value']
                observation['snapshots'].append(value)
                valid_renderer(value,url)
                observation.update(status='OBSERVED_VISIBLE_READY_ON_OWNED_TARGET',chrome_executable_sha256=file_sha(chrome))
                done.set();return
            except Exception as error:observation['last_error']={'type':type(error).__name__,'message':str(error)}
        stop.wait(0.02)


def done_response(payload,url):
    assert payload['model']==MODEL and payload['state']['goal']==GOAL
    page=payload['state']['page']['page']
    assert page['url']==url and 'Ready' in page['text']
    question,=payload['questions'].values();assert set(payload['questions'])=={'action'} and question['type']=='choice'
    criteria=question['criteria'];matches=[key for key,label in criteria.items() if label=='DONE — the requested goal is complete']
    choice,=matches
    return {'model':MODEL,'usage':{'input_tokens':1,'output_tokens':1},'answers':{'action':{'type':'choice','choice':choice,'confidence':1.0,
            'probabilities':{key:float(key==choice) for key in criteria}}}}
