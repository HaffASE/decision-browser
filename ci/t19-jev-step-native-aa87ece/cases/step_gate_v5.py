"""Diagnostic embedding for one initial open and one stock Jev run.

Only entry to Session.act and Session.reload consumes this prototype's 24 tokens.
This is a conservative begun-call definition, independent of native run.steps.
"""

import threading
import time

from jev_ra.errors import JevRaError
from jev_ra.mcp_server import Browser, build, build_server


class GateStop(JevRaError):
    next_step = "Inspect the retained diagnostic attempt; this attempt cannot be resumed."

    def __init__(self, reason):
        self.reason = reason
        super().__init__("t19_step_gate:" + reason)


class StartedBudget:
    def __init__(self, attempt_id, clock=time.monotonic):
        if not isinstance(attempt_id, str) or not attempt_id or len(attempt_id) > 128:
            raise ValueError("bounded attempt identity required")
        self.attempt_id = attempt_id
        self.clock = clock
        self.started_at = clock()
        self.deadline = self.started_at + 75.0
        self.lock = threading.Lock()
        self.state = "setup"
        self.session_claimed = False
        self.open_started = False
        self.setup_ready = False
        self.stop_reason = None
        self.terminal_reason = None
        self.records = []
        self.denials = []

    def _deny(self, reason):
        self.denials.append({"reason": reason, "elapsed_seconds": self.clock() - self.started_at})
        raise GateStop(reason)

    def _require_time(self):
        if self.clock() >= self.deadline:
            self.stop_reason = self.stop_reason or "deadline_elapsed"
            self._deny("deadline_elapsed")

    def claim_session(self):
        with self.lock:
            self._require_time()
            if self.state != "setup" or self.session_claimed:
                self._deny("session_already_claimed")
            self.session_claimed = True

    def initial_open(self, call, *args):
        with self.lock:
            self._require_time()
            if self.state != "setup" or not self.session_claimed or self.open_started:
                self._deny("initial_open_already_spent")
            self.open_started = True
        return call(*args)

    def begin_run(self):
        with self.lock:
            self._require_time()
            if self.state != "setup" or not self.setup_ready:
                self._deny("one_run_per_attempt")
            self.state = "running"

    def check_open(self):
        with self.lock:
            self._require_time()
            if self.state != "setup" or self.open_started:
                self._deny("initial_open_already_spent")

    def mark_setup_ready(self):
        with self.lock:
            self._require_time()
            if self.state != "setup" or not self.open_started:
                self._deny("invalid_setup_completion")
            self.setup_ready = True

    def check_observe(self):
        with self.lock:
            self._require_time()
            if self.state != "setup" or not self.setup_ready:
                self._deny("outside_setup_observation")

    def invoke(self, operation, call, *args, **kwargs):
        if operation not in ("act", "reload"):
            raise ValueError("unsupported counted operation")
        with self.lock:
            self._require_time()
            if self.state != "running":
                self._deny("attempt_not_running")
            if self.stop_reason is not None or len(self.records) >= 24:
                self.stop_reason = self.stop_reason or "steps_exhausted"
                self._deny(self.stop_reason)
            record = {"ordinal": len(self.records) + 1, "operation": operation,
                      "started_seconds": self.clock() - self.started_at, "outcome": "in_flight"}
            self.records.append(record)
        try:
            result = call(*args, **kwargs)
        except BaseException as error:
            with self.lock:
                record.update(outcome="exception", exception_type=type(error).__name__,
                              ended_seconds=self.clock() - self.started_at)
            raise
        with self.lock:
            record.update(outcome="returned", ended_seconds=self.clock() - self.started_at)
            if self.clock() >= self.deadline:
                self.stop_reason = "operation_completed_after_deadline"
                self._deny(self.stop_reason)
        return result

    def check_return(self):
        with self.lock:
            self._require_time()

    def finish(self, reason):
        with self.lock:
            if self.state != "closed":
                self.state = "closed"
                self.terminal_reason = reason

    def snapshot(self):
        with self.lock:
            return {"kind": "diagnostic-started-session-operations-v1", "attempt_id": self.attempt_id,
                    "limit": 24, "deadline_seconds": 75, "state": self.state,
                    "initial_open_started": self.open_started, "setup_ready": self.setup_ready,
                    "counted_operations": ["Session.act", "Session.reload"],
                    "started": len(self.records), "records": [dict(row) for row in self.records],
                    "denials": [dict(row) for row in self.denials], "stop_reason": self.stop_reason,
                    "terminal_reason": self.terminal_reason,
                    "physical_mid_operation_deadline_cutoff_proven": False,
                    "common_db_jev_step_parity_proven": False, "scored_t19_pairs": 0}


class MeteredSession:
    def __init__(self, delegate, budget):
        self.delegate = delegate
        self.budget = budget

    @property
    def max_elements(self):
        return self.delegate.max_elements

    @property
    def preview(self):
        return self.delegate.preview

    @preview.setter
    def preview(self, value):
        self.delegate.preview = value

    def open(self, url):
        return self.budget.initial_open(self.delegate.open, url)

    def observe(self, *args, **kwargs):
        return self.delegate.observe(*args, **kwargs)

    def act(self, *args, **kwargs):
        return self.budget.invoke("act", self.delegate.act, *args, **kwargs)

    def reload(self, *args, **kwargs):
        return self.budget.invoke("reload", self.delegate.reload, *args, **kwargs)

    def close(self):
        return self.delegate.close()


class DiagnosticHost:
    """In-process public MCP API only; no server or browser is launched here."""

    def __init__(self, attempt_id, session_factory, config, decide, clock=time.monotonic):
        if (config.budgets.max_steps, config.budgets.max_decisions, config.budgets.timeout_s) != (24, 12, 75):
            raise ValueError("diagnostic requires stock native configuration 24/12/75")
        self.budget = StartedBudget(attempt_id, clock)
        self.call_lock = threading.Lock()

        def factory(profile=None):
            self.budget.claim_session()
            return MeteredSession(build(session_factory, profile), self.budget)

        self.browser = Browser(config=config, session_factory=factory, decide=decide)
        self.server = build_server(self.browser)

    async def call_tool(self, name, arguments):
        if not self.call_lock.acquire(blocking=False):
            raise GateStop("concurrent_host_call")
        try:
            return await self._call_tool(name, arguments)
        finally:
            self.call_lock.release()

    async def _call_tool(self, name, arguments):
        if name not in ("browser_open", "browser_run", "browser_observe", "browser_close"):
            raise GateStop("outside_one_run_protocol")
        if name == "browser_run":
            if arguments.get("max_steps", 24) != 24:
                raise GateStop("native_step_configuration_changed")
            self.budget.begin_run()
            terminal = "native_mcp_exception"
            try:
                result = await self.server.call_tool(name, arguments)
                self.budget.check_return()
                terminal = "native_mcp_return"
                return result
            finally:
                self.budget.finish(terminal)
        if name == "browser_open":
            self.budget.check_open()
            try:
                result = await self.server.call_tool(name, arguments)
                self.budget.check_return()
                self.budget.mark_setup_ready()
                return result
            except BaseException:
                self.budget.finish("initial_open_exception")
                raise
        if name == "browser_close":
            try:
                return await self.server.call_tool(name, arguments)
            finally:
                self.budget.finish("host_close")
        self.budget.check_observe()
        return await self.server.call_tool(name, arguments)

    def close(self):
        if not self.call_lock.acquire(blocking=False):
            raise GateStop("concurrent_host_call")
        try:
            self.browser.close()
        finally:
            self.budget.finish("host_close")
            self.call_lock.release()
