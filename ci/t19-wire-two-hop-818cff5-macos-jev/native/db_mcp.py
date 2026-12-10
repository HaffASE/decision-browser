"""Observed newline MCP exchange; no host request is answered implicitly."""
import json
from queue import Empty, Queue
import threading
import time


class Mcp:
    def __init__(self, process):
        self.process=process;self.messages=[];self.calls=[];self.sequence=0;self.queue=Queue()
        self.reader=threading.Thread(target=self.read,daemon=True);self.reader.start()

    def read(self):
        try:
            for line in self.process.stdout:
                value=json.loads(line)
                self.messages.append({'direction':'from_server','message':value})
                self.queue.put(value)
        except Exception as error:
            self.queue.put({'read_failure':type(error).__name__+': '+str(error)})
        finally:
            self.queue.put(None)

    def send(self, **message):
        value={'jsonrpc':'2.0',**message}
        self.messages.append({'direction':'to_server','message':value})
        self.process.stdin.write(json.dumps(value)+'\n');self.process.stdin.flush()

    def call(self, method, params, timeout=10):
        self.sequence+=1;identity=self.sequence
        self.calls.append(method if method!='tools/call' else params['name'])
        self.send(id=identity,method=method,params=params)
        due=time.monotonic()+timeout
        while True:
            remaining=due-time.monotonic()
            if remaining<=0:raise TimeoutError('original MCP observation timeout '+method)
            try:value=self.queue.get(timeout=remaining)
            except Empty:raise TimeoutError('original MCP observation timeout '+method) from None
            assert isinstance(value,dict), 'original_mcp_closed'
            assert 'read_failure' not in value,value
            assert not ('method' in value and 'id' in value), 'unexpected_host_request_not_answered'
            if value.get('id')==identity:
                assert 'error' not in value,value
                return value['result']

    def tool(self, name, arguments, timeout=10):
        result=self.call('tools/call',{'name':name,'arguments':arguments},timeout)
        assert not result.get('isError'),result
        return result.get('structuredContent') or json.loads(result['content'][0]['text'])

    @property
    def methods(self):return self.calls

    @property
    def received(self):return [row["message"] for row in self.messages if row["direction"]=="from_server"]
