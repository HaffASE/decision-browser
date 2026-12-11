"""Bounded, fixed-upstream experimental provider relay and owned HTTPS fixture."""
from dataclasses import dataclass, field
import hashlib
import http.client
import json
import math
from pathlib import Path
import socket
import ssl
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit

from wire_limiter import Limits, LoopbackMeter


BODY_LIMIT = 131073
RESPONSE_LIMIT = 1048576
DEFAULT_LIMITS = Limits(12, 131072, 75)


def digest(body):
    return hashlib.sha256(body).hexdigest()


def write_json(path, value):
    with path.open("x") as output:
        json.dump(value, output, indent=2, sort_keys=True)
        output.write("\n")


@dataclass(frozen=True)
class Reply:
    status: int
    body: bytes
    headers: dict = field(default_factory=dict)


class FixedHttpsUpstream:
    """One immutable HTTPS destination, no redirects, retries or ambient proxy."""

    def __init__(self, url, context=None):
        parsed = urlsplit(url)
        if (parsed.scheme != "https" or not parsed.hostname or parsed.username
                or parsed.password or parsed.query or parsed.fragment):
            raise ValueError("one fixed HTTPS destination required")
        if context is not None and parsed.hostname != "127.0.0.1":
            raise ValueError("explicit fixture trust is restricted to owned loopback")
        if context is not None and (not context.check_hostname or context.verify_mode != ssl.CERT_REQUIRED):
            raise ValueError("verified fixture TLS required")
        self.host = parsed.hostname
        self.port = parsed.port or 443
        self.path = parsed.path or "/"
        self.context = context if context is not None else ssl.create_default_context()

    def post(self, body, deadline, on_dispatch):
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("original deadline")
        connection = http.client.HTTPSConnection(
            self.host, self.port, timeout=min(remaining, 25), context=self.context)
        active_socket = [None]
        response = None
        def abort_at_deadline():
            active = active_socket[0]
            if active is not None:
                try:
                    active.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
        deadline_timer = threading.Timer(remaining, abort_at_deadline)
        deadline_timer.start()
        try:
            connection.connect()
            active_socket[0] = connection.sock
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("original deadline")
            connection.sock.settimeout(min(remaining, 25))
            on_dispatch()
            connection.request("POST", self.path, body=body,
                               headers={"Content-Type": "application/json", "Connection": "close"})
            response = connection.getresponse()
            length = response.getheader("Content-Length")
            if length is not None and (not length.isdigit() or int(length) > RESPONSE_LIMIT):
                raise ValueError("upstream response too large")
            content = response.read(RESPONSE_LIMIT + 1)
            if len(content) > RESPONSE_LIMIT or (length is not None and len(content) != int(length)):
                raise ValueError("upstream response bounds")
            return Reply(response.status, content)
        finally:
            deadline_timer.cancel()
            if response is not None:
                response.close()
            connection.close()
            deadline_timer.join(timeout=1)


class _Server(ThreadingHTTPServer):
    daemon_threads = False
    block_on_close = True
    request_queue_size = 32

    def get_request(self):
        connection, address = super().get_request()
        connection.settimeout(5)
        return connection, address

    def handle_error(self, request, client_address):
        self.owner.record_handler_error()


class _Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, format, *args):
        pass

    def reply(self, reply):
        self.send_response(reply.status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(reply.body)))
        self.send_header("Connection", "close")
        for key in ("Location",):
            if key in reply.headers:
                self.send_header(key, reply.headers[key])
        self.end_headers()
        try:
            self.wfile.write(reply.body)
        except (BrokenPipeError, ConnectionResetError, ssl.SSLError):
            self.server.owner.record_disconnected_reply()
        self.close_connection = True

    def do_POST(self):
        if self.path != self.server.owner.path:
            self.reply(Reply(404, b'{"error":"unknown_route"}'))
            return
        lengths = self.headers.get_all("Content-Length", [])
        unsupported = (self.headers.get_all("Transfer-Encoding", [])
                       or self.headers.get_all("Content-Encoding", []))
        if len(lengths) != 1 or not lengths[0].isdigit() or unsupported:
            self.reply(Reply(400, b'{"error":"invalid_framing"}'))
            return
        size = int(lengths[0])
        if not 0 < size <= BODY_LIMIT:
            self.reply(Reply(413, b'{"error":"body_limit"}'))
            return
        try:
            body = self.rfile.read(size)
        except (TimeoutError, OSError):
            self.reply(Reply(400, b'{"error":"incomplete_body"}'))
            return
        if len(body) != size:
            self.reply(Reply(400, b'{"error":"incomplete_body"}'))
            return
        self.reply(self.server.owner.receive(body))

    def do_GET(self):
        self.reply(Reply(405, b'{"error":"post_required"}'))


