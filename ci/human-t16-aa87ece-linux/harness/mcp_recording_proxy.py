"""Transparent stdio relay for the owned native-form acceptance fixture."""
import json
import pathlib
import subprocess
import sys
import threading
import time

log_path=pathlib.Path(sys.argv[1])
child=subprocess.Popen(sys.argv[2:],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
lock=threading.Lock()
log=log_path.open('a',buffering=1)

def record(direction,line):
    message=json.loads(line)
    with lock:
        log.write(json.dumps({'time':time.time(),'direction':direction,'message':message})+'\n')

def output():
    for line in child.stdout:
        record('from_server',line)
        try:
            sys.stdout.buffer.write(line)
            sys.stdout.buffer.flush()
        except BrokenPipeError:
            break

def errors():
    for line in child.stderr:
        sys.stderr.buffer.write(line)
        sys.stderr.buffer.flush()

threads=[threading.Thread(target=output,daemon=True),threading.Thread(target=errors,daemon=True)]
for thread in threads:thread.start()
try:
    for line in sys.stdin.buffer:
        record('to_server',line)
        child.stdin.write(line)
        child.stdin.flush()
finally:
    child.stdin.close()
    try:child.wait(timeout=10)
    except subprocess.TimeoutExpired:
        child.terminate()
        child.wait(timeout=5)
    for thread in threads:thread.join(timeout=1)
    log.close()
