#!/usr/bin/env python3
"""Offline-only replay tests. Never instantiate the actual Session or HTTP server."""

from contextlib import ExitStack, chdir
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent


def forbidden(*args, **kwargs):
    raise RuntimeError("offline case test forbids native/network/provider/process")


class BlockedPopen(subprocess.Popen):
    def __new__(cls, *args, **kwargs):
        return forbidden()


class Fixture:
    def __init__(self, boundary):
        self.boundary = boundary
        self.start_url = "http://127.0.0.1:49123/page/0"
        self.target_url = "http://127.0.0.1:49123/page/" + ("7" if boundary else "2")
        self.events, self.gets, self.realms = [], {}, []

    def commit(self, number):
        key = str(number)
        status = 503 if self.boundary and self.gets.get(key, 0) == 0 else 200
        self.gets[key] = self.gets.get(key, 0) + 1
        self.events.append({"seq": len(self.events) + 1, "method": "GET", "page": number,
                            "path": "/page/" + key, "status": status, "completed": True})
        return status

    def snapshot(self):
        return json.loads(json.dumps({"events": self.events, "page_gets": self.gets, "post_requests": 0}))

    def before_close(self, session):
        self.realms.append(session.number)


class InertSession:
    max_elements = 100
    preview = None

    def __init__(self, fixture, fail_act=False):
        self.fixture, self.number, self.status, self.fail_act = fixture, 0, None, fail_act

    def open(self, url):
        assert url == self.fixture.start_url
        self.status = self.fixture.commit(0)
        return self.observe()

    def observe(self, *args):
        label = "Continue"
        final = not self.fixture.boundary and self.number == 2
        text = "Ready complete" if final else ("503 Service Unavailable" if self.status == 503 else "Numbered page")
        text += " Owned inert numbered-page fixture material for a harmless navigation check." * 4
        ref = "e" + str(self.number)
        return {"url": "http://127.0.0.1:49123/page/" + str(self.number), "title": "Numbered page " + str(self.number),
                "text": text, "http_status": self.status,
                "elements": [] if final else [{"node": 1, "ref": ref, "role": "link", "label": label}],
                "actions": [] if final else [{"node": 1, "id": ref, "kind": "click", "role": "link", "label": label}]}

    def reload(self, *args):
        self.status = self.fixture.commit(self.number)
        return self.observe()

    def act(self, *args, **kwargs):
        if self.fail_act:
            raise cases.JevRaError("inert_original_native_failure")
        self.number += 1
        self.status = self.fixture.commit(self.number)

    def close(self):
        pass


