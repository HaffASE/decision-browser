from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import platform
from queue import Queue
import shutil
import subprocess
import tarfile
import tempfile
import threading
import time
import tomllib


SOURCE = "a9186eacd030a05df1454b109f681ff46ef59059"
ARCHIVE_SHA = "f56e60a028fa9732bba96913ab7612b88fc624afbc0a0de7a061e74328260fc0"
BINARY_SHA = "bd65a904b301a584a85942976fcd839923130e576123dbe204068e21d8f50755"
BUNDLE = "decision-browser-0.4.0-x86_64-unknown-linux-gnu"
HERE = Path(__file__).resolve().parent
REPO = HERE
SERVER = "decision_browser"


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def command(argv, cwd, env=None):
    run = subprocess.run(argv, cwd=cwd, env=env, capture_output=True, text=True, timeout=30)
    if run.returncode:
        raise RuntimeError(f"{Path(argv[0]).name} exited {run.returncode}: {run.stderr[:800]}")
    return run.stdout


class AppServer:
    def __init__(self, executable, project, env):
        self.stderr = tempfile.TemporaryFile(mode="w+t")
        self.proc = subprocess.Popen(
            [executable, "app-server", "--listen", "stdio://"], cwd=project, env=env,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.stderr, text=True,
        )
        self.messages = Queue()
        self.trace = []
        self.request_id = 0
        self.unanswered_server_requests = []
        threading.Thread(target=self.read_stdout, daemon=True).start()

    def read_stdout(self):
        for line in self.proc.stdout:
            self.messages.put(line)
        self.messages.put(None)

    def send(self, method, params, request_id=None):
        message = {"method": method, "params": params}
        if request_id is not None:
            message["id"] = request_id
        self.trace.append(method)
        self.proc.stdin.write(json.dumps(message) + "\n")
        self.proc.stdin.flush()

    def request(self, method, params):
        self.request_id += 1
        self.send(method, params, self.request_id)
        return self.request_id

    def receive(self, timeout):
        line = self.messages.get(timeout=timeout)
        if line is None:
            raise EOFError("App Server closed stdout")
        return json.loads(line)

    def call(self, method, params):
        request_id = self.request(method, params)
        deadline = time.monotonic() + 20
        while (remaining := deadline - time.monotonic()) > 0:
            event = self.receive(remaining)
            if "method" in event:
                if "id" in event:
                    self.unanswered_server_requests.append(event["method"])
                    raise RuntimeError(f"Unexpected server request {event['method']}")
                continue
            if event.get("id") == request_id:
                if "error" in event:
                    error = event["error"]
                    raise RuntimeError(f"{method} returned {error['code']}: {error['message'][:400]}")
                return event["result"]
        raise TimeoutError(f"No App Server response for {method}")

    def close(self):
        self.proc.stdin.close()
        try:
            exit_code = self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=4)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=4)
            exit_code = self.proc.returncode
        self.stderr.close()
        return exit_code


def verify_app_server(codex, project, env, expected, exercise=None):
    app = AppServer(codex, project, env)
    try:
        hello = app.call("initialize", {
            "clientInfo": {"name": "decision_browser_t16_probe", "title": "Decision Browser T16", "version": "1"},
            "capabilities": {"experimentalApi": True},
        })
        assert Path(hello["codexHome"]).resolve() == Path(env["CODEX_HOME"]).resolve()
        app.send("initialized", {})
        thread = app.call("thread/start", {"cwd": str(project), "ephemeral": True})["thread"]
        listing = app.call("mcpServerStatus/list", {
            "threadId": thread["id"], "serverName": SERVER, "detail": "toolsAndAuthOnly",
        })
        rows = [row for row in listing["data"] if row["name"] == SERVER]
        assert len(rows) == 1, [(row["name"], row["runtimeStatus"]) for row in listing["data"]]
        row = rows[0]
        assert row["runtimeStatus"] == "connected", row
        assert row["serverInfo"]["name"] == "decision-browser"
        assert row["serverInfo"]["version"] == "0.4.0"
        tools = {tool["name"]: tool["inputSchema"] for tool in row["tools"].values()}
        assert tools == expected
        capabilities = app.call("mcpServer/tool/call", {
            "threadId": thread["id"], "server": SERVER, "tool": "capabilities", "arguments": {},
        })
        assert capabilities["isError"] is False
        data = capabilities["structuredContent"]
        action = data["action_confirmation"]
        assert data["admission_mode"] == "task_scope"
        assert action == {
            "human_grant_channel": "standard_mcp_form", "modes": ["isolated"],
            "peer_form_supported": True, "scope": "single_action",
        }
        assert data["api_key_present"] is False
        assert not app.unanswered_server_requests
        extra = {} if exercise is None else exercise(app, thread["id"], data)
        return {
            "app_server_initialize": "PASS", "app_server_platform": hello["platformOs"],
            "app_server_methods": app.trace, "mcp_status": row["runtimeStatus"],
            "mcp_server_info": row["serverInfo"], "mcp_tools": sorted(tools),
            "frozen_tool_input_schemas_match": True, "admission_mode": data["admission_mode"],
            "action_confirmation": action, "credential_present": data["api_key_present"],
            "unexpected_app_server_requests": app.unanswered_server_requests,
            **extra,
        }, row
    finally:
        exit_code = app.close()
        assert exit_code == 0, f"App Server exit code {exit_code}"
