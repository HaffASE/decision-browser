"""Compact owned loopback documents and exact offered synthetic DB choices."""
import copy
from http.server import BaseHTTPRequestHandler,ThreadingHTTPServer
import json
from pathlib import Path
import re
import threading
import time
from urllib.parse import urlsplit

from db_support import expected_target,limits_for,sha
from responses import offered_response


class OwnedCase:
    def __init__(self,kind,evidence):
        self.kind=kind;self.target=expected_target(kind);self.limits=limits_for(kind)
        self.evidence=Path(evidence);self.lock=threading.Lock()
        self.gets=[];self.other_gets=[];self.posts=[];self.provider_http=[];self.errors=[]
        self.model='t19-owned-installed-step';self.started=None
        self.cleanup={'listener_closed':False,'handlers_joined':False}

    def page(self,number):
        final=number==self.target
        marker=f'Arrived at checkpoint {number}' if final else f'Checkpoint {number}'
        if final:links=''
        else:
            forward=f'<a href="/page/{number+1}">Continue to checkpoint {number+1}</a>'
            previous=f'<a href="/page/{max(0,number-1)}">Previous checkpoint {max(0,number-1)}</a>'
            links=' '.join((forward,previous) if number%2==0 else (previous,forward))
        return (f'<!doctype html><html lang="en"><meta charset="utf-8"><title>Owned installed step</title>'
                f'<h1 id="status">{marker}</h1>{links}</html>').encode()

    def start(self):
        assert self.started is None
        self.started=time.monotonic();return self.started

    def record_provider(self,raw):
        """Caller holds lock; every complete incoming body is recorded, never forwarded."""
        ordinal=len(self.provider_http)+1
        before=sum(row['request_bytes'] for row in self.provider_http)
        row={'ordinal':ordinal,'request_bytes':len(raw),'request_sha256':sha(raw),'received_monotonic_ns':time.monotonic_ns(),
             'http_status':None,'reply_released':False}
        self.provider_http.append(row)
        (self.evidence/f'provider-request-{ordinal}.json').write_bytes(raw)
        if self.started is None or time.monotonic()-self.started>=75 or ordinal>self.limits['max_provider_calls'] or before+len(raw)>131072:
            row['diagnostic_refusal']='local_fixture_envelope';return row,409,{'error':'owned diagnostic envelope exhausted'}
        try:
            payload=json.loads(raw)
            assert payload['model']==self.model and payload['state']['goal']==self.goal
            page=payload['state']['page']['page'];address=urlsplit(page['url'])
            assert address.scheme=='http' and address.netloc==urlsplit(self.base_url).netloc
            match=re.fullmatch('/page/([0-9]+)',address.path);assert match
            checkpoint=int(match[1]);assert 0<=checkpoint<=self.target
            reply=offered_response('db',payload,self.target)
            selected=[answer['choice'] for answer in reply['answers'].values()]
            assert len(selected)==1
            question,=payload['questions'].values();label=question['criteria'][selected[0]]
            row.update(page=checkpoint,selected_label=label,response_model=reply['model'])
            return row,200,reply
        except Exception as error:
            self.errors.append({'type':type(error).__name__,'message':str(error)})
            return row,422,{'error':'invalid owned synthetic request'}

    def snapshot(self):
        with self.lock:return {'kind':self.kind,'start_url':self.start_url,'target_url':self.target_url,
            'started_at':self.started,'fixture_gets':copy.deepcopy(self.gets),'other_gets':list(self.other_gets),
            'fixture_posts':copy.deepcopy(self.posts),'provider_http':copy.deepcopy(self.provider_http),
            'errors':copy.deepcopy(self.errors),'cleanup':dict(self.cleanup),'external_provider_calls':0,'paid_calls':0}

    def __enter__(self):
        owner=self
        class Server(ThreadingHTTPServer):daemon_threads=False;block_on_close=True
        class Handler(BaseHTTPRequestHandler):
            def log_message(self,*_):pass
            def reply(self,status,raw,kind):
                self.send_response(status);self.send_header('Content-Type',kind)
                self.send_header('Cache-Control','no-store');self.send_header('Content-Length',str(len(raw)));self.end_headers()
                try:self.wfile.write(raw);self.wfile.flush();return True
                except (BrokenPipeError,ConnectionResetError):return False
            def do_GET(self):
                match=re.fullmatch('/page/([0-9]+)',self.path)
                if not match:
                    with owner.lock:owner.other_gets.append(self.path)
                    self.reply(404,b'','text/plain');return
                number=int(match[1]);valid=0<=number<=owner.target
                raw=owner.page(number) if valid else b'Not found'
                with owner.lock:
                    row={'ordinal':len(owner.gets)+1,'path':self.path,'page':number,'status':200 if valid else 404,
                         'started_monotonic_ns':time.monotonic_ns(),'completed':False,'body_sha256':sha(raw),'body_bytes':len(raw)}
                    owner.gets.append(row)
                completed=self.reply(row['status'],raw,'text/html; charset=utf-8')
                with owner.lock:row.update(completed=completed,finished_monotonic_ns=time.monotonic_ns())
            def do_POST(self):
                if self.path!='/v1/systemone':
                    with owner.lock:owner.posts.append({'path':self.path,'monotonic_ns':time.monotonic_ns()})
                    self.reply(405,b'','text/plain');return
                size=int(self.headers.get('Content-Length','-1'))
                if not 0<size<=131072 or self.headers.get('Authorization') is not None or self.headers.get('Transfer-Encoding'):
                    with owner.lock:owner.errors.append({'message':'unexpected local request framing or authorization'})
                    self.reply(400,b'','text/plain');return
                self.connection.settimeout(5);raw=self.rfile.read(size)
                with owner.lock:
                    assert len(raw)==size
                    row,status,payload=owner.record_provider(raw)
                    response=json.dumps(payload,ensure_ascii=False,separators=(',',':')).encode()
                    row.update(http_status=status,response_bytes=len(response),response_sha256=sha(response))
                    (owner.evidence/f'provider-response-{row["ordinal"]}.json').write_bytes(response)
                released=self.reply(status,response,'application/json')
                with owner.lock:row.update(reply_released=released,finished_monotonic_ns=time.monotonic_ns())
        self.server=Server(('127.0.0.1',0),Handler)
        self.base_url=f'http://127.0.0.1:{self.server.server_port}';self.start_url=self.base_url+'/page/0'
        self.target_url=self.base_url+f'/page/{self.target}';self.provider_url=self.base_url+'/v1/systemone'
        self.goal=f'Follow Continue to checkpoint {self.target} and read Arrived at checkpoint {self.target}.'
        self.worker=threading.Thread(target=self.server.serve_forever,name='owned-installed-step-listener');self.worker.start()
        return self

    def __exit__(self,*_):
        self.server.shutdown();self.server.server_close();self.worker.join(timeout=5)
        self.cleanup={'listener_closed':self.server.fileno()==-1,'handlers_joined':not self.worker.is_alive()}
        with (self.evidence/'independent-case.json').open('x') as output:json.dump(self.snapshot(),output,indent=2);output.write('\n')
        if self.worker.is_alive():raise RuntimeError('owned fixture listener did not stop')
