"""Bounded case logic. The caller owns native venue, factory and fixture lifecycle."""

import asyncio
import hashlib
import importlib.util
import json
from pathlib import Path
import threading
import time
from types import SimpleNamespace
from urllib.parse import urlsplit

from jev_ra.bench.scripted import scripted
from jev_ra.browser.session import Session
from jev_ra.decide.client import DecisionClient
from jev_ra.errors import JevRaError, StalePage
from jev_ra.mcp_server import Browser, build_server
from mcp.server.mcpserver.exceptions import ToolError

GATE_SHA256 = "4d179e8de2ad155ad75f168d77cea47ec62d4b84066d45b405c811695c969a49"
KINDS = ("stock_below", "metered_below", "metered_boundary")
TIMING_FIELDS = ("snapshot_ms", "actions_ms", "decide_ms", "act_ms", "wait_ms",
                 "overhead_ms", "total_ms", "latency_ms")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def load_gate(path=None):
    path = Path(path) if path else Path(__file__).with_name("step_gate_v5.py")
    if path.is_symlink() or digest(path.read_bytes()) != GATE_SHA256:
        raise ValueError("exact sealed v5 gate bytes required")
    spec = importlib.util.spec_from_file_location("jev_native_diagnostic_gate_v5", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def page_number(url, start_url):
    parsed, start = urlsplit(url), urlsplit(start_url)
    if parsed.scheme != "http" or parsed.hostname != "127.0.0.1" or parsed.netloc != start.netloc:
        raise ValueError("case requires its owned IPv4 loopback fixture")
    parts = parsed.path.split("/")
    if len(parts) != 3 or parts[1] != "page" or not parts[2].isdigit() or parsed.query or parsed.fragment:
        raise ValueError("only numbered fixture document routes are admitted")
    number = int(parts[2])
    if not 0 <= number <= 7:
        raise ValueError("fixture page out of range")
    return number


class SyntheticReplies:
    """Stateless page-based replies preserve ordinary speculative decision calls."""

    def __init__(self, config, start_url, target, clock=time.monotonic):
        self.config, self.start_url, self.target = config, start_url, target
        self.clock, self.started = clock, clock()
        self.lock = threading.Lock()
        self.requests = []
        self.failures = []

    def __call__(self, state, questions):
        with self.lock:
            number = page_number(state["page"]["url"], self.start_url)
            body = DecisionClient.build(SimpleNamespace(config=self.config, session_id="0" * 32), state, questions)
            raw = json.dumps(body, ensure_ascii=False, separators=(",", ":")).encode()
            if len(self.requests) >= 12 or sum(row["bytes"] for row in self.requests) + len(raw) > 131072:
                self.failures.append("synthetic_request_cap")
                raise JevRaError("preflight_synthetic_request_cap")
            if self.clock() - self.started >= 75:
                self.failures.append("synthetic_deadline")
                raise JevRaError("preflight_synthetic_deadline")
            row = {"ordinal": len(self.requests) + 1, "page": number,
                   "sha256": digest(raw), "bytes": len(raw), "reply_returned": False}
            self.requests.append(row)
            plan = [] if number >= self.target else [("CLICK", "Continue", None)]
            reply = scripted(plan)(state, questions)
            row["reply_returned"] = True
            return reply

    def snapshot(self):
        with self.lock:
            return {"requests": [dict(row) for row in self.requests],
                    "all_calls_admitted": len(self.requests),
                    "all_replies_returned": sum(row["reply_returned"] for row in self.requests),
                    "serialized_template_bytes": sum(row["bytes"] for row in self.requests),
                    "failures": list(self.failures), "real_http_requests": 0}


class NativeCalls:
    """Transparent observer, with a separately labelled post-reload stale fault."""

    def __init__(self, delegate, start_url, inject_stale=False, clock=time.monotonic):
        self.delegate, self.start_url = delegate, start_url
        self.inject_stale, self.clock = inject_stale, clock
        self.records, self.faults = [], []
        self.fault_counts = {}
        self.lock = threading.Lock()

    @property
    def max_elements(self):
        return self.delegate.max_elements

    @property
    def preview(self):
        return self.delegate.preview

    @preview.setter
    def preview(self, value):
        self.delegate.preview = value

    def invoke(self, operation, call, *args, **kwargs):
        with self.lock:
            row = {"ordinal": len(self.records) + 1, "operation": operation,
                   "started_monotonic": self.clock(), "outcome": "in_flight"}
            self.records.append(row)
        try:
            result = call(*args, **kwargs)
        except BaseException as error:
            row.update(outcome="native_exception", exception_type=type(error).__name__,
                       ended_monotonic=self.clock())
            raise
        row.update(outcome="native_returned", ended_monotonic=self.clock())
        return result

    def open(self, url):
        page_number(url, self.start_url)
        return self.invoke("open", self.delegate.open, url)

    def observe(self, *args, **kwargs):
        return self.delegate.observe(*args, **kwargs)

    def act(self, *args, **kwargs):
        return self.invoke("act", self.delegate.act, *args, **kwargs)

    def reload(self, *args, **kwargs):
        page = self.invoke("reload", self.delegate.reload, *args, **kwargs)
        number = page_number(page["url"], self.start_url)
        if self.inject_stale and self.fault_counts.get(number, 0) < 2:
            self.fault_counts[number] = self.fault_counts.get(number, 0) + 1
            self.faults.append({"page": number, "native_call_ordinal": len(self.records),
                                "kind": "injected_stale_after_successful_native_reload",
                                "native_reload_physically_returned": True})
            raise StalePage("Preflight fault injection after successful native reload")
        return page

    def close(self):
        return self.invoke("close", self.delegate.close)

    def snapshot(self):
        with self.lock:
            return {"records": [dict(row) for row in self.records], "faults": list(self.faults),
                    "counts": {name: sum(row["operation"] == name for row in self.records)
                               for name in ("open", "act", "reload", "close")}}


def unpack(result):
    return result.structured_content or json.loads(result.content[0].text)


def fixture_checks(before, after, boundary):
    events = after.get("events", [])
    expected = {str(n): 4 for n in range(6)} | {"6": 1} if boundary else {"0": 1, "1": 1, "2": 1}
    actual = {str(key): value for key, value in after.get("page_gets", {}).items() if value}
    checks = {"fresh_fixture": before.get("events") == [] and not any(before.get("page_gets", {}).values())
              and before.get("post_requests") == 0,
              "independent_document_count": len(events) == (25 if boundary else 3),
              "independent_page_counts": actual == expected,
              "no_post": after.get("post_requests") == 0 and all(row.get("method") == "GET" for row in events),
              "all_document_responses_completed": all(row.get("completed") is True for row in events),
              "document_sequence_unique": [row.get("seq") for row in events] == list(range(1, len(events) + 1))}
    statuses = {}
    for row in events:
        statuses.setdefault(str(row.get("page")), []).append(row.get("status"))
    checks["original_document_statuses"] = statuses == ({str(n): [503, 200, 200, 200] for n in range(6)} | {"6": [503]} if boundary else {str(n): [200] for n in range(3)})
    checks["exact_document_paths"] = all(row.get("path") == "/page/" + str(row.get("page")) for row in events)
    checks["exact_original_document_order"] = [row.get("page") for row in events] == ([n for n in range(6) for _ in range(4)] + [6] if boundary else [0, 1, 2])
    return checks


def run_case(kind, *, session_factory, fixture, config, evidence_dir, gate_path=None):
    """Run once in a caller-owned native process. Always retain the original outcome."""
    return _run_case(kind, session_factory=session_factory, fixture=fixture, config=config,
                     evidence_dir=evidence_dir, gate_path=gate_path, require_native=True)


def _run_case(kind, *, session_factory, fixture, config, evidence_dir, gate_path=None, require_native=True):
    if kind not in KINDS:
        raise ValueError("unknown case")
    if (config.budgets.max_steps, config.budgets.max_decisions, config.budgets.timeout_s) != (24, 12, 75) or config.api_key:
        raise ValueError("exact no-key native 24/12/75 config required")
    if page_number(fixture.start_url, fixture.start_url) != 0 or page_number(fixture.target_url, fixture.start_url) != (7 if kind == "metered_boundary" else 2):
        raise ValueError("fixture target mismatch")
    if not callable(getattr(fixture, "before_close", None)):
        raise ValueError("independent before_close realm observer required")
    evidence_dir = Path(evidence_dir)
    if not evidence_dir.is_absolute() or evidence_dir.is_symlink() or evidence_dir.exists():
        raise ValueError("new absolute evidence directory required")
    if not evidence_dir.parent.is_dir() or evidence_dir.parent.resolve() != evidence_dir.parent:
        raise ValueError("real existing evidence parent required")
    evidence_dir.mkdir()
    gate = load_gate(gate_path)
    boundary, metered = kind == "metered_boundary", kind != "stock_below"
    before = fixture.snapshot()
    decider = SyntheticReplies(config, fixture.start_url, 7 if boundary else 2)
    observed = []
    factory_types = []

    def factory(profile=None):
        if profile is not None or observed:
            raise JevRaError("preflight_one_fresh_default_session_only")
        raw = session_factory(config)
        factory_types.append(type(raw).__module__ + "." + type(raw).__qualname__)
        if require_native and type(raw) is not Session:
            raise TypeError("factory must return the original exact stock Session class")
        observer = NativeCalls(raw, fixture.start_url, inject_stale=boundary)
        observed.append(observer)
        return observer

    host = gate.DiagnosticHost(kind, factory, config, decider) if metered else None
    browser = host.browser if host else Browser(config=config, session_factory=factory, decide=decider)
    server = host.server if host else build_server(browser)
    caller = host.call_tool if host else server.call_tool
    original_result, original_error, cleanup_error, realm_error = None, None, None, None
    after_run = None
    native_prefetch = None
    started = host.budget.started_at if host else decider.started

    async def execute():
        nonlocal original_result, original_error, cleanup_error, realm_error, native_prefetch, after_run
        try:
            await caller("browser_open", {"url": fixture.start_url})
            native_prefetch = browser.agent().prefetch
            original_result = unpack(await caller("browser_run", {
                "goal": "Follow Continue to the numbered Ready complete destination.",
                "values": {}, "max_steps": 24}))
        except Exception as error:
            original_error = {"type": type(error).__name__, "message": str(error),
                              "actual_native_mcp_tool_error": isinstance(error, ToolError)}
        finally:
            after_run = fixture.snapshot()
            if observed:
                try:
                    fixture.before_close(observed[0].delegate)
                except Exception as error:
                    realm_error = {"type": type(error).__name__, "message": str(error)}
            try:
                await caller("browser_close", {})
            except Exception as error:
                cleanup_error = {"type": type(error).__name__, "message": str(error)}
                browser.close()
    asyncio.run(execute())
    elapsed = time.monotonic() - started
    after = fixture.snapshot()
    calls = observed[0].snapshot() if observed else {"counts": {}, "records": [], "faults": []}
    budget = host.budget.snapshot() if host else None
    replies = decider.snapshot()
    assertions = fixture_checks(before, after, boundary)
    assertions["no_later_fixture_effect_after_original_terminal"] = all(after_run.get(name) == after.get(name) for name in ("events", "page_gets", "post_requests"))
    assertions.update(default_prefetch_preserved=native_prefetch is True, one_session=len(observed) == 1,
                      one_native_open=calls["counts"].get("open") == 1,
                      one_native_close=calls["counts"].get("close") == 1,
                      no_cleanup_error=cleanup_error is None, independent_realm_observer_completed=realm_error is None and bool(observed),
                      returned_before_original_scope_deadline=elapsed < 75,
                      all_synthetic_reply_caps=len(replies["requests"]) <= 12 and replies["serialized_template_bytes"] <= 131072 and not replies["failures"],
                      every_native_delegate_returned=all(row["outcome"] == "native_returned" for row in calls["records"]))
    if boundary:
        assertions.update(no_native_result_invented=original_result is None,
                          exact_original_tool_error=bool(original_error and original_error["actual_native_mcp_tool_error"] and "t19_step_gate:steps_exhausted" in original_error["message"]),
                          gate_rejected_25=bool(budget and budget["started"] == 24 and budget["stop_reason"] == "steps_exhausted"),
                          gate_entry_scope_before_original_deadline=bool(budget and all(row["started_seconds"] < 75 for row in budget["records"])),
                          gate_attempt_closed=bool(budget and budget["state"] == "closed"),
                          native_delegate_starts_24=calls["counts"].get("act") == 6 and calls["counts"].get("reload") == 18,
                          twelve_explicit_post_reload_faults=len(calls["faults"]) == 12,
                          six_successful_clicks_source_bound_consumption=bool(budget and calls["counts"].get("act") == 6))
    else:
        assertions.update(native_done=bool(original_result and original_result["status"] == "done" and original_result["reason"] == "goal_achieved"),
                          no_original_error=original_error is None, exactly_two_native_acts=calls["counts"].get("act") == 2,
                          no_native_reload=calls["counts"].get("reload") == 0, no_faults=calls["faults"] == [],
                          native_steps_two=bool(original_result and len(original_result["steps"]) == 2),
                          native_target=bool(original_result and original_result["url"] == fixture.target_url))
        if metered:
            assertions["gate_charges_two"] = budget["started"] == 2 and budget["stop_reason"] is None
    report = {"status": ("PASS_NATIVE_DIAGNOSTIC_CASE" if all(assertions.values()) else "FAIL_NATIVE_DIAGNOSTIC_CASE") if require_native else "OFFLINE_CASE_LOGIC_REPLAY",
              "case_kind": kind, "assertions": assertions, "native_result": original_result,
              "native_mcp_error": original_error, "cleanup_error": cleanup_error, "realm_observer_error": realm_error,
              "gate_snapshot": budget, "native_session_calls": calls, "factory_types": factory_types,
              "fixture_before": before, "fixture_after_run": after_run, "fixture_after": after, "synthetic_reply_counts": replies,
              "native_default_prefetch": native_prefetch, "observed_elapsed_seconds": elapsed,
              "start_url": fixture.start_url, "target_url": fixture.target_url, "gate_sha256": GATE_SHA256,
              "scope": {"native_delegate_required": require_native, "fault_injection": boundary,
                        "fault_kind": "two stale exceptions after successful native reload per page" if boundary else None,
                        "physical_mid_operation_deadline_cutoff_proven": False,
                        "physical_reload_completion_distinct_from_injected_stale": True,
                        "successful_click_consumptions_source_derived": calls["counts"].get("act", 0),
                        "native_consumed_reply_counter_directly_available_after_tool_error": False,
                        "common_db_jev_parity_proven": False, "full_T19_proven": False,
                        "paid_or_scored_pairs": 0, "real_provider_calls": 0}}
    with (evidence_dir / "case.json").open("x") as output:
        json.dump(report, output, indent=2)
        output.write("\n")
    return report


def comparison_view(report):
    """Remove only declared scheduling/identity fields; preserve semantic result fields."""
    result = json.loads(json.dumps(report["native_result"]))
    if result is None:
        raise ValueError("native result missing")
    for name in ("run_id", "elapsed_ms", "speculations", "prefetched"):
        result.pop(name, None)
    for step in result["steps"]:
        for name in (*TIMING_FIELDS, "prefetched"):
            step.pop(name, None)
    origin = "http://" + urlsplit(report["start_url"]).netloc
    def normalize(value):
        if isinstance(value, str):
            return value.replace(origin, "http://owned-loopback")
        if isinstance(value, list):
            return [normalize(row) for row in value]
        if isinstance(value, dict):
            return {key: normalize(row) for key, row in value.items()}
        return value
    return normalize(result)


def compare_below(stock, metered):
    checks = {"stock_case_passed": stock["status"] == "PASS_NATIVE_DIAGNOSTIC_CASE",
              "metered_case_passed": metered["status"] == "PASS_NATIVE_DIAGNOSTIC_CASE",
              "exact_case_kinds": stock["case_kind"] == "stock_below" and metered["case_kind"] == "metered_below",
              "same_semantic_native_result": comparison_view(stock) == comparison_view(metered),
              "same_independent_page_effect_counts": stock["fixture_after"]["page_gets"] == metered["fixture_after"]["page_gets"]}
    return {"status": "PASS_NATIVE_DIAGNOSTIC_COMPARISON" if all(checks.values()) else "FAIL_NATIVE_DIAGNOSTIC_COMPARISON",
            "assertions": checks, "omitted_top_fields": ["run_id", "elapsed_ms", "speculations", "prefetched"],
            "omitted_step_fields": [*TIMING_FIELDS, "prefetched"], "normalized": "owned loopback origin only",
            "scope": "Native below-cap diagnostic parity only. No shared engine counter or full T19 claim."}
