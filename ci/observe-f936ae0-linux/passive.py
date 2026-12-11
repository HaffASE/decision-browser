#!/usr/bin/env python3
"""Observe owned Products CDP traffic while forwarding its bytes unchanged."""
import argparse
import base64
import hashlib
import json
import math
import os
from pathlib import Path
import re
import select
import signal
import socket
import subprocess
import threading
import time
import zlib

MAX_MESSAGE = 8 * 1024 * 1024
START = 'https://about.google/'
DESTINATION = START + 'products/'


def require(condition, code):
    if not condition:
        raise ValueError(code)


def digest(content):
    return hashlib.sha256(content).hexdigest()


class Frames:
    """Bounded RFC6455 text decoder. Observation errors never rewrite traffic."""
    def __init__(self, masked, callback, deflate=False, no_context_takeover=False):
        self.masked = masked
        self.callback = callback
        self.buffer = bytearray()
        self.message = bytearray()
        self.fragmented = False
        self.deflate = deflate
        self.no_context_takeover = no_context_takeover
        self.compressed = False
        self.inflater = None

    def feed(self, data):
        self.buffer.extend(data)
        require(len(self.buffer) <= MAX_MESSAGE + 14, 'frame_buffer_limit')
        while len(self.buffer) >= 2:
            first, second = self.buffer[:2]
            require(first & 0x30 == 0 and bool(second & 0x80) == self.masked, 'unsupported_frame_encoding')
            length = second & 0x7f
            offset = 2
            if length in (126, 127):
                count = 2 if length == 126 else 8
                if len(self.buffer) < offset + count:
                    return
                length = int.from_bytes(self.buffer[offset:offset + count], 'big')
                offset += count
            require(length <= MAX_MESSAGE, 'frame_size_limit')
            mask = None
            if self.masked:
                if len(self.buffer) < offset + 4:
                    return
                mask = bytes(self.buffer[offset:offset + 4])
                offset += 4
            if len(self.buffer) < offset + length:
                return
            payload = bytes(self.buffer[offset:offset + length])
            del self.buffer[:offset + length]
            if mask:
                payload = bytes(value ^ mask[index % 4] for index, value in enumerate(payload))
            opcode = first & 15
            final = bool(first & 0x80)
            if opcode >= 8:
                require(final and not first & 0x40 and length <= 125 and opcode in (8, 9, 10), 'unsupported_control_frame')
                continue
            require(opcode in (0, 1) and (opcode == 0) == self.fragmented, 'unsupported_data_frame')
            require(not first & 0x40 or opcode == 1 and self.deflate, 'unsupported_frame_encoding')
            if opcode == 1:
                self.compressed = bool(first & 0x40)
            self.message.extend(payload)
            require(len(self.message) <= MAX_MESSAGE, 'message_size_limit')
            self.fragmented = not final
            if final:
                content = bytes(self.message)
                self.message.clear()
                if self.compressed:
                    if self.inflater is None:
                        self.inflater = zlib.decompressobj(-15)
                    content = self.inflater.decompress(content + b'\x00\x00\xff\xff', MAX_MESSAGE + 1)
                    require(len(content) <= MAX_MESSAGE and not self.inflater.unconsumed_tail, 'message_size_limit')
                    if self.no_context_takeover:
                        self.inflater = None
                value = json.loads(content)
                require(isinstance(value, dict), 'nonobject_cdp_message')
                self.callback(value)