class _OwnedListener:
    path = "/v1/systemone"

    def __init__(self, output_dir):
        self.output_dir = Path(output_dir) if output_dir is not None else None
        if self.output_dir is not None:
            self.output_dir.mkdir(mode=0o700, parents=True, exist_ok=False)
        self.lock = threading.Lock()
        self.rows = []
        self.handler_errors = 0
        self.disconnected_replies = 0
        self.server = None
        self.thread = None
        self.closed = False

    def record_handler_error(self):
        with self.lock:
            self.handler_errors += 1

    def record_disconnected_reply(self):
        with self.lock:
            self.disconnected_replies += 1

    def store_body(self, prefix, ordinal, body):
        if self.output_dir is None:
            return None
        name = f"{prefix}-{ordinal:03d}.bin"
        with (self.output_dir / name).open("xb") as output:
            output.write(body)
        return name

    def _listen(self, context=None):
        self.server = _Server(("127.0.0.1", 0), _Handler)
        self.server.owner = self
        if context is not None:
            self.server.socket = context.wrap_socket(self.server.socket, server_side=True)
        self.thread = threading.Thread(target=self.server.serve_forever,
                                       kwargs={"poll_interval": 0.02}, name=type(self).__name__)
        self.thread.start()

    def __exit__(self, *args):
        if self.server is not None:
            self.server.shutdown()
            self.server.server_close()
            self.thread.join(timeout=5)
            if self.thread.is_alive():
                raise RuntimeError("owned listener did not stop")
        self.closed = True
        self._after_close()
        if self.output_dir is not None:
            write_json(self.output_dir / "final-snapshot.json", self.snapshot())

    def _after_close(self):
        pass

    def _base_snapshot(self):
        return {"rows": [dict(row) for row in self.rows], "handler_errors": self.handler_errors,
                "disconnected_replies": self.disconnected_replies,
                "listener_closed": self.closed, "listener_alive": bool(self.thread and self.thread.is_alive())}


class BudgetGate(_OwnedListener):
    """One attempt epoch, reserved before an immutable upstream transmission."""

    def __init__(self, upstream, *, output_dir=None, limits=DEFAULT_LIMITS):
        if (type(limits.attempts) is not int or type(limits.request_bytes) is not int
                or limits.attempts < 1 or limits.request_bytes < 1
                or type(limits.seconds) not in (int, float)
                or not math.isfinite(limits.seconds) or limits.seconds <= 0):
            raise ValueError("finite positive experiment limits required")
        super().__init__(output_dir)
        self.upstream = upstream
        self.limits = limits
        self.meter = None
        self.started_at = None
        self.deadline = None

    def __enter__(self):
        self._listen()
        self.endpoint = f"http://127.0.0.1:{self.server.server_port}{self.path}"
        return self

    def start(self, started_at=None):
        with self.lock:
            if self.meter is not None:
                raise ValueError("attempt already started")
            original = time.monotonic() if started_at is None else started_at
            if type(original) not in (int, float) or not math.isfinite(original):
                raise ValueError("finite original monotonic epoch required")
            self.meter = LoopbackMeter(self.limits, original)
            self.started_at = original
            self.deadline = original + self.limits.seconds
            return original

    def receive(self, body):
        with self.lock:
            if self.meter is None:
                return Reply(409, b'{"error":"attempt_not_started"}')
            reservation = self.meter.reserve(len(body))
            row = {"incoming_ordinal": reservation["incoming_ordinal"], "body_bytes": len(body),
                   "body_sha256": digest(body), "reservation": reservation,
                   "forward_invoked": False, "forward_dispatch_started": False,
                   "forward_status": None, "returned_status": None, "late_reply_withheld": False}
            row["body_file"] = self.store_body("incoming", row["incoming_ordinal"], body)
            self.rows.append(row)
        if reservation["outcome"] != "admitted":
            code = 408 if reservation["outcome"] == "deadline" else 409
            response = Reply(code, json.dumps({"error": reservation["outcome"]}).encode())
        else:
            with self.lock:
                row["forward_invoked"] = True
                row["forward_invoked_elapsed"] = time.monotonic() - self.started_at
            def dispatched():
                with self.lock:
                    row["forward_dispatch_started"] = True
                    row["forward_dispatch_elapsed"] = time.monotonic() - self.started_at
            try:
                response = self.upstream.post(body, self.deadline, dispatched)
                with self.lock:
                    row["forward_status"] = response.status
                    row["forward_response_bytes"] = len(response.body)
                    row["forward_response_sha256"] = digest(response.body)
                if time.monotonic() >= self.deadline:
                    row["late_reply_withheld"] = True
                    response = Reply(408, b'{"error":"deadline"}')
            except (TimeoutError, socket.timeout):
                row["error"] = "upstream_timeout"
                response = Reply(408, b'{"error":"upstream_timeout"}')
            except (OSError, http.client.HTTPException, ValueError):
                row["error"] = "upstream_transport_error"
                response = Reply(502, b'{"error":"upstream_transport_error"}')
        with self.lock:
            row["returned_status"] = response.status
            row["finished_elapsed"] = time.monotonic() - self.started_at
        return response

    def snapshot(self):
        with self.lock:
            return {**self._base_snapshot(), "meter": self.meter.snapshot() if self.meter else None,
                    "started_at": self.started_at, "deadline": self.deadline,
                    "limits": {"attempts": self.limits.attempts, "request_bytes": self.limits.request_bytes,
                               "seconds": self.limits.seconds},
                    "forward_invocations": sum(row["forward_invoked"] for row in self.rows),
                    "dispatch_started": sum(row["forward_dispatch_started"] for row in self.rows)}


