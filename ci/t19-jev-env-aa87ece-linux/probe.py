"""One native Jev MCP attempt on an owned read-only loopback fixture."""
import argparse
from contextlib import contextmanager
import hashlib
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from importlib.metadata import version
import json
import os
from pathlib import Path
from queue import Empty, Queue
import signal
import subprocess
import sys
import threading
import time
from urllib.parse import urlsplit

from websockets.sync.client import connect
from validate import chrome_arguments, compare_environment


MODEL = "t19-owned-ready"
DUMMY = "t19-public-dummy-token"
GOAL = "Read the Ready status on the owned Jev readiness fixture. The status is already Ready."
PAGE = b"<!doctype html><html lang=en><title>Owned Jev readiness fixture</title><body><h1>Owned Jev readiness fixture</h1><p id=status>Ready</p></body></html>"


def save(root, name, value):
    with (root / name).open("x") as output:
        json.dump(value, output, indent=2)
        output.write("\n")


def read_json(port, path):
    connection = HTTPConnection("127.0.0.1", port, timeout=4)
    try:
        connection.request("GET", path)
        response = connection.getresponse()
        assert response.status == 200
        return json.loads(response.read())
    finally:
        connection.close()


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


def page_witness(port, expected_url):
    target, = [row for row in read_json(port, "/json/list") if row.get("url") == expected_url]
    endpoint = urlsplit(target["webSocketDebuggerUrl"])
    assert endpoint.scheme == "ws" and endpoint.hostname == "127.0.0.1" and endpoint.port == port
    expression = "({url:location.href,title:document.title,status:document.getElementById('status')?.textContent,innerWidth:innerWidth,innerHeight:innerHeight,outerWidth:outerWidth,outerHeight:outerHeight,devicePixelRatio:devicePixelRatio,language:navigator.language,languages:Array.from(navigator.languages),timeZone:Intl.DateTimeFormat().resolvedOptions().timeZone})"
    with connect(target["webSocketDebuggerUrl"], open_timeout=4, close_timeout=2) as ws:
        ws.send(json.dumps({"id": 1, "method": "Runtime.evaluate", "params": {
            "expression": expression, "returnByValue": True}}))
        while True:
            response = json.loads(ws.recv(timeout=4))
            if response.get("id") == 1:
                assert "error" not in response and "exceptionDetails" not in response["result"]
                return response["result"]["result"]["value"]