class Observer:
    def __init__(self, observation_sha):
        self.observation_sha = observation_sha
        self.lock = threading.RLock()
        self.pending = {}
        self.contexts = set()
        self.targets = set()
        self.sessions = set()
        self.products = {}
        self.geometry = {}
        self.press = {}
        self.sequence = 0
        self.initial_sequence = None
        self.geometry_sequence = None
        self.gaps = set()
        self.decoder_errors = set()
        self.counts = {'mouse_move': 0, 'mouse_press': 0, 'mouse_release': 0,
                       'mouse_press_acked': 0, 'mouse_release_acked': 0, 'other_input': 0}
        self.initial_start = False
        self.initial_anchor = False
        self.matched_press = False
        self.matched_release = False
        self.destination = False
        self.handshakes = 0
        self.browser_close_sent = 0
        self.browser_close_acked = 0
        self.browser_close_ambiguous = False

    def gap(self, code):
        with self.lock:
            self.gaps.add(code)

    def decoder_failure(self, error):
        known = {'frame_buffer_limit', 'unsupported_frame_encoding', 'frame_size_limit',
                 'unsupported_control_frame', 'unsupported_data_frame', 'message_size_limit',
                 'nonobject_cdp_message', 'ambiguous_pending_command'}
        code = str(error) if type(error) is ValueError and str(error) in known else type(error).__name__
        if code not in known | {'JSONDecodeError', 'TypeError', 'KeyError', 'UnicodeDecodeError'}:
            code = 'unclassified_decoder_error'
        with self.lock:
            self.decoder_errors.add(code)
            self.gaps.add('protocol_decoder_incomplete')

    def client(self, connection, message):
        with self.lock:
            self.sequence += 1
            identity = (connection, message.get('id'))
            method = message.get('method')
            params = message.get('params') or {}
            session = (connection, message.get('sessionId'))
            entry = None
            if method == 'Browser.close':
                self.browser_close_sent += 1
                if session[1] is None and self.browser_close_sent == 1 and type(message.get('id')) is int and identity not in self.pending and len(self.pending) < 256:
                    entry = ('browser_close', None, session, self.sequence)
                else:
                    self.browser_close_ambiguous = True
            elif method == 'Target.createBrowserContext':
                entry = ('context', None, session, self.sequence)
            elif method == 'Target.createTarget' and params.get('browserContextId') in self.contexts and params.get('url') == 'about:blank':
                entry = ('target', None, session, self.sequence)
            elif method == 'Target.attachToTarget' and params.get('targetId') in self.targets and params.get('flatten') is True:
                entry = ('session', None, session, self.sequence)
            elif session in self.sessions:
                if method == 'Runtime.evaluate':
                    expression = params.get('expression', '')
                    if isinstance(expression, str) and digest(expression.encode()) == self.observation_sha:
                        entry = ('snapshot', None, session, self.sequence)
                    elif isinstance(expression, str) and '__matrixControlGeometry(' in expression:
                        target = re.search(r'__matrixTarget\("(e\d+)"\)', expression)
                        if target and target.group(1) in self.products.get(session, set()):
                            entry = ('geometry', None, session, self.sequence)
                elif method == 'Input.dispatchMouseEvent':
                    kind = params.get('type')
                    if kind == 'mouseMoved':
                        self.counts['mouse_move'] += 1
                    elif kind in ('mousePressed', 'mouseReleased'):
                        press = kind == 'mousePressed'
                        count = 'mouse_press' if press else 'mouse_release'
                        self.counts[count] += 1
                        point = (params.get('x'), params.get('y'))
                        matches = self.geometry.get(session) == point and self.initial_anchor and params.get('button') == 'left' and params.get('clickCount') == 1
                        matches = matches and params.get('buttons') == (1 if press else 0)
                        if press:
                            self.matched_press = bool(matches and self.initial_sequence is not None and self.initial_sequence < self.sequence)
                            self.press[session] = (point, self.sequence)
                        else:
                            self.matched_release = bool(matches and session in self.press and self.press[session][0] == point
                                                        and self.counts['mouse_press_acked'] == 1)
                        entry = (count, bool(matches), session, self.sequence)
                    else:
                        self.counts['other_input'] += 1
                elif method == 'DOM.focus' or isinstance(method, str) and method.startswith('Input.'):
                    self.counts['other_input'] += 1
            elif isinstance(method, str) and method.startswith('Input.'):
                self.gaps.add('unowned_session_input')
            if entry is not None:
                require(type(message.get('id')) is int and identity not in self.pending and len(self.pending) < 256,
                        'ambiguous_pending_command')
                self.pending[identity] = entry

    def server(self, connection, message):
        with self.lock:
            self.sequence += 1
            session = (connection, message.get('sessionId'))
            if message.get('method') == 'Page.frameNavigated' and session in self.sessions:
                frame = (message.get('params') or {}).get('frame') or {}
                if frame.get('url') == DESTINATION and not frame.get('parentId'):
                    self.destination = True
            if 'id' not in message:
                return
            entry = self.pending.pop((connection, message['id']), None)
            if entry is None:
                return
            kind, detail, expected_session, sent_at = entry
            if kind == 'browser_close':
                if session == expected_session == (connection, None) and 'error' not in message and isinstance(message.get('result'), dict):
                    self.browser_close_acked += 1
                else:
                    self.browser_close_ambiguous = True
                return
            if expected_session[1] is not None and session != expected_session:
                self.gaps.add('ack_session_mismatch')
                return
            if 'error' in message:
                self.gaps.add('observed_command_rejected')
                return
            result = message.get('result') or {}
            if kind == 'context':
                value = result.get('browserContextId')
                if isinstance(value, str): self.contexts.add(value)
            elif kind == 'target':
                value = result.get('targetId')
                if isinstance(value, str): self.targets.add(value)
            elif kind == 'session':
                value = result.get('sessionId')
                if isinstance(value, str): self.sessions.add((connection, value))
            elif kind in ('mouse_press', 'mouse_release'):
                self.counts[kind + '_acked'] += 1
            elif kind in ('snapshot', 'geometry'):
                if 'exceptionDetails' in result:
                    self.gaps.add('observation_exception')
                    return
                value = (result.get('result') or {}).get('value')
                if not isinstance(value, dict):
                    self.gaps.add('observation_shape_unknown')
                    return
                if kind == 'snapshot':
                    if value.get('url') == START and self.counts['mouse_press'] == 0:
                        self.initial_start = True
                        matches = [item for item in value.get('choices', []) if item.get('tag') == 'A'
                                   and item.get('label') == 'Products' and (item.get('effect') or {}).get('href') == DESTINATION]
                        self.initial_anchor = len(matches) == 1 and not any(value.get(key) for key in ('oversized', 'depthTruncated', 'textTruncated'))
                        self.products[expected_session] = {item.get('id') for item in matches}
                        self.initial_sequence = self.sequence
                    elif value.get('url') == DESTINATION:
                        self.destination = True
                elif value.get('tag') == 'A' and value.get('label') == 'Products' and (value.get('effect') or {}).get('href') == DESTINATION:
                    point = (value.get('x'), value.get('y'))
                    if all(type(number) in (int, float) and math.isfinite(number) for number in point):
                        self.geometry[expected_session] = point
                        self.geometry_sequence = self.sequence

    def result(self):
        with self.lock:
            paired = self.counts['mouse_press'] == self.counts['mouse_release'] == self.counts['mouse_press_acked'] == self.counts['mouse_release_acked'] == 1
            complete = paired and self.counts['other_input'] == 0 and self.initial_start and self.initial_anchor and self.matched_press and self.matched_release and not self.gaps
            return {'schema_version': 1, 'status': 'OBSERVED_SINGLE_PRODUCTS_INPUT' if complete else 'OBSERVATION_INCOMPLETE',
                    'observation_complete': complete, 'initial_exact_start_seen': self.initial_start,
                    'initial_unique_products_anchor_seen': self.initial_anchor,
                    'products_geometry_matched_press': self.matched_press, 'products_geometry_matched_release': self.matched_release,
                    'counts': dict(self.counts), 'exact_destination_seen': self.destination,
                    'parser_or_provenance_gaps': sorted(self.gaps), 'decoder_error_codes': sorted(self.decoder_errors),
                    'owned_session_count': len(self.sessions), 'handshakes_observed': self.handshakes,
                    'observed_script_sha256': self.observation_sha, 'raw_frames_saved': False,
                    'added_cdp_commands': 0, 'responses_modified_or_dropped': 0,
                    'external_effect': 'unknown', 'trusted_dom_click_event_count': None,
                    'boundary': 'independent observation of existing browser snapshot and acknowledged native input commands'}


