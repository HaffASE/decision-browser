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


SOURCE = "818cff58f1db11a4ad80440168cd6987c4cea61c"
ARCHIVE_SHA = "051a18ade918fbbce182467207193784c3c5b12e55c60d54e0013c897c8d5dad"
BINARY_SHA = "ef6917768b2aaff88e746eff65f788b727c7fabe89dad4cb6184f322107b0795"
BUNDLE = "decision-browser-0.4.0-x86_64-unknown-linux-gnu"
HERE = Path(__file__).resolve().parent
REPO = Path(os.environ["GITHUB_WORKSPACE"]).resolve()
SCRATCH = Path(os.environ["T16_SEVEN_SCRATCH"]).resolve()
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
        argv = [executable, "--disable", "plugins", "app-server", "--listen", "stdio://"]
        override = env.get("T16_APPSERVER_CONFIG_OVERRIDE")
        if override:
            argv.extend(["-c", Path(override).read_text()])
        child_env = {key: value for key, value in env.items() if key != "T16_APPSERVER_CONFIG_OVERRIDE"}
        self.proc = subprocess.Popen(
            argv, cwd=project, env=child_env,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.stderr, text=True,
        )
        self.messages = Queue()
        self.trace = []
        self.received = []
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
        event = json.loads(line)
        self.received.append(event)
        return event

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


@contextmanager
def installed_candidate(provider_profile=None):
    assert platform.system() == "Linux" and platform.machine() == "x86_64"
    release = platform.freedesktop_os_release()
    assert (release["ID"], release["VERSION_ID"]) == ("ubuntu", "22.04")
    assert os.environ["RUNNER_OS"] == "Linux" and os.environ["RUNNER_ARCH"] == "X64"
    archive = Path(os.environ["T16_PRODUCT_ARCHIVE"]).resolve()
    assert sha(archive) == ARCHIVE_SHA
    frozen = command(["git", "show", f"{SOURCE}:contracts/generated-tools.json"], REPO)
    expected = {tool["name"]: tool["inputSchema"] for tool in json.loads(frozen)}
    codex = str(Path(os.environ["T16_CODEX"]).resolve(strict=True))
    assert sha(Path(codex)) == "fa832e9d70ff4dd36ae29ac1fa3bfa58f37d4a54e5c0ebfa7b05829bdadf28b0"
    with tempfile.TemporaryDirectory(prefix="i-", dir=SCRATCH) as temp:
        root = Path(temp)
        state = root / "codex-state"
        project = root / "project with spaces"
        state.mkdir(mode=0o700)
        project.mkdir()
        env = {k: os.environ[k] for k in ("PATH", "TMPDIR", "LANG", "TERM") if k in os.environ}
        env["CODEX_HOME"] = str(state)
        if provider_profile is not None:
            env["DECISION_BROWSER_CONFIG_FILE"] = str(provider_profile)
            env["DECISION_BROWSER_CHROME"] = os.environ["T16_CHROME"]
            env["TMPDIR"] = str(root / "t")
            Path(env["TMPDIR"]).mkdir()
        (state / "config.toml").write_text(
            'cli_auth_credentials_store = "ephemeral"\n'
            'model_provider = "t16_offline"\n'
            '[model_providers.t16_offline]\n'
            'name = "T16 local preflight"\n'
            'base_url = "http://127.0.0.1:1"\n'
            'wire_api = "responses"\n'
            f'[projects.{json.dumps(str(project))}]\n'
            'trust_level = "trusted"\n'
        )
        command(["git", "init", "--quiet"], project, env)
        with tarfile.open(archive) as bundle:
            bundle.extractall(root, filter="data")
        binary = root / BUNDLE / "bin" / "decision-browser"
        assert sha(binary) == BINARY_SHA
        (project / ".codex").mkdir()
        registration_path = project / ".codex" / "config.toml"
        registration_path.write_text('project_doc_max_bytes = 65536\n')
        command([binary, "install", "codex", "--project", project, "--admission", "task_scope", "--json"], project, env)
        try:
            installed_config = tomllib.loads(registration_path.read_text())
            record = installed_config["mcp_servers"][SERVER]
            executable = Path(record["command"]).resolve()
            assert executable.is_relative_to(root)
            assert sha(executable) == BINARY_SHA
            assert record["args"] == ["serve", "--admission", "task_scope"]
            assert installed_config["project_doc_max_bytes"] == 65536
            yield codex, project, env, expected
        finally:
            command([binary, "uninstall", "codex", "--project", project, "--json"], project, env)
        remaining = tomllib.loads(registration_path.read_text())
        assert SERVER not in remaining.get("mcp_servers", {})
        assert remaining["project_doc_max_bytes"] == 65536


def main():
    with installed_candidate() as (codex, project, env, expected):
        codex_version = command([codex, "--version"], project, env).strip()
        observed, catalog = verify_app_server(codex, project, env, expected)
        result = {
            "status": "PASS_INSTALLED_MACOS_CODEX_APP_SERVER_PREFLIGHT",
            "source_commit": SOURCE,
            "archive_sha256": ARCHIVE_SHA,
            "registered_binary_sha256": BINARY_SHA,
            "codex_version": codex_version,
            "codex_binary_sha256": sha(Path(codex).resolve()),
            "used_installer_project_registration": True,
            "temporary_codex_state_and_project_only": True,
            "native_client_with_login": False,
            "model_turns_started": 0,
            "browser_tasks_started": 0,
            "form_responses_sent": 0,
            "project_uninstall_preserved_unrelated_option": True,
            "human_T16": "PENDING",
            **observed,
        }
    catalog_path = HERE / "app-server-installed-mcp-catalog.json"
    catalog_path.write_text(json.dumps(catalog, indent=2, sort_keys=True) + "\n")
    result["mcp_catalog_sha256"] = sha(catalog_path)
    print(json.dumps(result, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
