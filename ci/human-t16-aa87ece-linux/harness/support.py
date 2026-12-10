#!/usr/bin/env python3
"""Owned native Codex calendar acceptance. Form replies come only from the TUI."""
import argparse
import base64
import hashlib
import http.server
import json
import os
from pathlib import Path
import signal
import socketserver
import subprocess
import sys
import threading
import time
import urllib.request

ROOT = Path(__file__).resolve().parent
FIXTURE = ROOT / 'fixture-helper'
SERVER = 'decision_browser'


def dump(path, value):
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + '\n')


def objects(value):
    if isinstance(value, dict):
        yield value
        for child in value.values():
            yield from objects(child)
    elif isinstance(value, list):
        for child in value:
            yield from objects(child)
    elif isinstance(value, str):
        if '\nOutput:\n' in value:
            value = value.split('\nOutput:\n', 1)[1]
        try:
            decoded = json.loads(value)
        except ValueError:
            return
        yield from objects(decoded)


class Server(http.server.ThreadingHTTPServer):
    def server_bind(self):
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, value, status=200):
        body = json.dumps(value).encode()
        self.send_response(status)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        try:
            if self.headers.get('Authorization'):
                raise ValueError('unexpected authorization on owned local endpoint')
            length = int(self.headers.get('Content-Length', '0'))
            if not 0 < length < 2_000_000:
                raise ValueError('bounded JSON request required')
            data = json.loads(self.rfile.read(length))
            if self.path == '/v1/systemone':
                self.browser_decision(data)
            elif self.path == '/v1/responses':
                self.host_decision(data)
            else:
                self.reply({'error': 'unknown local endpoint'}, 404)
        except Exception as error:
            self.server.errors.append(repr(error))
            self.reply({'error': str(error)}, 400)

    def browser_decision(self, data):
        assert data['model'] == 'nimble-latest'
        assert data['state']['goal'] == self.server.request['goal']
        assert self.server.request['start_url'] in json.dumps(data['state']['page'])
        criteria = data['questions']['action']['criteria']
        labels = list(criteria.items())
        # The departure field is read-only, so all three steps are observed clicks.
        selected = [(key, label) for key, label in labels if 'September 20, 2026' in label]
        if selected:
            chosen, label = selected[0]
            if any('September 20, 2026' in action for action in data['state']['page'].get('recent_actions', [])):
                done = [(key, label) for key, label in labels if '"Done"' in label]
                if done:
                    chosen, label = done[0]
        else:
            departure = [(key, label) for key, label in labels if '"Departure"' in label]
            assert len(departure) == 1, criteria
            chosen, label = departure[0]
        response = {'model': 'nimble-latest', 'usage': {'input_tokens': 1, 'output_tokens': 1},
            'answers': {'action': {'type': 'choice', 'choice': chosen, 'confidence': 1.0,
            'probabilities': {key: float(key == chosen) for key in criteria}}}}
        self.server.decisions.append({'choice': label, 'request': data, 'response': response})
        dump(self.server.output / 'browser-decisions.json', self.server.decisions)
        self.reply(response)

    def host_decision(self, data):
        self.server.host_calls += 1
        assert self.server.host_calls <= 240, 'host call bound'
        definitions = list(objects(data.get('tools', [])))
        names = [item['name'] for item in definitions if isinstance(item.get('name'), str)]
        latest = next((item for item in reversed(data.get('input', []))
            if item.get('type') in ('function_call_output', 'custom_tool_call_output')), None)
        terminal = proposal = artifact = None
        if latest:
            for item in objects(latest.get('output')):
                if isinstance(item.get('pending_proposal'), dict):
                    proposal = item['pending_proposal']
                if 'run_id' in item and 'terminal' in item:
                    terminal = item
                    self.server.last_run = item['run_id']
                    self.server.terminal = item
                if item.get('sha256') and item.get('content') and item.get('media_type') == 'application/json':
                    artifact = item
        if artifact:
            raw = base64.b64decode(artifact['content'], validate=True)
            assert artifact['sha256'] == hashlib.sha256(raw).hexdigest()
            assert json.loads(raw) == {'checks_passed': len(self.server.request['checks'])}
            dump(self.server.output / 'artifact.json', artifact)
            self.server.artifact_verified = True
            self.server.finished.set()
            return self.respond_text('Workflow verified. The same run_id continued after the native action forms. The check artifact digest was verified. Press Ctrl-D to close this case and continue the qualification.')
        if self.server.main_calls == 0:
            tool, arguments = 'capabilities', {}
        elif proposal:
            assert proposal['kind'] == 'beta', 'unexpected startup form'
            self.validate_proposal(proposal)
            tool, arguments = 'present_admission', {key: proposal[key] for key in ('run_id', 'proposal_id', 'digest')}
        elif terminal:
            if terminal['terminal'] == 'verified':
                tool, arguments = 'read_artifact', {'run_id': terminal['run_id'], 'artifact_id': terminal['artifact_ids'][0], 'channel': 'structured'}
            elif terminal['terminal'] in ('queued', 'running', 'awaiting_human_admission'):
                tool, arguments = 'get_task', {'run_id': terminal['run_id']}
                time.sleep(0.4)
            else:
                self.server.finished.set()
                return self.respond_text('The calendar task stopped with ' + str(terminal.get('reason') or terminal['terminal']))
        elif self.server.last_run:
            tool, arguments = 'get_task', {'run_id': self.server.last_run}
        else:
            assert not self.server.start_issued, 'start_task may only be issued once'
            self.server.start_issued = True
            tool, arguments = 'start_task', {'request': self.server.request}
        self.server.main_calls += 1
        matches = [name for name in names if name.endswith('__' + tool) or name == tool]
        assert len(matches) == 1, (tool, names)
        name = matches[0]
        call = {'id': 'fc_' + str(self.server.host_calls), 'type': 'function_call', 'status': 'completed',
            'call_id': 'call_' + str(self.server.host_calls), 'name': name, 'arguments': json.dumps(arguments)}
        for definition in data.get('tools', []):
            if definition.get('type') == 'namespace' and any(item.get('name') == name for item in definition.get('tools', [])):
                call['namespace'] = definition['name']
        with (self.server.output / 'host-tools.jsonl').open('a') as stream:
            stream.write(json.dumps({'name': name, 'arguments': arguments}) + '\n')
        self.respond(call)

    def respond_text(self, text):
        self.respond({'id': 'msg_' + str(self.server.host_calls), 'type': 'message', 'status': 'completed',
            'role': 'assistant', 'content': [{'type': 'output_text', 'text': text, 'annotations': []}]})

    def respond(self, item):
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        base = {'id': 'resp_' + str(self.server.host_calls), 'object': 'response', 'created_at': int(time.time()),
            'model': 'local-calendar-model', 'output': [], 'status': 'in_progress'}
        added = dict(item, status='in_progress')
        added['arguments' if item['type'] == 'function_call' else 'content'] = '' if item['type'] == 'function_call' else []
        events = [('response.created', {'response': base}), ('response.output_item.added', {'output_index': 0, 'item': added})]
        if item['type'] == 'function_call':
            events.extend([('response.function_call_arguments.delta', {'output_index': 0, 'item_id': item['id'], 'delta': item['arguments']}),
                ('response.function_call_arguments.done', {'output_index': 0, 'item_id': item['id'], 'arguments': item['arguments']})])
        else:
            part = item['content'][0]
            events.extend([('response.content_part.added', {'output_index': 0, 'item_id': item['id'], 'content_index': 0, 'part': dict(part, text='')}),
                ('response.output_text.delta', {'output_index': 0, 'item_id': item['id'], 'content_index': 0, 'delta': part['text']}),
                ('response.output_text.done', {'output_index': 0, 'item_id': item['id'], 'content_index': 0, 'text': part['text']}),
                ('response.content_part.done', {'output_index': 0, 'item_id': item['id'], 'content_index': 0, 'part': part})])
        events.extend([('response.output_item.done', {'output_index': 0, 'item': item}),
            ('response.completed', {'response': dict(base, status='completed', output=[item], usage={'input_tokens': 1,
            'output_tokens': 1, 'total_tokens': 2, 'input_tokens_details': {'cached_tokens': 0}, 'output_tokens_details': {'reasoning_tokens': 0}})})])
        for sequence, (event, body) in enumerate(events):
            body.update(type=event, sequence_number=sequence)
            self.wfile.write(('event: ' + event + '\ndata: ' + json.dumps(body) + '\n\n').encode())
            self.wfile.flush()


def inspect_transcript(output):
    transcript = output / 'mcp-stdio.jsonl'
    records = [json.loads(line) for line in transcript.read_text().splitlines()] if transcript.exists() else []
    starts = [row['message'] for row in records if row['direction'] == 'to_server' and row['message'].get('params', {}).get('name') == 'start_task']
    forms = [row['message'] for row in records if row['direction'] == 'from_server' and row['message'].get('method') == 'elicitation/create']
    form_ids = {json.dumps(form['id']) for form in forms}
    replies = [row['message'] for row in records if row['direction'] == 'to_server' and 'result' in row['message'] and json.dumps(row['message'].get('id')) in form_ids]
    runs = {item['run_id'] for row in records if row['direction'] == 'from_server' for item in objects(row['message'])
        if isinstance(item.get('run_id'), str) and isinstance(item.get('terminal'), str)}
    return {'start_task_calls': len(starts), 'run_ids': sorted(runs), 'form_count': len(forms), 'form_replies': replies,
        'all_forms_beta': all(json.JSONDecoder().raw_decode(form['params']['message'][form['params']['message'].index('{'):])[0]['kind'] == 'beta' for form in forms)}

