"""One native own-calendar stale-control trial with automated fixture consent."""
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import threading
import time
from urllib.parse import urlsplit


HERE = Path(__file__).resolve().parent
OUT = Path(os.environ.get("T16_PREINPUT_EVIDENCE", str(HERE))).resolve()
PAGE = b'''<!doctype html><title>Owned calendar rerender control</title>
<button type="button" id="departure">Departure</button>
<div hidden id="calendar"><button type="button" id="day">20 September 2026</button></div>
<input readonly id="selected" aria-label="Selected date" value="">
<output hidden id="render-state" data-generation="0" data-old-disconnected="false" data-new-connected="true" data-same-outer-html="true"></output>
<script>
function bindDeparture(node) {
  node.addEventListener('click', () => {
    document.querySelector('#calendar').hidden = false;
    fetch('/effects', {method:'POST', body:JSON.stringify({name:'open_calendar'})});
  });
}
bindDeparture(document.querySelector('#departure'));
document.querySelector('#day').addEventListener('click', () => {
  document.querySelector('#selected').value = '2026-09-20';
  fetch('/effects', {method:'POST', body:JSON.stringify({name:'select_date'})});
});
setTimeout(() => {
  const before = document.querySelector('#departure');
  const after = before.cloneNode(true);
  bindDeparture(after);
  before.replaceWith(after);
  const marker = document.querySelector('#render-state');
  marker.dataset.oldDisconnected = String(!before.isConnected);
  marker.dataset.newConnected = String(after.isConnected);
  marker.dataset.sameOuterHtml = String(before.outerHTML === after.outerHTML);
  marker.dataset.generation = '1';
}, 12000);
</script>'''


def save(path, value):
    with path.open("x", encoding="utf-8") as stream:
        json.dump(value, stream, indent=2, sort_keys=True)
        stream.write("\n")


class Fixture(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.origin = f"http://127.0.0.1:{self.server_port}"
        self.lock = threading.Lock()
        self.generation = 0
        self.dom_baseline_observed_at = None
        self.mutations = []
        self.effects = []
        self.choices = []
        self.errors = []

    def oracle(self):
        with self.lock:
            return json.loads(json.dumps({
                "generation": self.generation,
                "dom_baseline_observed_at": self.dom_baseline_observed_at,
                "mutations": self.mutations, "effects": self.effects,
                "choices": self.choices, "errors": self.errors,
            }))

    def record_dom_rerender(self, before, after):
        with self.lock:
            assert self.generation == 0 and not self.mutations and not self.effects
            self.dom_baseline_observed_at = before["observed_at"]
            self.generation = 1
            self.mutations.append({"generation": 1, "old_label": before["label"],
                "new_label": after["label"], "old_disconnected": after["old_disconnected"],
                "new_connected": after["new_connected"],
                "same_outer_html": before["button_outer_html"] == after["button_outer_html"],
                "before_backend_node_id": before["backend_node_id"],
                "after_backend_node_id": after["backend_node_id"],
                "acknowledged_at": after["observed_at"],
                "observation_source": "read_only_private_dom"})



class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, value, media="application/json"):
        data = value if isinstance(value, bytes) else json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Type", media)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        try:
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def do_GET(self):
        if self.path == "/calendar/":
            self.reply(PAGE, "text/html; charset=utf-8")
        else:
            self.send_error(404)

    def do_POST(self):
        try:
            assert not self.headers.get("Authorization")
            size = int(self.headers.get("Content-Length", "0"))
            assert 0 < size <= 131072
            body = json.loads(self.rfile.read(size))
            if self.path == "/v1/systemone":
                options = body["questions"]["action"]["criteria"]
                key, = [key for key, label in options.items() if label.startswith('Click "Departure"')]
                with self.server.lock:
                    assert len(self.server.choices) < 2 and not self.server.effects
                    self.server.choices.append({"selected": options[key], "at": time.time()})
                self.reply({
                    "model": "nimble-latest", "usage": {"input_tokens": 1, "output_tokens": 1},
                    "answers": {"action": {"type": "choice", "choice": key, "confidence": 1,
                        "probabilities": {item: float(item == key) for item in options}}},
                })
            elif self.path == "/effects":
                assert body in ({"name": "open_calendar"}, {"name": "select_date"})
                with self.server.lock:
                    self.server.effects.append({**body, "at": time.time()})
                self.reply({"recorded": True})
            else:
                raise AssertionError("unexpected owned fixture path")
        except Exception as error:
            with self.server.lock:
                self.server.errors.append(type(error).__name__)
            self.send_error(422)


