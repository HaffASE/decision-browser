"""Local T19 envelope, with an original deadline shared by both client adapters.

The meter counts local handler admissions. The owned-child boundary measures
actual elapsed time. Browser dispatch and upstream forwarding need their own
native integration proof.
"""
import copy
import hashlib
import importlib.util
import math
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time


HERE = Path(__file__).resolve().parent
METER_PATH = HERE / "wire_limiter.py"
METER_SHA256 = "3b98cae960cb0647602ef23625eeae114662278cc688c87f995487352215c8e4"
if hashlib.sha256(METER_PATH.read_bytes()).hexdigest() != METER_SHA256:
    raise RuntimeError("The original meter source changed")
spec = importlib.util.spec_from_file_location("t19_original_wire_meter", METER_PATH)
meter_module = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = meter_module
spec.loader.exec_module(meter_module)


class DeadlineElapsed(RuntimeError):
    def __init__(self, stage, elapsed_seconds):
        self.stage = stage
        self.elapsed_seconds = elapsed_seconds
        super().__init__("Original deadline elapsed during " + stage)


class AdmissionDenied(RuntimeError):
    def __init__(self, reservation):
        self.reservation = reservation
        super().__init__("Local request denied: " + reservation["outcome"])


class OwnedChildFailure(RuntimeError):
    def __init__(self, result):
        self.result = result
        super().__init__("Owned child execution failed after scoped cleanup")


class OuterDeadline:
    """Create before start_task or browser_open and retain for the whole attempt."""

    def __init__(self, seconds=75.0, clock=time.monotonic):
        if isinstance(seconds, bool) or not isinstance(seconds, (int, float)):
            raise ValueError("A finite positive duration is required")
        if not math.isfinite(seconds) or seconds <= 0:
            raise ValueError("A finite positive duration is required")
        self.seconds = float(seconds)
        self.clock = clock
        self.started_at = clock()
        self.events = []
        self.lock = threading.Lock()

    def elapsed(self):
        return self.clock() - self.started_at

    def remaining(self):
        return max(0.0, self.seconds - self.elapsed())

    def require_open(self, stage):
        elapsed = self.elapsed()
        if elapsed >= self.seconds:
            raise DeadlineElapsed(stage, elapsed)
        return elapsed

    def accept_terminal(self, original):
        """Retain every observed terminal and refuse late acceptance."""
        retained = copy.deepcopy(original)
        with self.lock:
            elapsed = self.elapsed()
            event = {"stage": "terminal", "elapsed_seconds": elapsed,
                     "original": retained, "accepted": elapsed < self.seconds}
            self.events.append(event)
            if not event["accepted"]:
                raise DeadlineElapsed("terminal", elapsed)
            return original


class LocalResponseGate:
    """One reservation for each actual local request body, including retries."""

    def __init__(self, deadline, attempts=12, request_bytes=131072):
        self.deadline = deadline
        self.meter = meter_module.LoopbackMeter(
            meter_module.Limits(attempts, request_bytes, deadline.seconds),
            deadline.started_at, clock=deadline.clock)
        self.responses = []
        self.lock = threading.Lock()

    def call(self, body, handler):
        if not isinstance(body, bytes):
            raise ValueError("Exact request body bytes are required")
        reserved = self.meter.reserve(len(body))
        if reserved["outcome"] != "admitted":
            raise AdmissionDenied(reserved)
        self.deadline.require_open("before_local_handler")
        response = handler(body)
        with self.lock:
            elapsed = self.deadline.elapsed()
            event = {"incoming_ordinal": reserved["incoming_ordinal"],
                     "elapsed_seconds": elapsed, "released_to_caller": elapsed < self.deadline.seconds}
            self.responses.append(event)
            if not event["released_to_caller"]:
                raise DeadlineElapsed("local_response", elapsed)
            return response

    def snapshot(self):
        with self.lock:
            responses = [dict(row) for row in self.responses]
        return {"requests": self.meter.snapshot(), "responses": responses}


def captured(stream, maximum=131072):
    stream.seek(0)
    retained = stream.read(maximum)
    overflow = stream.read(1)
    return {"text": retained.decode(errors="replace"), "truncated": bool(overflow)}


def run_owned_child(command, environment, cwd, deadline, cleanup_seconds=2.0):
    """Run one direct child under the original deadline and reap its own handle.

    The caller supplies a scoped explicit environment. This function neither
    enumerates other processes nor terminates an ambient process group.
    """
    if not environment or not isinstance(environment, dict):
        raise ValueError("An explicit child environment is required")
    if not math.isfinite(cleanup_seconds) or cleanup_seconds <= 0:
        raise ValueError("A finite positive cleanup allowance is required")
    deadline.require_open("before_child_launch")
    with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        process = subprocess.Popen(command, env=dict(environment), cwd=cwd,
                                   stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr,
                                   start_new_session=True)
        pid = process.pid
        observed_before_cleanup = None
        outcome = "deadline_elapsed_pending_child"
        execution_error = None
        try:
            try:
                observed_before_cleanup = process.wait(timeout=deadline.remaining())
                deadline.accept_terminal({"child_returncode": observed_before_cleanup})
                outcome = "child_completed_within_deadline"
            except (subprocess.TimeoutExpired, DeadlineElapsed):
                pass
            except Exception as error:
                execution_error = error
                outcome = "execution_exception_before_terminal"
        finally:
            cleanup_started = time.monotonic()
            signals = []
            if process.poll() is None:
                process.terminate()
                signals.append("terminate_owned_direct_child")
                try:
                    process.wait(timeout=cleanup_seconds)
                except subprocess.TimeoutExpired:
                    process.kill()
                    signals.append("kill_owned_direct_child")
                    process.wait(timeout=cleanup_seconds)
        result = {"outcome": outcome, "owned_pid": pid,
                  "original_child_returncode_before_cleanup": observed_before_cleanup,
                  "final_child_returncode": process.returncode,
                  "elapsed_seconds": deadline.elapsed(),
                  "cleanup_elapsed_seconds": time.monotonic() - cleanup_started,
                  "cleanup_signals": signals, "owned_direct_child_reaped": process.poll() is not None,
                  "descendant_cleanup_verified": False,
                  "stdout": captured(stdout), "stderr": captured(stderr)}
        if execution_error is not None:
            result["execution_error_type"] = type(execution_error).__name__
            raise OwnedChildFailure(result) from execution_error
        return result