def original_close_completed(observer, workers):
    # The parser sees this ACK only after its bytes were sent to the product.
    # A relay must return naturally: never terminate it to satisfy this boundary.
    with observer.lock:
        acknowledged = observer.browser_close_sent == observer.browser_close_acked == 1
        unambiguous = not observer.browser_close_ambiguous
    return acknowledged and unambiguous and bool(workers) and all(not worker.is_alive() for worker in workers)


def header(sock):
    value = bytearray()
    while b'\r\n\r\n' not in value:
        data = sock.recv(4096)
        require(data, 'upgrade_closed')
        value.extend(data)
        require(len(value) <= 16384, 'upgrade_size_limit')
    boundary = value.index(b'\r\n\r\n') + 4
    return bytes(value[:boundary]), bytes(value[boundary:])


def forward(client, upstream, observer, connection, expected_path, stop):
    """Preserve handshake and frame payload bytes. Never construct CDP commands."""
    client.settimeout(5);upstream.settimeout(5)
    opening, client_tail = header(client)
    require(opening.split(b'\r\n', 1)[0] == ('GET ' + expected_path + ' HTTP/1.1').encode(), 'unexpected_upgrade_path')
    fields = dict(line.split(b':', 1) for line in opening.split(b'\r\n')[1:] if b':' in line)
    fields = {key.lower(): value.strip() for key, value in fields.items()}
    require(fields.get(b'upgrade', b'').lower() == b'websocket' and fields.get(b'sec-websocket-version') == b'13', 'unexpected_upgrade_protocol')
    upstream.sendall(opening + client_tail)
    response, server_tail = header(upstream)
    require(response.startswith(b'HTTP/1.1 101 '), 'upgrade_not_accepted')
    expected = base64.b64encode(hashlib.sha1(fields[b'sec-websocket-key'] + b'258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest())
    require(expected in response, 'upgrade_accept_mismatch')
    client.sendall(response + server_tail)
    with observer.lock: observer.handshakes += 1
    response_fields = {key.lower(): value.strip() for key, value in
                       (line.split(b':', 1) for line in response.split(b'\r\n')[1:] if b':' in line)}
    extension = response_fields.get(b'sec-websocket-extensions', b'').lower()
    negotiated_deflate = bool(extension) and extension.split(b';', 1)[0].strip() == b'permessage-deflate' and b',' not in extension
    negotiated_deflate = negotiated_deflate and b'permessage-deflate' in fields.get(b'sec-websocket-extensions', b'').lower()
    if extension and not negotiated_deflate:
        observer.gap('unsupported_websocket_extension')
    decoders = {client: Frames(True, lambda message: observer.client(connection, message),
                              negotiated_deflate, b'client_no_context_takeover' in extension),
                upstream: Frames(False, lambda message: observer.server(connection, message),
                                 negotiated_deflate, b'server_no_context_takeover' in extension)}
    active = {client: True, upstream: True}
    for source, data in ((client, client_tail), (upstream, server_tail)):
        if data:
            try: decoders[source].feed(data)
            except Exception as error: observer.decoder_failure(error);active[source] = False
    while not stop.is_set():
        readable, _, _ = select.select([client, upstream], [], [], 0.1)
        for source in readable:
            data = source.recv(65536)
            if not data:
                return
            destination = upstream if source is client else client
            destination.sendall(data)
            if active[source]:
                try: decoders[source].feed(data)
                except Exception as error: observer.decoder_failure(error);active[source] = False


def validate_launch(arguments, owner_pid):
    profiles = [item.split('=', 1)[1] for item in arguments if item.startswith('--user-data-dir=')]
    require(len(profiles) == 1, 'single_owned_profile_required')
    profile = Path(profiles[0])
    require(profile.is_absolute() and profile.resolve(strict=True) == profile and not profile.is_symlink()
            and profile.is_dir() and profile.stat().st_uid == os.getuid() and profile.stat().st_mode & 0o077 == 0,
            'profile_not_private_or_owned')
    require(re.fullmatch(r'decision-browser-rust-cdp-' + str(owner_pid) + r'-\d+', profile.name), 'profile_owner_pid_mismatch')
    allowed = {'--headless=new', '--remote-debugging-port=0', '--remote-debugging-address=127.0.0.1',
               '--no-first-run', '--no-default-browser-check', '--disable-background-networking', '--disable-component-update',
               '--disable-sync', '--metrics-recording-only', '--window-size=900,700',
               '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1, EXCLUDE localhost', 'about:blank'}
    require(all(item in allowed or item.startswith('--user-data-dir=') for item in arguments)
            and '--remote-debugging-port=0' in arguments and '--remote-debugging-address=127.0.0.1' in arguments
            and arguments[-1] == 'about:blank', 'unexpected_chrome_arguments')
    require(not (profile / 'DevToolsActivePort').exists(), 'profile_already_in_use')
    return profile


def launch(real_chrome, arguments, observation_sha, evidence, tag):
    require(real_chrome.is_absolute() and real_chrome.is_file() and os.access(real_chrome, os.X_OK), 'chrome_executable_unavailable')
    require(re.fullmatch(r'[a-zA-Z0-9_-]{1,64}', tag), 'invalid_public_run_tag')
    owner_pid = os.getppid()
    profile = validate_launch(arguments, owner_pid)
    parent = evidence.parent.resolve(strict=True)
    require(parent.stat().st_uid == os.getuid() and parent.stat().st_mode & 0o077 == 0 and evidence.is_absolute() and parent != profile and profile not in parent.parents,
            'detached_private_evidence_required')
    handle = evidence.open('x')
    os.chmod(evidence, 0o600)
    native = profile / 'observer-native'
    native.mkdir(mode=0o700)
    arguments = [('--user-data-dir=' + str(native)) if item.startswith('--user-data-dir=') else item for item in arguments]
    environment = {key: os.environ[key] for key in ('PATH', 'HOME', 'TMPDIR', 'LANG', 'LC_ALL', 'DISPLAY', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME') if key in os.environ}
    observer = Observer(observation_sha)
    stop = threading.Event()
    old_signals = {}
    child = None
    workers = []
    listener = None
    close_cleanup_ready = False
    def interrupted(_signum, _frame):
        stop.set()
    def connection(client, upstream_port, path, number):
        try:
            with client, socket.create_connection(('127.0.0.1', upstream_port), timeout=5) as upstream:
                forward(client, upstream, observer, number, path, stop)
        except Exception:
            if not stop.is_set(): observer.gap('owned_transport_incomplete')
    try:
        for number in (signal.SIGTERM, signal.SIGINT):
            old_signals[number] = signal.signal(number, interrupted)
        child = subprocess.Popen([str(real_chrome), *arguments], env=environment, stdin=subprocess.DEVNULL,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        deadline = time.monotonic() + 8
        while not (native / 'DevToolsActivePort').is_file():
            require(child.poll() is None and time.monotonic() < deadline and not stop.is_set(), 'owned_chrome_not_ready')
            time.sleep(0.01)
        port_file = (native / 'DevToolsActivePort').read_text().splitlines()
        require(len(port_file) == 2 and port_file[0].isdigit() and 0 < int(port_file[0]) < 65536
                and re.fullmatch(r'/devtools/browser/[A-Za-z0-9-]+', port_file[1]), 'owned_endpoint_invalid')
        port = int(port_file[0]);path = port_file[1]
        listener = socket.socket();listener.bind(('127.0.0.1', 0));listener.listen(4);listener.settimeout(0.1)
        with (profile / 'DevToolsActivePort').open('x') as endpoint:
            endpoint.write(str(listener.getsockname()[1]) + '\n' + path + '\n')
        while child.poll() is None and not stop.is_set():
            if original_close_completed(observer, workers):
                close_cleanup_ready = True
                break
            try: client, _ = listener.accept()
            except socket.timeout: continue
            require(len(workers) < 8, 'owned_connection_limit')
            worker = threading.Thread(target=connection, args=(client, port, path, len(workers)+1), daemon=True)
            workers.append(worker);worker.start()
    except Exception:
        observer.gap('owned_launcher_incomplete')
    finally:
        stop.set()
        if listener: listener.close()
        if child and child.poll() is None:
            child.terminate()
            try: child.wait(timeout=0.75 if close_cleanup_ready else 5)
            except subprocess.TimeoutExpired:
                child.kill()
                try: child.wait(timeout=0.25 if close_cleanup_ready else None)
                except subprocess.TimeoutExpired: observer.gap('owned_chrome_exit_unconfirmed')
        for worker in workers: worker.join(timeout=0 if close_cleanup_ready else 6)
        for number, old in old_signals.items(): signal.signal(number, old)
        result = observer.result()
        result['owned_transport_cleanup'] = {'chrome_child_exited': child is not None and child.poll() is not None,
                                             'relay_workers_exited': all(not worker.is_alive() for worker in workers)}
        result['run_local_provenance'] = {'public_run_tag': tag, 'owner_product_pid': owner_pid, 'observer_pid': os.getpid(),
                                        'chrome_child_pid': child.pid if child else None, 'profile_pid_verified': True,
                                        'private_ephemeral_profile': True, 'candidate_binary_changed': False}
        json.dump(result, handle, indent=2);handle.write('\n');handle.close()
    return 0 if observer.result()['observation_complete'] else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--real-chrome', type=Path, required=True)
    parser.add_argument('--evidence', type=Path, required=True)
    parser.add_argument('--public-run-tag', required=True)
    parser.add_argument('--observation-source', type=Path, required=True)
    parser.add_argument('--expected-observation-sha256', required=True)
    parser.add_argument('chrome_args', nargs=argparse.REMAINDER)
    args = parser.parse_args()
    require(re.fullmatch(r'[a-f0-9]{64}', args.expected_observation_sha256)
            and digest(args.observation_source.read_bytes()) == args.expected_observation_sha256, 'observation_source_changed')
    arguments = args.chrome_args[1:] if args.chrome_args[:1] == ['--'] else args.chrome_args
    return launch(args.real_chrome, arguments, args.expected_observation_sha256, args.evidence, args.public_run_tag)


if __name__ == '__main__':
    os.umask(0o077)
    try: raise SystemExit(main())
    except Exception: raise SystemExit('passive_observer_unavailable')