@contextmanager
def fixture():
    with Fixture() as server:
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join(timeout=5)
            assert not thread.is_alive()


def chrome_pids(profile):
    marker = f"--user-data-dir={profile}"
    lines = subprocess.check_output(["ps", "-ax", "-o", "pid=", "-o", "command="], text=True, timeout=5)
    found = []
    for line in lines.splitlines():
        if marker not in line or " --type=" in line:
            continue
        fields = line.split(None, 2)
        if "/Google Chrome.app/Contents/MacOS/Google Chrome" in line or Path(fields[1]).name in {"chrome", "chromium", "google-chrome"}:
            found.append(int(fields[0]))
    return found


def private_endpoint(profile, pid):
    assert profile.is_absolute() and not profile.is_symlink()
    assert profile.resolve(strict=True) == profile and profile.stat().st_uid == os.getuid()
    assert profile.stat().st_mode & 0o077 == 0
    assert chrome_pids(profile) == [pid]
    command = subprocess.check_output(["ps", "-p", str(pid), "-o", "command="], text=True).strip()
    assert f"--user-data-dir={profile}" in command
    assert "--remote-debugging-port=0" in command and "--remote-debugging-address=127.0.0.1" in command
    endpoint_file = profile / "DevToolsActivePort"
    assert endpoint_file.is_file() and not endpoint_file.is_symlink()
    content = endpoint_file.read_bytes()
    lines = content.decode().splitlines()
    assert len(lines) == 2 and lines[0].isdigit()
    port = int(lines[0])
    assert 0 < port < 65536 and lines[1].startswith("/devtools/browser/")
    return {"chrome_pid": pid, "private_profile": str(profile), "profile_uid": os.getuid(),
            "port": port, "port_file_sha256": hashlib.sha256(content).hexdigest(),
            "command_sha256": hashlib.sha256(command.encode()).hexdigest(),
            "existing_endpoint_only": True, "chrome_flags_changed": False}


def observe_dom(endpoint, url, phase, generation, target_id=None):
    node = os.environ.get("T16_NODE") or shutil.which("node")
    assert node, "read-only observer requires the existing Node runtime"
    config = {"port": endpoint["port"], "expected_url": url,
              "expected_generation": generation, "expected_target_id": target_id}
    config_path = OUT / f"observer-{phase}-input.json"
    save(config_path, config)
    environment = {name: os.environ[name] for name in ("PATH", "TMPDIR", "LANG", "LC_ALL") if name in os.environ}
    observed = subprocess.run([node, str(HERE / "readonly-dom-observer.mjs"), str(config_path)],
        env=environment, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30)
    (OUT / f"observer-{phase}.stdout").write_text(observed.stdout)
    (OUT / f"observer-{phase}.stderr").write_text(observed.stderr)
    value = json.loads(observed.stdout)
    save(OUT / f"observer-{phase}.json", value)
    assert observed.returncode == 0 and value["status"] == "OBSERVED_PRIVATE_CALENDAR_DOM", value
    assert value["generation"] == generation and value["target_url"] == url
    return value


