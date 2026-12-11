"""Offline regressions for the shared native-case adapter and frozen fixture."""
import ast
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import unittest

from db_support import LIMITS, SOURCE, TREE
from fixture_logic import offered_response
from native_case import Fixture, NativeCase, ResponsePlan


ROOT = Path(__file__).resolve().parent


@dataclass
class Reply:
    status: int
    body: bytes
    headers: dict


class FakeGate:
    endpoint = "http://127.0.0.1:1/v1/systemone"

    def __init__(self):
        self.starts = 0

    def start(self):
        self.starts += 1
        if self.starts != 1:
            raise ValueError("attempt already started")
        return 12.75


def request(number=0):
    path = "/start" if number == 0 else f"/page/{number}"
    return {"model": "t19-owned-wire-cap", "state": {"page": {"url": "http://127.0.0.1:1" + path,
            "text": "Checkpoint " + str(number)}},
            "questions": {"operation": {"type": "choice", "criteria": {"CLICK": "click", "DONE": "done"}},
                          "click_target": {"type": "choice", "criteria": {"e1": f"[e1] link Continue to checkpoint {number + 1}"}}}}


def source_segments(text):
    lines = text.splitlines(keepends=True)
    result = {}
    for node in ast.parse(text).body:
        if not isinstance(node, (ast.FunctionDef, ast.ClassDef)):
            continue
        first = min([node.lineno, *[item.lineno for item in node.decorator_list]])
        result[node.name] = "".join(lines[first - 1:node.end_lineno]).encode()
    return result


class NativePacketTests(unittest.TestCase):
    def test_same_original_start_is_delegated_once(self):
        fixture = type("Owned", (), {"base_url": "http://127.0.0.1:2", "fixture_url": "http://127.0.0.1:2/start"})()
        gate = FakeGate()
        case = NativeCase(fixture, gate)
        self.assertEqual(case.start(), 12.75)
        self.assertEqual(case.provider_url, gate.endpoint)
        self.assertEqual(case.fixture_url, fixture.fixture_url)
        with self.assertRaises(ValueError):
            case.start()

    def test_exact_original_limits_and_source(self):
        self.assertEqual(LIMITS, {"max_steps": 24, "max_provider_calls": 12, "max_seconds": 75, "max_input_bytes": 131072})
        self.assertEqual(SOURCE, "818cff58f1db11a4ad80440168cd6987c4cea61c")
        self.assertEqual(TREE, "a83a674f10d9f9527a5e733b73ace7a9232b3787")

    def test_unchanged_mcp_and_observer_sources(self):
        manifest = json.loads((ROOT / "original-function-provenance.json").read_bytes())
        for name in ("db_mcp.py", "jev_mcp.py", "db_observer.py", "wire_limiter.py"):
            self.assertEqual(hashlib.sha256((ROOT / name).read_bytes()).hexdigest(), manifest[name]["source_sha256"])

    def test_native_wire_and_clock_source_segments_preserved(self):
        manifest = json.loads((ROOT / "original-function-provenance.json").read_bytes())
        for name in ("db_probe.py", "jev_probe.py"):
            functions = source_segments((ROOT / name).read_text())
            for key in ("run_wire", "OriginalWindow", "raw_tool", "decoded_tool", "owned"):
                expected = manifest[name + "::" + key]
                self.assertEqual(expected["segment_format"],
                                 "inclusive_lines_with_earliest_decorator_and_final_newline")
                self.assertEqual(hashlib.sha256(functions[key]).hexdigest(),
                                 expected["source_segment_sha256"])

    def test_altered_function_body_and_removed_decorator_rejected(self):
        manifest = json.loads((ROOT / "original-function-provenance.json").read_bytes())
        original = (ROOT / "jev_probe.py").read_text()
        method = source_segments(original)["run_wire"].decode()
        changed_method = method.replace("case.start()", "case.start() + 1", 1)
        self.assertNotEqual(method, changed_method)
        changed = source_segments(original.replace(method, changed_method, 1))
        self.assertNotEqual(hashlib.sha256(changed["run_wire"]).hexdigest(),
                            manifest["jev_probe.py::run_wire"]["source_segment_sha256"])
        changed = source_segments(original.replace("@contextmanager\n", "", 1))
        self.assertNotEqual(hashlib.sha256(changed["owned"]).hexdigest(),
                            manifest["jev_probe.py::owned"]["source_segment_sha256"])

    def test_fixture_has_two_real_numbered_links_in_alternating_order(self):
        fixture = Fixture("attempts")
        for number in range(20):
            page = fixture.page(number).decode()
            forward = page.index(f'Continue to checkpoint {number + 1}')
            previous = page.index(f'Previous checkpoint {number - 1}') if number else page.index("Checkpoint 0 overview")
            self.assertEqual(forward < previous, number % 2 == 0)
            self.assertNotIn("onclick", page)
            self.assertNotIn("<script", page)

    def test_responder_uses_actual_offered_forward_choice(self):
        self.assertEqual(offered_response("jev", request(5))["answers"]["click_target"]["choice"], "e1")
        bad = request(5)
        bad["questions"]["click_target"]["criteria"] = {"e2": "[e2] link Previous checkpoint 4"}
        with self.assertRaises(ValueError):
            offered_response("jev", bad)

    def test_transient_errors_are_per_exact_body_and_never_refund(self):
        plan = ResponsePlan("jev", "attempts", Reply)
        first = json.dumps(request()).encode()
        second = json.dumps(request(1)).encode()
        self.assertEqual([plan(first).status, plan(first).status, plan(second).status], [503, 200, 503])

    def test_db_and_bytes_modes_keep_original_no_fault_response(self):
        db = request()
        db["state"]["page"] = {"page": db["state"]["page"]}
        db["questions"] = {"next_action": {"type": "choice", "criteria": {
            "c0": 'Click "Continue to checkpoint 1"; path "/page/1"'}}}
        self.assertEqual(ResponsePlan("db", "attempts", Reply)(json.dumps(db).encode()).status, 200)
        self.assertEqual(ResponsePlan("jev", "bytes", Reply)(json.dumps(request()).encode()).status, 200)

    def test_invalid_request_stays_explicit(self):
        self.assertEqual(ResponsePlan("db", "bytes", Reply)(b"[]").status, 400)


if __name__ == "__main__":
    unittest.main(verbosity=2)
