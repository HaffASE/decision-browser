import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';

const allowedMethods = new Set([
  'DOM.getDocument', 'DOM.querySelector', 'DOM.describeNode', 'DOM.getOuterHTML',
]);
const commands = [];
let socket;
let lastSnapshot = null;

function requireCondition(condition, code) {
  if (!condition) throw new Error(code);
}

async function main() {
  const config = JSON.parse(readFileSync(process.argv[2], 'utf8'));
  requireCondition(Number.isInteger(config.port) && config.port > 0 && config.port < 65536, 'INVALID_OWNED_PORT');
  const expected = new URL(config.expected_url);
  requireCondition(expected.protocol === 'http:' && expected.hostname === '127.0.0.1'
    && expected.pathname === '/calendar/', 'INVALID_OWNED_FIXTURE');
  requireCondition(config.expected_generation === 0 || config.expected_generation === 1, 'INVALID_GENERATION');
  const response = await fetch(`http://127.0.0.1:${config.port}/json/list`, {
    redirect: 'error', signal: AbortSignal.timeout(5000),
  });
  requireCondition(response.ok, 'OWNED_TARGET_LIST_FAILED');
  const text = await response.text();
  requireCondition(text.length <= 1048576, 'OWNED_TARGET_LIST_TOO_LARGE');
  const targets = JSON.parse(text).filter(target => target.type === 'page' && target.url === config.expected_url);
  requireCondition(targets.length === 1, 'OWNED_TARGET_NOT_UNIQUE');
  const target = targets[0];
  requireCondition(!config.expected_target_id || target.id === config.expected_target_id, 'OWNED_TARGET_CHANGED');
  const endpoint = new URL(target.webSocketDebuggerUrl);
  requireCondition(endpoint.protocol === 'ws:' && ['127.0.0.1', 'localhost'].includes(endpoint.hostname)
    && Number(endpoint.port) === config.port && /^\/devtools\/page\/[A-Za-z0-9_-]+$/.test(endpoint.pathname),
  'OWNED_TARGET_ENDPOINT_MISMATCH');
  socket = new WebSocket(endpoint);
  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('OWNED_SOCKET_TIMEOUT')), 5000);
    socket.addEventListener('open', () => { clearTimeout(timer); resolve(); }, { once: true });
    socket.addEventListener('error', () => { clearTimeout(timer); reject(new Error('OWNED_SOCKET_ERROR')); }, { once: true });
  });
  let sequence = 0;
  const pending = new Map();
  socket.addEventListener('message', event => {
    if (typeof event.data !== 'string' || event.data.length > 1048576) return;
    const value = JSON.parse(event.data);
    const request = pending.get(value.id);
    if (!request) return;
    pending.delete(value.id);
    clearTimeout(request.timer);
    if (value.error) request.reject(new Error('OWNED_READ_COMMAND_FAILED'));
    else request.resolve(value.result);
  });
  async function call(method, params) {
    requireCondition(allowedMethods.has(method), 'NON_READ_ONLY_METHOD');
    requireCondition(commands.length < 1024, 'OWNED_OBSERVER_COMMAND_LIMIT');
    commands.push(method);
    const id = ++sequence;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => { pending.delete(id); reject(new Error('OWNED_READ_TIMEOUT')); }, 5000);
      pending.set(id, { resolve, reject, timer });
      socket.send(JSON.stringify({ id, method, params }));
    });
  }
  async function describe(root, selector) {
    const query = await call('DOM.querySelector', { nodeId: root, selector });
    requireCondition(Number.isInteger(query.nodeId) && query.nodeId > 0, 'OWNED_CALENDAR_NODE_MISSING');
    const result = await call('DOM.describeNode', { nodeId: query.nodeId });
    return { ...result.node, nodeId: query.nodeId };
  }
  function attributes(node) {
    const pairs = node.attributes || [];
    const result = {};
    for (let index = 0; index < pairs.length; index += 2) result[pairs[index]] = pairs[index + 1];
    return result;
  }
  const due = Date.now() + 20000;
  do {
    const document = await call('DOM.getDocument', { depth: 1 });
    const control = await describe(document.root.nodeId, '#departure');
    const outer = await call('DOM.getOuterHTML', { nodeId: control.nodeId });
    const marker = await describe(document.root.nodeId, '#render-state');
    const markerAttributes = attributes(marker);
    requireCondition(control.localName === 'button' && attributes(control).id === 'departure'
      && Number.isInteger(control.backendNodeId) && control.backendNodeId > 0,
    'OWNED_CONTROL_IDENTITY_MISSING');
    requireCondition(outer.outerHTML === '<button type="button" id="departure">Departure</button>', 'OWNED_LABEL_OR_MARKUP_CHANGED');
    const generation = Number(markerAttributes['data-generation']);
    requireCondition(generation === 0 || generation === 1, 'OWNED_MARKER_INVALID');
    lastSnapshot = {
      observed_at: Date.now() / 1000, target_id: target.id, target_url: target.url,
      backend_node_id: control.backendNodeId, button_outer_html: outer.outerHTML,
      label: 'Departure', generation,
      old_disconnected: markerAttributes['data-old-disconnected'] === 'true',
      new_connected: markerAttributes['data-new-connected'] === 'true',
      same_outer_html: markerAttributes['data-same-outer-html'] === 'true',
    };
    if (generation === config.expected_generation) {
      return { status: 'OBSERVED_PRIVATE_CALENDAR_DOM', ...lastSnapshot,
        endpoint_sha256: createHash('sha256').update(endpoint.href).digest('hex'),
        commands, read_only_methods: true, added_input_commands: 0, dom_mutation_commands: 0 };
    }
    requireCondition(config.expected_generation === 1, 'RERENDER_PRECEDED_BASELINE');
    await new Promise(resolve => setTimeout(resolve, 200));
  } while (Date.now() < due);
  throw new Error('OWNED_TIMER_RERENDER_NOT_OBSERVED');
}

try {
  const result = await main();
  process.stdout.write(`${JSON.stringify(result)}\n`);
} catch (error) {
  const code = /^[A-Z_]+$/.test(error.message) ? error.message : 'OWNED_OBSERVER_ERROR';
  process.stdout.write(`${JSON.stringify({ status: 'READ_ONLY_OBSERVATION_INCOMPLETE', error_code: code,
    last_snapshot: lastSnapshot, commands, added_input_commands: 0, dom_mutation_commands: 0 })}\n`);
  process.exitCode = 1;
} finally {
  if (socket) socket.close();
}