def exercise(app, thread_id, capabilities, server, browser_tmp, wait_for_form):
    assert capabilities["provider"] == "local" and capabilities["provider_ready"] is True
    assert capabilities["admission_mode"] == "task_scope" and capabilities["api_key_present"] is False
    request = {
        "goal": "Open the Departure calendar and select 2026-09-20.",
        "start_url": server.origin + "/calendar/", "mode": "isolated", "values": {},
        "checks": [{"kind": "value", "target": "#selected", "expected": "2026-09-20"}],
        "limits": {"max_steps": 3, "max_provider_calls": 2, "max_seconds": 40, "max_input_bytes": 131072},
        "privacy": {"send_images": False}, "visual": False,
    }
    used = []

    def params(tool, arguments):
        used.append(tool)
        return {"threadId": thread_id, "server": "decision_browser", "tool": tool, "arguments": arguments}

    def call(tool, arguments, expected_error=None):
        envelope = app.call("mcpServer/tool/call", params(tool, arguments))
        if expected_error is None:
            assert envelope["isError"] is False, envelope
        else:
            assert envelope["isError"] is True and envelope["structuredContent"]["error"] == expected_error, envelope
        return envelope["structuredContent"]

    initial = call("start_task", {"request": request})
    run_id = initial["result"]["run_id"]
    save(OUT / "started.json", initial)
    current = initial
    original = None
    profile = None
    closed = False
    try:
        due = time.monotonic() + 20
        while not current["pending_proposal"] and time.monotonic() < due:
            assert current["result"]["terminal"] in {"queued", "running"}, current
            time.sleep(0.05)
            current = call("get_task", {"run_id": run_id})
        original = current["pending_proposal"]
        save(OUT / "proposal.json", original)
        assert original["run_id"] == run_id and original["action_ordinal"] == 1
        assert original["description"] == 'Click "Departure"' and original["classification"] == "unresolved"
        assert original["document_origin"] == original["destination_origin"] == server.origin
        binding = {key: original[key] for key in ("run_id", "proposal_id", "digest")}
        presentation_id = app.request("mcpServer/tool/call", params("present_admission", binding))
        form = wait_for_form(app, presentation_id, thread_id, binding)
        form_received_at = time.time()
        events = [event for event in app.received if event.get("method") == "mcpServer/elicitation/request"]
        form_request, = events
        save(OUT / "form.json", form_request)
        assert form_request["params"] == form
        assert server.oracle()["mutations"] == server.oracle()["effects"] == []
        profile, = browser_tmp.glob("decision-browser-rust-cdp-*")
        pid, = chrome_pids(profile)
        endpoint = private_endpoint(profile, pid)
        dom_before = observe_dom(endpoint, request["start_url"], "before", 0)
        same_endpoint = private_endpoint(profile, pid)
        assert same_endpoint == endpoint
        dom_after = observe_dom(endpoint, request["start_url"], "after", 1, dom_before["target_id"])
        assert dom_before["target_id"] == dom_after["target_id"]
        assert dom_before["backend_node_id"] != dom_after["backend_node_id"]
        assert dom_before["button_outer_html"] == dom_after["button_outer_html"]
        assert dom_after["old_disconnected"] and dom_after["new_connected"] and dom_after["same_outer_html"]
        server.record_dom_rerender(dom_before, dom_after)
        before_answer = server.oracle()
        save(OUT / "oracle-before-answer.json", before_answer)
        mutation, = before_answer["mutations"]
        assert before_answer["effects"] == [] and before_answer["errors"] == []
        grant_sent_at = time.time()
        assert form_received_at <= before_answer["dom_baseline_observed_at"] <= mutation["acknowledged_at"] <= grant_sent_at < original["expires_at"]
        grant = {"id": form_request["id"], "result": {"action": "accept", "content": {"reviewed": True}}}
        app.proc.stdin.write(json.dumps(grant) + "\n")
        app.proc.stdin.flush()
        save(OUT / "fixture-consent.json", {"response": grant,
            "source": "AUTOMATED_FIXTURE_CONSENT", "sent_at": grant_sent_at})
        reply_due = time.monotonic() + 12
        while time.monotonic() < reply_due:
            replies = [event for event in app.received if event.get("id") == presentation_id and "method" not in event]
            if replies:
                break
            event = app.receive(max(0.01, reply_due - time.monotonic()))
            assert not ("id" in event and "method" in event), "unexpected second server form"
        replies = [event for event in app.received if event.get("id") == presentation_id and "method" not in event]
        assert len(replies) == 1 and replies[0].get("error") is None
        assert replies[0]["result"]["isError"] is False, replies[0]
        post_answer = []
        next_proposal = None
        cleanup_action = None
        due = time.monotonic() + 16
        while time.monotonic() < due:
            current = call("get_task", {"run_id": run_id})
            assert current["result"]["run_id"] == run_id
            post_answer.append(current)
            if current["pending_proposal"] is not None:
                next_proposal = current["pending_proposal"]
                assert next_proposal["run_id"] == run_id and next_proposal["action_ordinal"] > original["action_ordinal"]
                assert next_proposal["proposal_id"] != original["proposal_id"] and next_proposal["digest"] != original["digest"]
                cleanup_action = "cancel_unpresented_fresh_proposal"
                call("cancel_task", {"run_id": run_id})
                break
            if current["result"]["terminal"] not in {"queued", "running", "awaiting_human_admission"}:
                break
            time.sleep(0.05)
        due = time.monotonic() + 12
        while time.monotonic() < due:
            current = call("get_task", {"run_id": run_id})
            if current["result"]["terminal"] not in {"queued", "running", "awaiting_human_admission"} and "total" in current["result"]["timings"] and not profile.exists() and not chrome_pids(profile):
                break
            time.sleep(0.05)
        final = current
        save(OUT / "terminal.json", {"initial": initial, "original_proposal": original,
            "form_request": form_request, "oracle_before_answer": before_answer,
            "fixture_consent": grant, "subsequent_proposal": next_proposal,
            "post_answer_snapshots": post_answer, "final_snapshot": final})
        stale_reply = call("present_admission", binding, expected_error="presentation_resolved")
        stable = call("get_task", {"run_id": run_id}) == final
        presentation_replies = [event for event in app.received if event.get("id") == presentation_id and "method" not in event]
        assert len(presentation_replies) == 1
        closed = not profile.exists() and not chrome_pids(profile)
        value = final["result"]
        evidence = value["evidence"]
        stale_lines = [line for line in evidence if line.startswith("browser:stage=action_approval ") and any(code in line for code in ("code=target_semantics_changed", "code=target_unavailable", "code=document_changed"))]
        return {
            "thread_id": thread_id, "run_id": run_id, "request": request,
            "initial_snapshot": initial, "original_proposal": original,
            "form_request": form_request, "form_received_at": form_received_at,
            "oracle_before_answer": before_answer, "grant_sent_at": grant_sent_at,
            "private_endpoint": endpoint, "dom_observer_before": dom_before, "dom_observer_after": dom_after,
            "fixture_consent": grant, "consent_source": "AUTOMATED_FIXTURE_CONSENT",
            "presentation_reply": presentation_replies[0], "subsequent_proposal": next_proposal,
            "cleanup_action": cleanup_action, "final_snapshot": final,
            "stale_presentation": stale_reply, "same_run_stable": stable,
            "stale_confirmation_rejected": bool(stale_lines), "stale_diagnostics": stale_lines,
            "reobserve_count": evidence.count("recovery:observe_and_repropose"),
            "fixture_oracle": server.oracle(), "start_task_calls": used.count("start_task"),
            "forms_received": sum(event.get("method") == "mcpServer/elicitation/request" for event in app.received),
            "fixture_consent_responses": 1,
            "owned_chrome_pid": pid, "owned_browser_and_profile_closed": closed,
            "physical_cdp_input_command_count": None, "model_turns_started": 0,
            "human_form_responses_sent": 0, "external_provider_calls": 0, "paid_calls": 0,
            "app_server_received_messages": app.received,
        }
    finally:
        if not closed and app.proc.poll() is None:
            call("cancel_task", {"run_id": run_id})
            cleanup_due = time.monotonic() + 12
            while time.monotonic() < cleanup_due:
                current = call("get_task", {"run_id": run_id})
                terminal = current["result"]["terminal"] not in {"running", "queued", "awaiting_human_admission"}
                closed = (profile is None or not profile.exists() and not chrome_pids(profile))
                if terminal and "total" in current["result"]["timings"] and closed:
                    break
                time.sleep(0.05)
            save(OUT / "failure-cleanup.json", {"final_snapshot": current,
                "owned_browser_and_profile_closed": closed})
        save(OUT / "app-server-events.json", app.received)
        save(OUT / "fixture-events.json", server.oracle())
        if not (OUT / "terminal.json").exists():
            save(OUT / "terminal.json", {"initial": initial,
                "original_proposal": original, "latest_snapshot": current})


