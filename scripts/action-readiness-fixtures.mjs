// Deterministic browser fixtures. The oracle never makes requests from the page.
import { readFile, readdir } from 'node:fs/promises';
import { createServer } from 'node:http';
import { join } from 'node:path';

export const cases = [
  'F1', 'F2-0', 'F2-120', 'F3', 'G1', 'G2', 'G3', 'G3-reverse', 'G4', 'G5', 'G6',
  'N1', 'N2', 'N3', 'C1', 'C2', 'C2-spa',
];

function expectedPage(id) {
  switch (id) {
    case 'F3': return ['select', 'result'];
    case 'G3': return ['fill', 'interim', 'result'];
    case 'G3-reverse': return ['fill', 'interim', 'ignored', 'result'];
    case 'G4': return ['fill', 'local', 'result'];
    case 'G5': return ['old', 'fill', 'result'];
    case 'G6': return ['fill', 'interim', 'hidden', 'result'];
    case 'N1': return ['fill'];
    case 'N3': return ['fill', 'local'];
    case 'C2': return ['click', 'result'];
    case 'C2-spa': return ['click', 'route', 'result'];
    default: return ['fill', 'result'];
  }
}

function expectedNetwork(id) {
  switch (id) {
    case 'G1': case 'G2': case 'G4': case 'G5':
      return ['document', 'get1-start', 'get1-end'];
    case 'G3': return ['document', 'get1-start', 'get2-start', 'get1-end', 'get2-end'];
    case 'G3-reverse': return ['document', 'get1-start', 'get2-start', 'get2-end', 'get1-end'];
    case 'C2': return ['document', 'details'];
    case 'N2': return ['document', 'get1-start', 'sse-start', 'get1-cancel', 'sse-cancel'];
    case 'N3': return ['document', 'get1-start', 'get1-cancel'];
    default: return ['document'];
  }
}

export const expectedEvents = id => [...expectedPage(id), ...expectedNetwork(id)];

// Only fixed event names cross the passive DevTools session. Never emit the input or DOM.
function install(id) {
  const emit = kind => console.debug('p1-observation', kind);
  const field = document.querySelector('#field');
  if (id === 'N1') {
    window.validInput = () => field.isConnected && field === document.getElementById('field')
      && field.value === 'orbital';
  }
  const panel = document.querySelector('#panel');
  const show = (kind, text, busy = false) => {
    const option = document.createElement('button');
    option.textContent = text;
    option.setAttribute('role', 'option');
    panel.replaceChildren(option);
    panel.hidden = false;
    panel.setAttribute('aria-busy', String(busy));
    field.setAttribute('aria-expanded', 'true');
    emit(kind);
  };
  const result = () => show('result', 'Orbital mechanics');
  const get = n => fetch('/get' + n).then(response => response.text());
  if (id.startsWith('C2')) {
    field.onclick = event => {
      emit('click');
      if (id === 'C2-spa') {
        event.preventDefault();
        setTimeout(() => {
          history.pushState(null, '', '/details');
          emit('route');
          setTimeout(() => {
            document.body.textContent = 'Orbital mechanics';
            emit('result');
          }, 220);
        }, 320);
      }
    };
    return;
  }
  if (id === 'F3') {
    field.onchange = () => {
      emit(field.value === 'science' ? 'select' : 'invalid');
      panel.setAttribute('aria-busy', 'true');
      setTimeout(() => {
        panel.textContent = 'Orbital mechanics';
        panel.setAttribute('aria-busy', 'false');
        emit('result');
      }, 25);
    };
    return;
  }
  if (id === 'N2') {
    get(1);
    window.stream = new EventSource('/events');
    const noise = document.querySelector('#noise');
    setInterval(() => { noise.textContent += '.'; }, 20);
  }
  if (id === 'G5') field.onfocus = () => show('old', 'Earlier choices');
  field.oninput = () => {
    emit(field.value === 'orbital' ? 'fill' : 'invalid');
    switch (id) {
      case 'N1': break;
      case 'F2-0': case 'F2-120': setTimeout(result, id === 'F2-0' ? 0 : 120); break;
      case 'G1': case 'G5': get(1).then(result); break;
      case 'G2':
        setTimeout(() => {
          const xhr = new XMLHttpRequest();
          xhr.open('GET', '/get1');
          xhr.onload = result;
          xhr.send();
        }, 300);
        break;
      case 'G3': case 'G3-reverse': {
        let latest = 0, remaining = 2;
        const receive = data => {
          const generation = Number(data);
          if (generation < latest) emit('ignored');
          else latest = generation;
          if (--remaining) show('interim', 'Loading choices', true);
          else if (latest === 2) result();
          else emit('invalid');
        };
        get(1).then(receive);
        setTimeout(() => get(2).then(receive), 50);
        break;
      }
      case 'G4': case 'N3':
        show('local', 'Local choices');
        get(1).then(result);
        break;
      case 'G6':
        show('interim', 'Temporary choices');
        setTimeout(() => {
          panel.hidden = true;
          field.setAttribute('aria-expanded', 'false');
          emit('hidden');
        }, 60);
        setTimeout(result, 240);
        break;
      default: result();
    }
  };
}

function page(id) {
  let control;
  if (id.startsWith('C2')) {
    control = '<a id="field" href="/details">Details</a>';
  } else if (id === 'F3') {
    control = '<label for="field">Category</label><select id="field" aria-controls="panel"><option value="">Choose</option><option value="science">Science</option></select><div id="panel" aria-busy="false">No category</div>';
  } else {
    const combo = id === 'N1' ? '' : 'role="combobox" aria-controls="panel" aria-expanded="false"';
    control = '<label for="field">Search</label><input id="field" autocomplete="off" ' + combo + '><div id="panel" role="listbox" hidden></div>';
  }
  return '<!doctype html><meta charset="utf-8"><title>Library</title><main>' + control
    + '</main><span hidden id="noise"></span><script>(' + install + ')(' + JSON.stringify(id) + ')</script>';
}

