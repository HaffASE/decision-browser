"""One stock Jev MCP open/read/close and independently measured native realm."""
import argparse
from contextlib import contextmanager
import hashlib
from html.parser import HTMLParser
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from importlib.metadata import version
import json
import os
from pathlib import Path
import platform
from queue import Empty, Queue
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import urlsplit
from websockets.sync.client import connect
from jev_support import CHROME_SHA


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


class Fixture(HTMLParser):
    def __init__(self):
        super().__init__()
        self.title = ""
        self.status = ""
        self.in_title = False
        self.in_status = False
        self.depth = 0
        self.status_depth = None

    def handle_starttag(self, tag, attrs):
        assert tag not in {"script", "form", "iframe", "input", "button", "link", "img"}
        assert not any(key.lower().startswith("on") for key, _ in attrs)
        if tag == "meta":
            assert dict(attrs) == {"charset": "utf-8"}
            return
        self.depth += 1
        self.in_title = tag == "title" or self.in_title
        if dict(attrs).get("id") == "status":
            assert self.status_depth is None
            self.status_depth = self.depth
            self.in_status = True

    def handle_endtag(self, tag):
        if tag == "title":
            self.in_title = False
        if self.status_depth == self.depth:
            self.in_status = False
            self.status_depth = None
        self.depth -= 1

    def handle_data(self, data):
        if self.in_title:
            self.title += data
        if self.in_status:
            self.status += data


def validate_fixture(page):
    assert 0 < len(page) <= 8192
    parsed = Fixture()
    parsed.feed(page.decode("utf-8"))
    assert parsed.title.strip() == "Owned shared fixture"
    assert parsed.status.strip() == "Ready"


def save(root, name, data):
    with (root / name).open("x") as output:
        json.dump(data, output, indent=2)
        output.write("\n")


def chrome_environment(environment):
    child = dict(environment)
    child.pop("HOME", None)
    return child


def browser_json(port, route):
    connection = HTTPConnection("127.0.0.1", port, timeout=4)
    try:
        connection.request("GET", route)
        response = connection.getresponse()
        assert response.status == 200
        return json.loads(response.read())
    finally:
        connection.close()


def browser_socket(port, endpoint):
    address = urlsplit(endpoint)
    assert address.scheme == "ws" and address.hostname == "127.0.0.1" and address.port == port
    return connect(endpoint, open_timeout=4, close_timeout=2)


def page_witness(port, expected_url):
    target, = [row for row in browser_json(port, "/json/list")
               if row.get("type") == "page" and row.get("url") == expected_url]
    expression = """({url:location.href,title:document.title,status:document.querySelector('#status')?.textContent,
      readyState:document.readyState,visible:(()=>{const e=document.querySelector('#status');if(!e)return false;
      const r=e.getBoundingClientRect();return r.width>0&&r.height>0})(),
      navigator_language:navigator.language,navigator_languages:Array.from(navigator.languages),
      intl_locale:Intl.DateTimeFormat().resolvedOptions().locale,timezone:Intl.DateTimeFormat().resolvedOptions().timeZone,
      viewport:{inner_width:innerWidth,inner_height:innerHeight,device_pixel_ratio:devicePixelRatio}})"""
    with browser_socket(port, target["webSocketDebuggerUrl"]) as socket:
        socket.send(json.dumps({"id": 1, "method": "Runtime.evaluate", "params": {
            "expression": expression, "returnByValue": True}}))
        due = time.monotonic() + 4
        while time.monotonic() < due:
            response = json.loads(socket.recv(timeout=max(0.01, due - time.monotonic())))
            if response.get("id") == 1:
                assert "error" not in response and "exceptionDetails" not in response["result"]
                return response["result"]["result"]["value"]
    raise TimeoutError("own DOM witness missing")