def validate_receipt(receipt):
    assert receipt["source_commit"] == "aa87ece2878ded0b08362456d49e79d7a4ffd799"
    assert receipt["human_T16"] == "PENDING" and receipt["consent_source"] == "AUTOMATED_FIXTURE_CONSENT"
    proposal = receipt["original_proposal"]
    run_id = receipt["run_id"]
    assert proposal["run_id"] == run_id and proposal["action_ordinal"] == 1
    target = urlsplit(receipt["request"]["start_url"])
    assert target.scheme == "http" and target.hostname == "127.0.0.1" and target.path == "/calendar/"
    assert receipt["request"]["mode"] == "isolated"
    form = receipt["form_request"]
    params = form["params"]
    assert params["threadId"] == receipt["thread_id"] and params["serverName"] == "decision_browser" and params["mode"] == "form"
    displayed, _ = json.JSONDecoder().raw_decode(params["message"][params["message"].index("{"):])
    assert all(displayed[key] == proposal[key] for key in ("run_id", "proposal_id", "digest"))
    assert receipt["fixture_consent"] == {"id": form["id"], "result": {"action": "accept", "content": {"reviewed": True}}}
    before = receipt["oracle_before_answer"]
    mutation, = before["mutations"]
    assert mutation["generation"] == 1 and mutation["old_label"] == mutation["new_label"] == "Departure"
    assert mutation["old_disconnected"] is mutation["new_connected"] is mutation["same_outer_html"] is True
    assert receipt["form_received_at"] <= before["dom_baseline_observed_at"] <= mutation["acknowledged_at"] <= receipt["grant_sent_at"] < proposal["expires_at"]
    assert before["effects"] == before["errors"] == []
    prior = receipt["dom_observer_before"]
    after = receipt["dom_observer_after"]
    assert prior["status"] == after["status"] == "OBSERVED_PRIVATE_CALENDAR_DOM"
    assert prior["generation"] == 0 and after["generation"] == 1
    assert prior["target_id"] == after["target_id"] and prior["endpoint_sha256"] == after["endpoint_sha256"]
    assert prior["target_url"] == after["target_url"] == receipt["request"]["start_url"]
    assert prior["backend_node_id"] != after["backend_node_id"]
    assert prior["button_outer_html"] == after["button_outer_html"]
    assert after["old_disconnected"] and after["new_connected"] and after["same_outer_html"]
    assert mutation["observation_source"] == "read_only_private_dom"
    allowed = {"DOM.getDocument", "DOM.querySelector", "DOM.describeNode", "DOM.getOuterHTML"}
    for observation in [prior, after]:
        assert observation["commands"] and set(observation["commands"]) <= allowed
        assert observation["read_only_methods"] is True
        assert observation["added_input_commands"] == observation["dom_mutation_commands"] == 0
    assert receipt["form_received_at"] <= prior["observed_at"] <= after["observed_at"] <= receipt["grant_sent_at"]
    result = receipt["final_snapshot"]["result"]
    assert result["run_id"] == run_id and result["usage"]["steps"] == 0 and result["artifact_ids"] == []
    assert result["terminal"] not in {"verified", "running", "queued", "awaiting_human_admission"}
    assert receipt["final_snapshot"]["pending_proposal"] is None
    assert receipt["fixture_oracle"]["effects"] == receipt["fixture_oracle"]["errors"] == []
    assert receipt["fixture_oracle"]["mutations"] == before["mutations"]
    stale_lines = [line for line in result["evidence"] if line.startswith("browser:stage=action_approval ")
                   and any(code in line for code in ("code=target_semantics_changed", "code=target_unavailable", "code=document_changed"))]
    assert receipt["stale_confirmation_rejected"] and receipt["stale_diagnostics"] == stale_lines and stale_lines
    assert receipt["reobserve_count"] == result["evidence"].count("recovery:observe_and_repropose")
    assert receipt["reobserve_count"] in (0, 1)
    if receipt["subsequent_proposal"] is not None:
        renewed = receipt["subsequent_proposal"]
        assert renewed["run_id"] == run_id and renewed["action_ordinal"] > 1
        assert renewed["proposal_id"] != proposal["proposal_id"] and renewed["digest"] != proposal["digest"]
        assert receipt["cleanup_action"] == "cancel_unpresented_fresh_proposal"
    assert receipt["start_task_calls"] == receipt["forms_received"] == receipt["fixture_consent_responses"] == 1
    assert receipt["same_run_stable"] and receipt["stale_presentation"]["error"] == "presentation_resolved"
    assert receipt["owned_browser_and_profile_closed"] and receipt["physical_cdp_input_command_count"] is None
    assert receipt["model_turns_started"] == receipt["human_form_responses_sent"] == receipt["external_provider_calls"] == receipt["paid_calls"] == 0


