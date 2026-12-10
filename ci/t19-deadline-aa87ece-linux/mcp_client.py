"""The previously native-verified newline MCP client, unchanged."""
import json
from queue import Empty, Queue
import threading
import time


class Mcp:
    def __init__(self, process):
        self.process = process
        self.received = []
        self.queue = Queue()
        self.count = 0
        self.methods = []
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        try:
            for line in self.process.stdout:
                value = json.loads(line)
                self.received.append(value)
                self.queue.put(value)
        finally:
            self.queue.put(None)

    def send(self, **message):
        self.process.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
        self.process.stdin.flush()

    def call(self, method, params, timeout):
        self.count += 1
        self.methods.append(method if method != "tools/call" else params["name"])
        identity = self.count
        self.send(id=identity, method=method, params=params)
        deadline = time.monotonic() + timeout
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(f"original {self.methods[-1]} observation timeout {timeout}s")
            try:
                response = self.queue.get(timeout=remaining)
            except Empty:
                raise TimeoutError(f"original {self.methods[-1]} observation timeout {timeout}s") from None
            if response is None:
                raise EOFError("original owned MCP closed")
            assert not ("method" in response and "id" in response), "unexpected_server_request"
            if response.get("id") == identity:
                assert "error" not in response, response
                return response["result"]

    def tool(self, name, args, timeout):
        result = self.call("tools/call", {"name": name, "arguments": args}, timeout)
        assert result.get("isError") is not True, result
        return result.get("structuredContent") or json.loads(result["content"][0]["text"])
