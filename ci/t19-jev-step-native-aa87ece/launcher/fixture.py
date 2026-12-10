"""One owned numbered-document listener; no JS, forms or public requests."""
import copy
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import re
import threading
import time

REFERENCE_TEXT = ('This is an owned local diagnostic document. It contains only a numbered page marker '
                  'and an ordinary Continue link. The sequence stays within this temporary loopback '
                  'listener and ends at a Ready complete marker. The visible reference text is the '
                  'same across the paired below-limit controls.')


class OwnedFixture:
    def __init__(self,kind,evidence):
        if kind not in ('stock_below','metered_below','metered_boundary'):
            raise ValueError('unknown fixture kind')
        self.kind=kind
        self.evidence=Path(evidence)
        self.lock=threading.Lock()
        self.events=[]
        self.page_gets={str(number):0 for number in range(8)}
        self.post_requests=0
        self.favicon_gets=[]
        self.other_gets=[]
        self.cleanup={'listener_closed':False,'handlers_joined':False}
        self.observer=None
        self.before_close_calls=0

    def before_close(self,session):
        self.before_close_calls+=1
        if self.before_close_calls!=1 or self.observer is None:
            raise RuntimeError('one configured independent before-close observer required')
        self.observer(session)

    def snapshot(self):
        with self.lock:
            return {'events':copy.deepcopy(self.events),'page_gets':dict(self.page_gets),
                    'post_requests':self.post_requests}

    def document(self,number,status):
        target=7 if self.kind=='metered_boundary' else 2
        unavailable=status==503
        title='503 Service Unavailable' if unavailable else f'Numbered page {number}'
        marker='503 Service Unavailable' if unavailable else 'Ready complete' if number==target else f'Numbered page {number}'
        link=f'<a href="/page/{number+1}">Continue</a>' if number<target else ''
        if self.kind=='metered_boundary' and number<target:
            previous=(f'<a href="/page/{number-1}">Previous checkpoint {number-1}</a>'
                      if number else '<a href="/page/0">Checkpoint 0 overview</a>')
            links=(link,previous) if number%2==0 else (previous,link)
            link='<nav aria-label="Checkpoint navigation">'+' '.join(links)+'</nav>'
        return (f'<!doctype html><html lang="en"><head><meta charset="utf-8"><title>{title}</title></head>'
                f'<body><h1>Numbered page {number}</h1><p id="status">{marker}</p>{link}'
                f'<p>{REFERENCE_TEXT}</p></body></html>').encode()

    def reserve_document(self,number):
        """Thread-safe pure reservation, separated for offline tests."""
        with self.lock:
            self.page_gets[str(number)]+=1
            status=503 if self.kind=='metered_boundary' and self.page_gets[str(number)]==1 else 200
            body=self.document(number,status)
            row={'seq':len(self.events)+1,'method':'GET','path':f'/page/{number}',
                 'page':number,'status':status,'completed':False,'started_monotonic_ns':time.monotonic_ns(),
                 'body_sha256':hashlib.sha256(body).hexdigest(),'body_bytes':len(body),'cache_control':'no-store'}
            self.events.append(row)
            return row,status,body

    def __enter__(self):
        owner=self
        class Server(ThreadingHTTPServer):
            daemon_threads=False
            block_on_close=True
        class Handler(BaseHTTPRequestHandler):
            def log_message(self,*_):pass
            def respond(self,status,body):
                self.send_response(status)
                self.send_header('Content-Type','text/html; charset=utf-8')
                self.send_header('Cache-Control','no-store')
                self.send_header('Content-Length',str(len(body)))
                self.end_headers()
                try:
                    self.wfile.write(body)
                    self.wfile.flush()
                    return True
                except (BrokenPipeError,ConnectionResetError):
                    return False
            def do_GET(self):
                match=re.fullmatch(r'/page/([0-7])',self.path)
                if match:
                    row,status,body=owner.reserve_document(int(match[1]))
                    completed=self.respond(status,body)
                    with owner.lock:
                        row.update(completed=completed,finished_monotonic_ns=time.monotonic_ns())
                    return
                with owner.lock:
                    (owner.favicon_gets if self.path=='/favicon.ico' else owner.other_gets).append(self.path)
                self.respond(404,b'')
            def do_POST(self):
                with owner.lock:owner.post_requests+=1
                self.respond(405,b'')
        self.server=Server(('127.0.0.1',0),Handler)
        self.base_url=f'http://127.0.0.1:{self.server.server_port}'
        self.start_url=self.base_url+'/page/0'
        self.target_url=self.base_url+('/page/7' if self.kind=='metered_boundary' else '/page/2')
        self.worker=threading.Thread(target=self.server.serve_forever,name='owned-step-fixture')
        self.worker.start()
        return self

    def __exit__(self,*_):
        self.server.shutdown()
        self.server.server_close()
        self.worker.join(timeout=5)
        self.cleanup={'listener_closed':self.server.fileno()==-1,'handlers_joined':not self.worker.is_alive()}
        value={'snapshot':self.snapshot(),'favicon_gets':list(self.favicon_gets),'other_gets':list(self.other_gets),
               'before_close_calls':self.before_close_calls,'cleanup':self.cleanup}
        with (self.evidence/'fixture-events.json').open('x') as output:
            json.dump(value,output,indent=2);output.write('\n')
        if self.worker.is_alive():raise RuntimeError('owned fixture listener did not stop')