def main():
    calendar = runpy.run_path(str(HERE / "calendar-form-probe.py"))
    probe = calendar["PROBE"]
    assert probe["SOURCE"] == "aa87ece2878ded0b08362456d49e79d7a4ffd799"
    OUT.mkdir(mode=0o700, parents=True, exist_ok=True)
    assert not (OUT / "stale.json").exists()
    save(OUT / "fixture-source.json", {"sha256": hashlib.sha256(PAGE).hexdigest(), "variant": "owned_calendar_timer_rerender_v2"})
    (OUT / "fixture.html").write_bytes(PAGE)
    receipt = None
    try:
        with tempfile.TemporaryDirectory(prefix="stale-provider-", dir=probe["SCRATCH"]) as temporary:
            with fixture() as server:
                profile = Path(temporary) / "provider.json"
                profile.write_text(json.dumps({"version": 1, "provider": "local", "model": "nimble-latest", "endpoint": server.origin + "/v1/systemone"}))
                profile.chmod(0o600)
                with probe["installed_candidate"](profile) as (codex, project, env, expected):
                    version = probe["command"]([codex, "--version"], project, env).strip()
                    assert version == "codex-cli 0.175.0"
                    observed, _ = probe["verify_app_server"](codex, project, env, expected,
                        lambda app, thread, capability: exercise(app, thread, capability, server, Path(env["TMPDIR"]), calendar["wait_for_form"]))
                    receipt = {"schema_version": 1, "source_commit": probe["SOURCE"],
                        "source_tree": "7b18e392343d29fada3923189b6623b280e08cb1",
                        "archive_sha256": probe["ARCHIVE_SHA"], "registered_binary_sha256": probe["BINARY_SHA"],
                        "codex_version": version, "codex_binary_sha256": probe["sha"](Path(codex).resolve()),
                        "fixture_sha256": hashlib.sha256(PAGE).hexdigest(), "human_T16": "PENDING", **observed}
        validate_receipt(receipt)
        receipt["status"] = "PASS_NATIVE_CODEX_STALE_FIXTURE_TARGET_REJECTED"
        save(OUT / "stale.json", receipt)
        print(json.dumps({"status": receipt["status"], "run_id": receipt["run_id"],
            "terminal": receipt["final_snapshot"]["result"]["terminal"],
            "reason": receipt["final_snapshot"]["result"]["reason"],
            "subsequent_proposal": receipt["subsequent_proposal"] is not None}), flush=True)
        return 0
    except Exception as error:
        save(OUT / "stale.json", {"status": "INCOMPLETE", "source_commit": probe["SOURCE"],
            "error_class": type(error).__name__, "error": str(error)[:1200],
            "observed_receipt": receipt, "human_T16": "PENDING"})
        raise


if __name__ == "__main__":
    raise SystemExit(main())
