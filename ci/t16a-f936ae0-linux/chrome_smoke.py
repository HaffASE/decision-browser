"""Check packet-owned Chrome on one loopback document using normal native CDP launch."""
import argparse
import hashlib
import http.server
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import threading
import time
from urllib.request import build_opener, ProxyHandler

def main():
    os.umask(0o077)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--chrome",required=True,type=Path)
    parser.add_argument("--output",required=True,type=Path)
    args=parser.parse_args()
    CHROME=args.chrome.resolve(strict=True)
    EXPECTED=hashlib.sha256(CHROME.read_bytes()).hexdigest()
    ROOT=args.output.resolve()
    assert not ROOT.exists()
    ROOT.mkdir(mode=0o700)

    events=[]
    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            events.append({"method":"GET","path":self.path})
            body=b"<!doctype html><title>T16a local runtime</title><p id='proof'>Owned Chrome ready</p>"
            self.send_response(200)
            self.send_header("Content-Type","text/html")
            self.send_header("Content-Length",str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        def log_message(self,*args):
            pass
    server=http.server.ThreadingHTTPServer(("127.0.0.1",0),Handler)
    worker=threading.Thread(target=server.serve_forever,daemon=True)
    worker.start()
    path=Path(tempfile.mkdtemp(prefix="db-t16a-chrome-",dir="/tmp"))
    profile=path/"profile"
    child=None
    try:
        url=f"http://127.0.0.1:{server.server_port}/owned-runtime"
        env={"PATH":"/usr/bin:/bin:/usr/sbin:/sbin","HOME":str(path),"TMPDIR":str(path),"LANG":"en_US.UTF-8"}
        with (ROOT/"chrome-loopback.stdout").open("w") as out,(ROOT/"chrome-loopback.stderr").open("w") as err:
            child=subprocess.Popen([str(CHROME),"--headless=new","--remote-debugging-port=0",
                 "--remote-debugging-address=127.0.0.1","--user-data-dir="+str(profile),"--no-first-run",
                 "--no-default-browser-check","--disable-background-networking","--disable-component-update",
                 "--disable-sync","--metrics-recording-only","--window-size=900,700",url],
                 env=env,cwd=path,stdout=out,stderr=err,start_new_session=True)
            deadline=time.monotonic()+12
            while time.monotonic()<deadline and not (profile/"DevToolsActivePort").is_file():
                assert child.poll() is None
                time.sleep(.1)
            assert (profile/"DevToolsActivePort").is_file(),"No owned debugging endpoint"
            port=(profile/"DevToolsActivePort").read_text().splitlines()[0]
            opener=build_opener(ProxyHandler({}))
            pages=[]
            while time.monotonic()<deadline:
                with opener.open("http://127.0.0.1:"+port+"/json/list",timeout=2) as response:
                    pages=json.load(response)
                if any(p.get("url")==url and p.get("title")=="T16a local runtime" for p in pages):
                    break
                time.sleep(.1)
            assert any(p.get("url")==url and p.get("title")=="T16a local runtime" for p in pages),pages
            assert events and events[0]=={"method":"GET","path":"/owned-runtime"}
            assert os.getpgid(child.pid)==child.pid
            child.terminate()
            child.wait(timeout=5)
        remaining=[]
        for _ in range(50):
            ps=subprocess.run(["/bin/ps","-ax","-ww","-o","pid=","-o","command="],
                              capture_output=True,text=True,check=True,timeout=5).stdout
            remaining=[line.split()[0] for line in ps.splitlines() if str(path) in line]
            if not remaining:
                break
            time.sleep(.1)
        assert not remaining,remaining
        version=subprocess.check_output([str(CHROME),"--version"],env=env,text=True).strip()
        result={"status":"PASS_OWNED_CHROME_LOCAL_DOCUMENT","version":version,"binary_sha256":EXPECTED,
                "source":"runner Chrome executable, hash and native version retained",
                "requested_document":"owned loopback static page","observed_requests":events,"exit_code":child.returncode,
                "observed_title":"T16a local runtime","cdp_endpoint":"owned loopback ephemeral port",
                "shutdown_method":"SIGTERM_to_owned_parent_only","shutdown_deadline_seconds":5,
                "remaining_owned_profile_processes":remaining,"external_pages_requested":0,
                "product_tasks":0,"forms":0,"paid_calls":0,"temporary_profile_removed":True,
                "limits":["This proves a native headless local document only, not human Codex acceptance.",
                          "The terminal and human form path await the separate T16a session."]}
    finally:
        if child and child.poll() is None:
            assert os.getpgid(child.pid)==child.pid
            child.terminate()
            try:
                child.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(child.pid,signal.SIGKILL)
                child.wait(timeout=5)
        server.shutdown()
        server.server_close()
        worker.join(timeout=5)
        shutil.rmtree(path)
    (ROOT/"chrome-loopback-verification.json").write_text(json.dumps(result,indent=2)+"\n")
    print(json.dumps(result,indent=2))


if __name__=="__main__":
    main()
