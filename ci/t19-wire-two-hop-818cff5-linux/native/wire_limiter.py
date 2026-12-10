"""Local experimental meter. No forwarding, credentials, browser or provider code."""
from dataclasses import dataclass
import threading
import time


@dataclass(frozen=True)
class Limits:
    attempts: int
    request_bytes: int
    seconds: float

    def __post_init__(self):
        if self.attempts < 1 or self.request_bytes < 1 or self.seconds <= 0:
            raise ValueError("positive limits required")


class LoopbackMeter:
    """Reserve once per incoming body before calling a local model handler."""

    def __init__(self, limits, started_at, clock=time.monotonic):
        if started_at > clock():
            raise ValueError("start must precede the first browser operation")
        self.limits = limits
        self.started_at = started_at
        self.clock = clock
        self.lock = threading.Lock()
        self.events = []
        self.admitted = 0
        self.admitted_bytes = 0
        self.received_bytes = 0

    def reserve(self, request_bytes):
        if not isinstance(request_bytes, int) or isinstance(request_bytes, bool) or request_bytes < 0:
            raise ValueError("request body byte count required")
        with self.lock:
            elapsed = self.clock() - self.started_at
            self.received_bytes += request_bytes
            if elapsed >= self.limits.seconds:
                outcome = "deadline"
            elif self.admitted >= self.limits.attempts:
                outcome = "attempt_limit"
            elif self.admitted_bytes + request_bytes > self.limits.request_bytes:
                outcome = "byte_limit"
            else:
                outcome = "admitted"
                self.admitted += 1
                self.admitted_bytes += request_bytes
            event = {"incoming_ordinal": len(self.events) + 1, "request_bytes": request_bytes,
                     "elapsed_seconds": elapsed, "outcome": outcome,
                     "admitted_requests": self.admitted, "admitted_bytes": self.admitted_bytes}
            self.events.append(event)
            return dict(event)

    def snapshot(self):
        with self.lock:
            return {"incoming_requests": len(self.events), "incoming_request_bytes": self.received_bytes,
                    "admitted_model_handler_requests": self.admitted,
                    "admitted_model_handler_bytes": self.admitted_bytes,
                    "denied_requests": len(self.events) - self.admitted,
                    "events": [dict(event) for event in self.events]}