class OwnedHttpsReceiver(_OwnedListener):
    """Test-only HTTPS receiver with an isolated per-fixture CA and raw body witness."""

    def __init__(self, output_dir, responder):
        super().__init__(output_dir)
        if self.output_dir is None:
            raise ValueError("private receiver evidence directory required")
        self.responder = responder
        self.private_material_removed = False

    def __enter__(self):
        certificates = self.output_dir / "tls"
        certificates.mkdir(mode=0o700)
        options = certificates / "server.ext"
        options.write_text("subjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n"
                           "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature,keyEncipherment\n"
                           "subjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n")
        (certificates / "ca.cnf").write_text(
            "[req]\ndistinguished_name=dn\nprompt=no\nx509_extensions=v3_ca\n"
            "[dn]\nCN=T19 owned fixture CA\n[v3_ca]\nbasicConstraints=critical,CA:TRUE\n"
            "keyUsage=critical,keyCertSign,cRLSign\nsubjectKeyIdentifier=hash\n")
        commands = [
            ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
             "-keyout", "ca.key", "-out", "ca.pem", "-config", "ca.cnf"],
            ["openssl", "req", "-new", "-newkey", "rsa:2048", "-nodes", "-keyout", "server.key",
             "-out", "server.csr", "-subj", "/CN=127.0.0.1"],
            ["openssl", "x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
             "-CAcreateserial", "-out", "server.pem", "-days", "1", "-extfile", "server.ext"],
        ]
        for command in commands:
            subprocess.run(command, cwd=certificates, check=True, stdout=subprocess.DEVNULL,
                           stderr=subprocess.PIPE, timeout=20)
        for path in certificates.iterdir():
            path.chmod(0o600)
        self.client_context = ssl.create_default_context(cafile=str(certificates / "ca.pem"))
        server_context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        server_context.load_cert_chain(certificates / "server.pem", certificates / "server.key")
        self._listen(server_context)
        self.url = f"https://127.0.0.1:{self.server.server_port}{self.path}"
        return self

    def receive(self, body):
        with self.lock:
            ordinal = len(self.rows) + 1
            row = {"receiver_ordinal": ordinal, "body_bytes": len(body), "body_sha256": digest(body),
                   "observed_at": time.monotonic(), "body_file": self.store_body("received", ordinal, body)}
            self.rows.append(row)
        try:
            response = self.responder(body)
            if not isinstance(response, Reply) or not 100 <= response.status <= 599 or len(response.body) > RESPONSE_LIMIT:
                raise ValueError("invalid owned fixture reply")
        except Exception:
            with self.lock:
                row["fixture_handler_failed"] = True
            response = Reply(500, b'{"error":"owned_fixture_handler_failed"}')
        with self.lock:
            row["response_status"] = response.status
            row["response_bytes"] = len(response.body)
            row["response_sha256"] = digest(response.body)
        return response

    def snapshot(self):
        with self.lock:
            return {**self._base_snapshot(), "received_requests": len(self.rows),
                    "received_request_bytes": sum(row["body_bytes"] for row in self.rows),
                    "tls": "owned_CA_with_hostname_verification", "host": "127.0.0.1",
                    "tls_private_material_removed": self.private_material_removed}

    def _after_close(self):
        for filename in ("ca.key", "server.key", "server.csr"):
            (self.output_dir / "tls" / filename).unlink()
        (self.output_dir / "tls" / "ca.srl").unlink(missing_ok=True)
        self.private_material_removed = True