def validate_witness(value, url):
    assert value["url"] == url and value["title"] == "Owned shared fixture"
    assert value["status"].strip() == "Ready" and value["visible"] is True
    assert value["readyState"] == "complete"
    assert isinstance(value["navigator_language"], str) and value["navigator_language"]
    assert isinstance(value["navigator_languages"], list) and value["navigator_languages"]
    assert all(isinstance(item, str) and item for item in value["navigator_languages"])
    assert isinstance(value["intl_locale"], str) and value["intl_locale"]
    assert isinstance(value["timezone"], str) and value["timezone"]
    viewport = value["viewport"]
    assert set(viewport) == {"inner_width", "inner_height", "device_pixel_ratio"}
    assert all(isinstance(item, (int, float)) and not isinstance(item, bool) and item > 0 for item in viewport.values())


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--chrome", type=Path, required=True)
    parser.add_argument("--fixture", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    assert platform.system() == "Darwin" and platform.machine() == "arm64" and os.getuid() != 0
    assert sys.version_info[:3] == (3, 13, 5)
    assert version("jev-ra") == "0.2.8" and version("browser-harness") == "0.1.13"
    chrome, fixture = args.chrome.resolve(strict=True), args.fixture.resolve(strict=True)
    assert args.chrome.is_absolute() and args.fixture.is_absolute() and args.evidence.is_absolute()
    chrome_digest = hashlib.sha256(chrome.read_bytes()).hexdigest()
    assert chrome_digest == CHROME_SHA
    page = fixture.read_bytes()
    validate_fixture(page)
    evidence = args.evidence.resolve()
    evidence.mkdir(parents=True, exist_ok=True)
    assert not list(evidence.iterdir()), "evidence_must_be_fresh"
    runtime = Path(tempfile.mkdtemp(prefix="jp.", dir="/tmp")).resolve(strict=True)
    identity = runtime.stat()
    for name in ("h", "x", "s", "k", "t", "log"):
        (runtime / name).mkdir(mode=0o700)
    profile, daemon_root = runtime / "c", runtime / "r"
    environment = {key: os.environ[key] for key in ("PATH", "LANG", "TERM") if key in os.environ}
    environment.update(HOME=str(runtime / "h"), CODEX_HOME=str(runtime / "s"), TMPDIR=str(runtime / "t"),
                       XDG_CONFIG_HOME=str(runtime / "x"), XDG_STATE_HOME=str(runtime / "s"), XDG_CACHE_HOME=str(runtime / "k"),
                       BH_HOME=str(runtime / "bh"), BH_RUNTIME_DIR=str(daemon_root), BH_TMP_DIR=str(runtime / "log"),
                       BU_NAME="t19-shared-owned-jev", JEV_RA_VIEWPORT="900x557", JEV_RA_LOCALE="", TZ="UTC",
                       PYTHONDONTWRITEBYTECODE="1", JEV_RA_MAX_STEPS="1", JEV_RA_MAX_DECISIONS="1", JEV_RA_TIMEOUT_S="15")
    gets, posts, records, stages = [], [], [], []
    start = time.monotonic_ns()
    first_error = opened = observed = closed = witness = browser_version = mcp = None
    target_closed = False
    port = None

    def mark(stage, **fields):
        row = {"stage": stage, "elapsed_seconds": (time.monotonic_ns() - start) / 1e9, **fields}
        stages.append(row)
        with (evidence / "stages.jsonl").open("a") as output:
            output.write(json.dumps(row) + "\n")

    def remember(error, phase):
        nonlocal first_error
        if first_error is None:
            first_error = {"type": type(error).__name__, "message": str(error), "phase": phase}
            save(evidence, "original-error-before-cleanup.json", first_error)
            mark("original_error", phase=phase, error_type=type(error).__name__)

    @contextmanager
    def owned(command, role, stdio=False):
        with (evidence / (role + ".stderr")).open("x") as stderr:
            child = chrome_environment(environment) if role == "chrome" else dict(environment)
            process = subprocess.Popen([str(item) for item in command], cwd=runtime, env=child,
                stdin=subprocess.PIPE if stdio else subprocess.DEVNULL,
                stdout=subprocess.PIPE if stdio else subprocess.DEVNULL, stderr=stderr,
                text=True, start_new_session=True)
            record = {"role": role, "pid": process.pid, "args": [str(item) for item in command],
                      "environment_keys": sorted(child), "home_present": "HOME" in child}
            records.append(record)
            mark("process_started", role=role, pid=process.pid)
            try:
                yield process
            except Exception as error:
                remember(error, role)
                raise
            finally:
                if role == "mcp" and process.poll() is None:
                    process.stdin.close()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        pass
                if role == "chrome" and process.poll() is None and port is not None:
                    try:
                        endpoint = browser_json(port, "/json/version")["webSocketDebuggerUrl"]
                        with browser_socket(port, endpoint) as socket:
                            socket.send(json.dumps({"id": 99, "method": "Browser.close"}))
                            socket.recv(timeout=2)
                        process.wait(timeout=8)
                        record["close_method"] = "Browser.close"
                    except Exception as error:
                        record["close_error"] = {"type": type(error).__name__, "message": str(error)}
                if process.poll() is None:
                    os.killpg(process.pid, signal.SIGTERM)
                    try:
                        process.wait(timeout=8)
                    except subprocess.TimeoutExpired:
                        os.killpg(process.pid, signal.SIGKILL)
                process.wait(timeout=8)
                record["exit_code"] = process.returncode
                mark("process_exited", role=role, exit_code=process.returncode)

    def until(process, predicate, seconds=20):
        due = time.monotonic() + seconds
        while time.monotonic() < due:
            assert process.poll() is None
            if predicate():
                return
            time.sleep(0.05)
        raise TimeoutError("owned bootstrap readiness timeout")

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            gets.append({"path": self.path, "elapsed_seconds": (time.monotonic_ns() - start) / 1e9})
            body = page if self.path == "/toy/" else b""
            self.send_response(200 if self.path == "/toy/" else 404)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            try:
                self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError):
                pass

        def do_POST(self):
            posts.append({"path": self.path, "elapsed_seconds": (time.monotonic_ns() - start) / 1e9})
            self.send_response(405)
            self.send_header("Content-Length", "0")
            self.end_headers()

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    worker = threading.Thread(target=server.serve_forever)
    worker.start()
    url = f"http://127.0.0.1:{server.server_port}/toy/"
    environment["JEV_RA_ENDPOINT"] = f"http://127.0.0.1:{server.server_port}/forbidden-provider"
    chrome_args = [chrome, "--headless=new", "--remote-debugging-port=0", "--remote-debugging-address=127.0.0.1",
                   f"--user-data-dir={profile}", "--no-first-run", "--no-default-browser-check",
                   "--disable-background-networking", "--disable-component-update", "--disable-sync",
                   "--metrics-recording-only", "--window-size=900,700", "about:blank"]
    save(evidence, "ownership.json", {"runtime": str(runtime), "uid": identity.st_uid,
         "device": identity.st_dev, "inode": identity.st_ino, "profile": str(profile)})
    save(evidence, "fixture.json", {"url": url, "sha256": hashlib.sha256(page).hexdigest(), "bytes": len(page)})
    save(evidence, "launch.json", {"chrome_args": [str(item) for item in chrome_args], "chrome_home_omitted": True,
         "daemon_mcp_private_home": environment["HOME"], "intended_tz": "UTC", "intended_viewport": "900x557",
         "jev_ra_locale": "", "chrome_language_flag": None, "provider_route": "owned-refusing-loopback-only"})
    try:
        with owned(chrome_args, "chrome") as chrome_process:
            active = profile / "DevToolsActivePort"
            until(chrome_process, lambda: active.is_file() and active.stat().st_size > 0)
            port = int(active.read_text().splitlines()[0])
            version_info = browser_json(port, "/json/version")
            browser_version = version_info["Browser"].removeprefix("Chrome/")
            assert browser_version == "160.0.8195.19"
            save(evidence, "chrome-version.json", version_info)
            environment["BU_CDP_URL"] = f"http://127.0.0.1:{port}"
            with owned([sys.executable, "-m", "browser_harness.daemon"], "daemon") as daemon:
                until(daemon, lambda: (daemon_root / "bu.sock").is_socket())
                assert int((daemon_root / "bu.pid").read_text().split()[0]) == daemon.pid
                with owned([Path(sys.executable).parent / "jev-ra-mcp"], "mcp", stdio=True) as process:
                    mcp = Mcp(process)
                    initialized = mcp.call("initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                        "clientInfo": {"name": "shared-owned-native-realm", "version": "1"}}, 15)
                    assert initialized["serverInfo"] == {"name": "jev-ra", "version": "0.2.8"}
                    mcp.send(method="notifications/initialized")
                    save(evidence, "initialize.json", initialized)
                    listing = mcp.call("tools/list", {}, 15)
                    assert {"browser_open", "browser_observe", "browser_close"} <= {row["name"] for row in listing["tools"]}
                    save(evidence, "tools.json", listing)
                    mark("browser_open_sent")
                    try:
                        opened = mcp.tool("browser_open", {"url": url}, 55)
                    except Exception as error:
                        remember(error, "browser_open")
                        try:
                            save(evidence, "targets-at-first-error.json", browser_json(port, "/json/list"))
                        except Exception as observer_error:
                            save(evidence, "target-list-at-first-error-failure.json", {
                                "type": type(observer_error).__name__, "message": str(observer_error)})
                        raise
                    save(evidence, "browser-open.json", opened)
                    mark("browser_open_returned")
                    observed = mcp.tool("browser_observe", {}, 15)
                    save(evidence, "browser-observe.json", observed)
                    assert opened["url"] == observed["url"] == url
                    assert observed["title"] == "Owned shared fixture" and "Ready" in observed["text"]
                    witness = page_witness(port, url)
                    save(evidence, "dom-before-close.json", witness)
                    validate_witness(witness, url)
                    assert not posts and any(row["path"] == "/toy/" for row in gets)
                    closed = mcp.tool("browser_close", {}, 15)
                    save(evidence, "browser-close.json", closed)
                    assert closed["ok"] is True
                    target_closed = not any(row.get("url") == url for row in browser_json(port, "/json/list"))
                    assert target_closed
    except Exception as error:
        remember(error, "native_readiness")
    finally:
        server.shutdown()
        server.server_close()
        worker.join(timeout=3)
        if mcp is not None:
            save(evidence, "mcp-messages.json", mcp.received)
        save(evidence, "fixture-events.json", {"gets": gets, "posts": posts})
        for log in (runtime / "log").glob("*.log"):
            (evidence / ("native-" + log.name)).write_bytes(log.read_bytes())
        current = runtime.stat()
        assert (current.st_uid, current.st_dev, current.st_ino) == (identity.st_uid, identity.st_dev, identity.st_ino)
        ps = subprocess.check_output(["ps", "-ax", "-o", "pid=", "-o", "command="], text=True)
        remaining = [line.strip() for line in ps.splitlines() if str(runtime) in line]
        cleaned = not remaining and all("exit_code" in row for row in records) and not worker.is_alive()
        if cleaned:
            shutil.rmtree(runtime)
            cleaned = not runtime.exists()
        save(evidence, "cleanup.json", {"cleanup_verified": cleaned, "runtime_removed": not runtime.exists(),
             "remaining_owned_processes": remaining, "processes": records, "user_profiles_used": False})
    success = first_error is None and witness is not None and cleaned and target_closed and not posts
    realm = {"engine": "jev-ra", "chrome_version": browser_version, "chrome_sha256": chrome_digest,
             "fixture_sha256": hashlib.sha256(page).hexdigest(),
             "github_run_id": os.environ.get("GITHUB_RUN_ID"), "github_job": os.environ.get("GITHUB_JOB"),
             "viewport": witness["viewport"] if witness else None,
             "navigator_language": witness["navigator_language"] if witness else None,
             "navigator_languages": witness["navigator_languages"] if witness else [],
             "timezone": witness["timezone"] if witness else None,
             "fixture_gets": sum(row["path"] == "/toy/" for row in gets),
             "fixture_ready": bool(witness and witness.get("status", "").strip() == "Ready" and witness.get("visible")),
             "cleanup_verified": cleaned, "status": "PASS_NATIVE_REALM" if success else "INCOMPLETE_NATIVE_REALM"}
    save(evidence, "native-result.json", {"native_attempts": 1, "first_error": first_error,
         "methods": mcp.methods if mcp else [], "opened": opened, "observed": observed,
         "closed": closed, "witness": witness, "target_closed": target_closed,
         "provider_calls": len(posts), "external_provider_calls": 0, "paid_calls": 0, "scored_trials": 0})
    save(evidence, "realm.json", realm)
    print(json.dumps(realm))
    return 0 if success else 1


if __name__ == "__main__":
    raise SystemExit(main())