// The folder is the runner's fresh TMPDIR, never the user's default Chrome profile.
async function observePage(tmpdir, url, record) {
  const profiles = (await readdir(tmpdir)).filter(n => n.startsWith('decision-browser-rust-cdp-'));
  if (profiles.length !== 1) throw Error('Expected a single owned browser');
  const [port, path] = (await readFile(join(tmpdir, profiles[0], 'DevToolsActivePort'), 'utf8')).split('\n');
  if (!/^\d+$/.test(port) || !/^\/devtools\/browser\/[a-f0-9-]+$/i.test(path)) throw Error('Invalid browser endpoint');
  const socket = new WebSocket('ws://127.0.0.1:' + port + path);
  return new Promise((resolve, reject) => {
    const timer = setTimeout(fail, 3000);
    let sessionId;
    function fail() {
      clearTimeout(timer);
      socket.close();
      reject(Error('Passive browser observer unavailable'));
    }
    socket.onerror = fail;
    socket.onopen = () => socket.send(JSON.stringify({ id: 1, method: 'Target.getTargets' }));
    socket.onmessage = event => {
      const msg = JSON.parse(event.data);
      if (msg.error) return fail();
      if (msg.id === 1) {
        const targets = msg.result.targetInfos.filter(t => t.type === 'page' && t.url === url);
        if (targets.length !== 1) return fail();
        socket.send(JSON.stringify({ id: 2, method: 'Target.attachToTarget',
          params: { targetId: targets[0].targetId, flatten: true } }));
      } else if (msg.id === 2) {
        sessionId = msg.result.sessionId;
        socket.send(JSON.stringify({ id: 3, sessionId, method: 'Runtime.enable' }));
      } else if (msg.id === 3) {
        clearTimeout(timer);
        socket.validateInput = () => new Promise(done => {
          const timeout = setTimeout(() => done(false), 1000);
          socket.addEventListener('message', ({data}) => {
            const reply = JSON.parse(data);
            if (reply.id === 4) {
              clearTimeout(timeout);
              done(reply.result?.result?.value === true);
            }
          });
          socket.send(JSON.stringify({id: 4, sessionId, method: 'Runtime.evaluate',
            params: {expression: 'window.validInput()', returnByValue: true}}));
        });
        resolve(socket);
      } else if (msg.method === 'Runtime.consoleAPICalled' && msg.sessionId === sessionId
          && msg.params.args[0]?.value === 'p1-observation') {
        record(msg.params.args[1]?.value);
      }
    };
  });
}

export async function startFixture({ id, tmpdir, observe = true, now }) {
  if (!cases.includes(id)) throw Error('Unknown fixture');
  const events = [];
  const expected = expectedPage(id);
  const pageEvents = [];
  const http = [];
  function record(type, list) {
    list.push(type);
    events.push({ type, ms: now() });
  }
  const server = createServer((req, res) => {
    const log = type => record(type, http);
    res.setHeader('Cache-Control', 'no-store');
    if (req.method !== 'GET') {
      log('unexpected');
      return res.writeHead(405).end();
    }
    if (req.url === '/favicon.ico') {
      log('favicon');
      return res.writeHead(204).end();
    }
    if (req.url === '/' || req.url === '/details') {
      log(req.url === '/' ? 'document' : 'details');
      res.setHeader('Content-Type', 'text/html; charset=utf-8');
      return res.end(req.url === '/' ? page(id)
        : '<!doctype html><main>Orbital mechanics</main><script>console.debug("p1-observation","result")</script>');
    }
    if (req.url === '/events') {
      log('sse-start');
      res.setHeader('Content-Type', 'text/event-stream');
      res.write('data: start\n\n');
      return res.on('close', () => log('sse-cancel'));
    }
    if (req.url === '/get1' || req.url === '/get2') {
      const name = req.url.slice(1);
      log(name + '-start');
      const delay = name === 'get2' ? (id === 'G3-reverse' ? 200 : 700)
        : ({ G1: 700, G2: 400, G3: 250, 'G3-reverse': 750, G4: 250, G5: 400 })[id] ?? 5000;
      const timer = setTimeout(() => {
        log(name + '-end');
        res.end(name === 'get1' ? '1' : '2');
      }, delay);
      return res.on('close', () => {
        clearTimeout(timer);
        if (!res.writableEnded) log(name + '-cancel');
      });
    }
    log('unexpected');
    res.writeHead(404).end();
  });
  await new Promise((resolve, reject) => server.once('error', reject).listen(0, '127.0.0.1', resolve));
  const url = 'http://127.0.0.1:' + server.address().port + '/';
  let observer;
  return {
    url,
    async ready() {
      if (observe) observer ??= await observePage(tmpdir, url,
        type => record(expected.includes(type) ? type : 'invalid', pageEvents));
    },
    async validateN1() {
      if (id !== 'N1' || !observer) return false;
      return observer.validateInput();
    },
    async finish() {
      observer?.close();
      await new Promise(resolve => {
        server.close(resolve);
        server.closeAllConnections();
      });
      // Both long-lived N2 streams may start and close in either order.
      const actual = http.filter(type => type !== 'favicon');
      const wanted = expectedNetwork(id);
      if (id === 'N2') { actual.sort(); wanted.sort(); }
      return { events, oracle: actual.join() === wanted.join()
        && (!observe || pageEvents.join() === expected.join()) };
    },
  };
}