def browser_version_witness(port):
    endpoint = read_json(port, "/json/version")["webSocketDebuggerUrl"]
    parsed = urlsplit(endpoint)
    assert parsed.scheme == "ws" and parsed.hostname == "127.0.0.1" and parsed.port == port
    with connect(endpoint, open_timeout=4, close_timeout=2) as ws:
        ws.send(json.dumps({"id": 1, "method": "Browser.getVersion", "params": {}}))
        while True:
            response = json.loads(ws.recv(timeout=4))
            if response.get("id") == 1:
                assert "error" not in response
                return response["result"]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--runtime", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    runtime, evidence = args.runtime.resolve(strict=True), args.evidence.resolve(strict=True)
    assert runtime.parent == Path("/tmp") and runtime.name.startswith("jl.")
    assert os.getuid() != 0 and sys.version_info[:3] == (3, 13, 5)
    assert version("jev-ra") == "0.2.8" and version("browser-harness") == "0.1.13"
    chrome_input = json.loads((evidence / "chrome-input.json").read_bytes())
    chrome = Path(chrome_input["extracted"]["binary"]).resolve(strict=True)
    assert chrome.is_relative_to(runtime) and hashlib.sha256(chrome.read_bytes()).hexdigest() == chrome_input["extracted"]["binary_sha256"]
    profile, daemon_runtime = runtime / "c", runtime / "r"
    assert len(str(runtime / "t" / "com.google.Chrome.XXXXXXXX" / "SingletonSocket").encode()) < 108
    environment = {key: os.environ[key] for key in ("PATH", "LANG", "LC_ALL") if key in os.environ}
    environment.update(HOME=str(runtime / "h"), TMPDIR=str(runtime / "t"),
                       XDG_CONFIG_HOME=str(runtime / "x"), XDG_STATE_HOME=str(runtime / "s"),
                       XDG_CACHE_HOME=str(runtime / "k"), BH_HOME=str(runtime / "bh"),
                       BH_RUNTIME_DIR=str(daemon_runtime), BH_TMP_DIR=str(runtime / "log"),
                       BU_NAME="t19-jev-ready", JEV_RA_MODEL=MODEL, JEV_RA_API_KEY=DUMMY,
                       JEV_RA_MAX_STEPS="2", JEV_RA_MAX_DECISIONS="1", JEV_RA_TIMEOUT_S="15",
                       PYTHONDONTWRITEBYTECODE="1")
    for name in ("s", "k", "log"):
        (runtime / name).mkdir(mode=0o700)
    calls, gets, effects, provider_errors, processes = [], [], [], [], []
    stages = []
    start = time.monotonic_ns()

    def mark(stage, **extra):
        row = {"stage": stage, "monotonic_ns": time.monotonic_ns(),
               "elapsed_seconds": (time.monotonic_ns() - start) / 1e9, **extra}
        stages.append(row)
        with (evidence / "stages.jsonl").open("a") as output:
            output.write(json.dumps(row) + "\n")

    @contextmanager
    def owned(command, role, stdio=False, child_environment=None):
        nonlocal first_error
        process_environment = environment if child_environment is None else child_environment
        with (evidence / (role + ".stderr")).open("x") as stderr:
            process = subprocess.Popen([str(x) for x in command], env=process_environment, cwd=runtime,
                stdin=subprocess.PIPE if stdio else subprocess.DEVNULL,
                stdout=subprocess.PIPE if stdio else subprocess.DEVNULL,
                stderr=stderr, text=True, start_new_session=True)
            record = {"role": role, "pid": process.pid, "command": [str(x) for x in command],
                      "viewport_configuration": process_environment.get("JEV_RA_VIEWPORT")}
            processes.append(record)
            mark("process_started", role=role, pid=process.pid)
            try:
                yield process
            except Exception as error:
                if first_error is None:
                    first_error = {"type": type(error).__name__, "message": str(error),
                                   "monotonic_ns": time.monotonic_ns(), "role": role}
                    save(evidence, "original-error-before-cleanup.json", first_error)
                    mark("original_error_recorded", error_type=type(error).__name__, role=role)
                raise
            finally:
                if process.poll() is None:
                    os.killpg(process.pid, signal.SIGTERM)
                    try:
                        process.wait(timeout=8)
                    except subprocess.TimeoutExpired:
                        os.killpg(process.pid, signal.SIGKILL)
                process.wait(timeout=8)
                record["exit_code"] = process.returncode
                mark("process_exited", role=role, pid=process.pid, exit_code=process.returncode)

    def until(process, ready, timeout=20):
        due = time.monotonic() + timeout
        while time.monotonic() < due:
            assert process.poll() is None
            if ready():
                return
            time.sleep(0.05)
        raise TimeoutError("original owned bootstrap readiness timeout")

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def reply(self, code, body, kind="application/json"):
            self.send_response(code)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            gets.append({"path": self.path, "monotonic_ns": time.monotonic_ns()})
            assert self.path in ("/toy/", "/favicon.ico")
            self.reply(200 if self.path == "/toy/" else 404,
                       PAGE if self.path == "/toy/" else b"", "text/html")

        def do_POST(self):
            try:
                if self.path != "/v1/systemone":
                    effects.append({"path": self.path, "monotonic_ns": time.monotonic_ns()})
                    self.reply(405, b"{}")
                    return
                assert self.headers.get("Authorization") == "Bearer " + DUMMY
                size = int(self.headers["Content-Length"])
                assert 0 < size < 131072 and not calls
                raw = self.rfile.read(size)
                data = json.loads(raw)
                assert data["model"] == MODEL and data["state"]["goal"] == GOAL
                assert data["state"]["page"]["url"] == fixture_url
                (evidence / "provider-request-1.json").write_bytes(raw)
                answers = {}
                for name, question in data["questions"].items():
                    if question["type"] == "noul":
                        answers[name] = {"noul": 1.0}
                    else:
                        assert question["type"] == "choice"
                        criteria = question["criteria"]
                        selected = "DONE" if name == "operation" else next(iter(criteria))
                        assert selected in criteria
                        answers[name] = {"choice": selected, "confidence": 1.0,
                            "probabilities": {key: float(key == selected) for key in criteria}}
                calls.append({"ordinal": 1, "sha256": hashlib.sha256(raw).hexdigest(), "bytes": len(raw),
                              "response_status": 200, "operation": "DONE", "goal": GOAL,
                              "page_url": data["state"]["page"]["url"], "monotonic_ns": time.monotonic_ns()})
                self.reply(200, json.dumps({"model": MODEL, "answers": answers,
                           "usage": {"input_tokens": 1, "output_tokens": 1}}).encode())
            except Exception as error:
                provider_errors.append(str(error))
                self.reply(422, json.dumps({"error": str(error)}).encode())

    first_error, server_info, opened, result, closed, witness, mcp = None, None, None, None, None, None, None
    browser_version, target_closed, browser_environment = None, False, None
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        fixture_url = f"http://127.0.0.1:{server.server_port}/toy/"
        environment["JEV_RA_ENDPOINT"] = f"http://127.0.0.1:{server.server_port}/v1/systemone"
        (evidence / "fixture.html").write_bytes(PAGE)
        save(evidence, "fixture.json", {"url": fixture_url, "goal": GOAL, "page_sha256": hashlib.sha256(PAGE).hexdigest()})
        chrome_args = chrome_arguments(chrome, profile)
        port = None
        try:
            with owned(chrome_args, "chrome") as chrome_process:
                devtools = profile / "DevToolsActivePort"
                until(chrome_process, lambda: devtools.is_file() and devtools.stat().st_size)
                port = int(devtools.read_text().splitlines()[0])
                browser_version = read_json(port, "/json/version")["Browser"]
                assert browser_version == "Chrome/160.0.8195.19"
                save(evidence, "targets-initial.json", read_json(port, "/json/list"))
                environment["BU_CDP_URL"] = f"http://127.0.0.1:{port}"
                with owned([sys.executable, "-m", "browser_harness.daemon"], "daemon") as daemon:
                    until(daemon, lambda: (daemon_runtime / "bu.sock").is_socket())
                    assert int((daemon_runtime / "bu.pid").read_text().split()[0]) == daemon.pid
                    with owned([Path(sys.executable).parent / "jev-ra-mcp"], "mcp", stdio=True,
                               child_environment=dict(environment, JEV_RA_VIEWPORT="900x557")) as process:
                        mcp = Mcp(process)
                        hello = mcp.call("initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                            "clientInfo": {"name": "native-owned-linux-jev-readiness", "version": "1"}}, 15)
                        server_info = hello["serverInfo"]
                        assert server_info == {"name": "jev-ra", "version": "0.2.8"}
                        mcp.send(method="notifications/initialized")
                        listing = mcp.call("tools/list", {}, 15)
                        assert {"browser_open", "browser_run", "browser_close"} <= {row["name"] for row in listing["tools"]}
                        save(evidence, "tools-list.json", listing)
                        try:
                            mark("browser_open_sent")
                            opened = mcp.tool("browser_open", {"url": fixture_url}, 120)
                            mark("browser_open_returned")
                            save(evidence, "targets-after-open.json", read_json(port, "/json/list"))
                            assert opened["url"] == fixture_url
                            mark("browser_run_sent")
                            result = mcp.tool("browser_run", {"goal": GOAL, "values": {}, "max_steps": 2}, 30)
                            mark("browser_run_returned")
                            witness = page_witness(port, fixture_url)
                            browser_environment = {
                                "schema_version": 1,
                                "capture_phase": "after_browser_run_before_browser_close",
                                "read_only_cdp_methods": ["Runtime.evaluate", "Browser.getVersion"],
                                "settings_overrides_applied": True,
                                "comparator_configuration": {"JEV_RA_VIEWPORT": "900x557", "scope": "mcp_child_only"},
                                "diagnostic_launch_flags": [],
                                "browser_get_version": browser_version_witness(port),
                                "renderer": witness,
                                "unmeasured_effective_settings": ["fonts", "graphics_backend", "color_profile"],
                            }
                            browser_environment["reference_comparison"] = compare_environment(browser_environment)
                            save(evidence, "browser-environment.json", browser_environment)
                            closed = mcp.tool("browser_close", {}, 15)
                            mark("browser_close_returned")
                            target_closed = not any(row.get("url") == fixture_url for row in read_json(port, "/json/list"))
                        except Exception as error:
                            first_error = {"type": type(error).__name__, "message": str(error), "monotonic_ns": time.monotonic_ns()}
                            save(evidence, "original-error-before-cleanup.json", first_error)
                            mark("original_error_recorded", error_type=type(error).__name__)
                            if port is not None:
                                save(evidence, "targets-at-first-error.json", read_json(port, "/json/list"))
        except Exception as error:
            if first_error is None:
                first_error = {"type": type(error).__name__, "message": str(error), "monotonic_ns": time.monotonic_ns()}
                save(evidence, "original-error-before-cleanup.json", first_error)
        finally:
            server.shutdown()
            thread.join()
            if mcp is not None:
                save(evidence, "mcp-messages.json", mcp.received)
            for log in (runtime / "log").glob("*.log"):
                (evidence / ("native-" + log.name)).write_bytes(log.read_bytes())
    remaining = []
    process_lines = subprocess.check_output(["ps", "-ax", "-o", "pid=", "-o", "command="], text=True)
    for row in process_lines.splitlines():
        if f"--user-data-dir={profile}" in row:
            remaining.append(row.strip())
    native = {"status": "PASS_ONE_NATIVE_JEV_MCP_OWNED_READ_ONLY_GOAL" if first_error is None else "INCOMPLETE_ORIGINAL_NATIVE_JEV_ATTEMPT",
              "native_attempts": 1, "browser_version": browser_version,
              "chrome_binary_sha256": hashlib.sha256(chrome.read_bytes()).hexdigest(),
              "normal_sandbox": True, "chrome_args": [str(x) for x in chrome_args],
              "server_info": server_info, "methods": mcp.methods if mcp is not None else [],
              "original_error": first_error, "fixture_url": fixture_url, "goal": GOAL,
              "browser_open": opened, "browser_run": result, "browser_close": closed,
              "page_witness": witness, "fixture_gets": gets, "fixture_effect_posts": effects,
              "browser_environment": browser_environment,
              "provider_http": calls, "provider_errors": provider_errors,
              "owned_target_closed": target_closed, "owned_processes_remaining": remaining,
              "processes": processes, "external_provider_calls": 0, "paid_calls": 0, "scored_t19_trials": 0}
    save(evidence, "native-result.json", native)
    assert not remaining and not provider_errors
    assert first_error is None, first_error


if __name__ == "__main__":
    main()