class Tests(unittest.TestCase):
    def replay(self, kind, fail_act=False):
        fixture = Fixture(kind == "metered_boundary")
        config = Config(endpoint="http://127.0.0.1:1/refuser", model="synthetic", budgets=Budgets(max_steps=24, max_decisions=12, timeout_s=75))
        with tempfile.TemporaryDirectory() as temporary:
            with patch.object(agent, "store_run", return_value=None), patch.object(agent.time, "sleep", return_value=None):
                result = cases._run_case(kind, session_factory=lambda config: InertSession(fixture, fail_act), fixture=fixture,
                                         config=config, evidence_dir=Path(temporary).resolve() / "new", require_native=False)
            assert json.loads((Path(temporary) / "new/case.json").read_text()) == result
        return result

    def test_all_three_inert_paths_satisfy_case_logic(self):
        for kind in cases.KINDS:
            with self.subTest(kind=kind):
                result = self.replay(kind)
                assert result["status"] == "OFFLINE_CASE_LOGIC_REPLAY"
                assert all(result["assertions"].values()), result["assertions"]

    def test_boundary_rejects_next_delegate_and_no_later_effect(self):
        result = self.replay("metered_boundary")
        assert result["gate_snapshot"]["started"] == 24
        assert result["native_session_calls"]["counts"] == {"open": 1, "act": 6, "reload": 18, "close": 1}
        assert result["fixture_after"]["page_gets"]["6"] == 1
        assert "7" not in result["fixture_after"]["page_gets"]
        assert result["fixture_after_run"] == result["fixture_after"]
        assert len(result["native_session_calls"]["faults"]) == 12
        assert result["native_mcp_error"]["actual_native_mcp_tool_error"]
        assert result["native_result"] is None

    def test_below_comparator_keeps_semantics_and_rejects_difference(self):
        stock, metered = self.replay("stock_below"), self.replay("metered_below")
        # Synthetic status assignment is only a comparator unit fixture, never native evidence.
        stock["status"] = metered["status"] = "PASS_NATIVE_DIAGNOSTIC_CASE"
        assert cases.compare_below(stock, metered)["status"] == "PASS_NATIVE_DIAGNOSTIC_COMPARISON"
        metered["native_result"]["reason"] = "changed"
        assert cases.compare_below(stock, metered)["status"] == "FAIL_NATIVE_DIAGNOSTIC_COMPARISON"

    def test_fixture_oracle_detects_missing_post_or_later_effect(self):
        result = self.replay("metered_boundary")
        after = result["fixture_after"]
        after["post_requests"] = 1
        assert not cases.fixture_checks(result["fixture_before"], after, True)["no_post"]
        after["post_requests"] = 0
        after["events"][-1]["completed"] = False
        assert not cases.fixture_checks(result["fixture_before"], after, True)["all_document_responses_completed"]

    def test_original_error_does_not_become_gate_stop(self):
        result = self.replay("metered_below", fail_act=True)
        assert not all(result["assertions"].values())
        assert "inert_original_native_failure" in result["native_mcp_error"]["message"]
        assert result["gate_snapshot"]["stop_reason"] is None
        assert result["native_result"] is None

    def test_gate_pin_rejects_replacement(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "bad.py"
            path.write_text("raise RuntimeError('must not execute')")
            with self.assertRaisesRegex(ValueError, "exact sealed"):
                cases.load_gate(path)

    def test_public_native_api_never_labels_a_fake_delegate_pass(self):
        fixture = Fixture(False)
        config = Config(budgets=Budgets(max_steps=24, max_decisions=12, timeout_s=75))
        with tempfile.TemporaryDirectory() as temporary:
            result = cases.run_case("stock_below", session_factory=lambda config: InertSession(fixture), fixture=fixture,
                                    config=config, evidence_dir=Path(temporary).resolve() / "new")
        assert result["status"] == "FAIL_NATIVE_DIAGNOSTIC_CASE"
        assert result["native_mcp_error"]["type"] == "UnexpectedToolError"
        assert result["native_mcp_error"]["actual_native_mcp_tool_error"] is True
        assert result["native_result"] is None and fixture.events == []


def main():
    with tempfile.TemporaryDirectory(prefix="native-case-offline-") as temporary:
        environment = {"HOME": temporary, "XDG_CONFIG_HOME": temporary, "BH_HOME": temporary,
                       "BH_AGENT_WORKSPACE": temporary, "PYTHONDONTWRITEBYTECODE": "1"}
        with ExitStack() as stack, chdir(temporary), patch.dict(os.environ, environment, clear=True):
            for name in ("connect", "connect_ex", "bind", "listen", "sendto"):
                stack.enter_context(patch.object(socket.socket, name, forbidden))
            for name in ("create_connection", "getaddrinfo"):
                stack.enter_context(patch.object(socket, name, forbidden))
            stack.enter_context(patch.object(subprocess, "Popen", BlockedPopen))
            for name in ("system", "fork", "forkpty", "posix_spawn", "posix_spawnp", "execv", "execve", "execvp", "execvpe"):
                if hasattr(os, name):
                    stack.enter_context(patch.object(os, name, forbidden))
            global cases, Config, Budgets, agent
            spec = importlib.util.spec_from_file_location("native_cases_offline_test", HERE / "native_cases.py")
            cases = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(cases)
            from jev_ra.config import Config, Budgets
            import jev_ra.agent as agent
            stack.enter_context(patch.object(cases.DecisionClient, "post", forbidden))
            stack.enter_context(patch.object(cases.Session, "__init__", forbidden))
            result = unittest.TextTestRunner(verbosity=2).run(unittest.defaultTestLoader.loadTestsFromTestCase(Tests))
    print(json.dumps({"status": "PASS_OFFLINE_CASE_LOGIC_ONLY" if result.wasSuccessful() else "FAIL_OFFLINE_CASE_LOGIC",
                      "tests_run": result.testsRun, "failures": len(result.failures), "errors": len(result.errors),
                      "real_browsers": 0, "real_http": 0, "provider_calls": 0,
                      "gate_copy_sha256": hashlib.sha256((HERE / "step_gate_v5.py").read_bytes()).hexdigest()}, indent=2))
    return 0 if result.wasSuccessful() else 1


if __name__ == "__main__":
    sys.exit(main())
