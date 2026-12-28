import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync, mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {once} from 'node:events';
import {spawn} from 'node:child_process';
import {runInNewContext} from 'node:vm';

const script = readFileSync(new URL('../assets/action_readiness.js', import.meta.url), 'utf8');

test('an abandoned isolated-world probe expires without deleting a later probe', () => {
  const timers = [];
  const context = {
    location: {href: 'test'}, document: {}, HTMLInputElement: class {}, HTMLSelectElement: class {},
    setTimeout(callback, ms) {
      assert.equal(ms, 3000);
      timers.push(callback);
      return timers.length;
    },
    clearTimeout() {}
  };
  const [install, world] = runInNewContext(`[${script}, globalThis]`, context);
  const field = Object.assign(new context.HTMLInputElement(), {closest: () => null, getAttribute: () => null});
  install(field, 'fill', 'test');
  install(field, 'fill', 'test');
  timers[0]();
  const key = Symbol.for('decision-browser.matrixReadiness');
  assert.equal(world[key].progress(), 'unrelated');
  timers[1]();
  assert.equal(world[key], undefined);
});

// A local document exercises native visibility, hit tests and mutation records.
function exercise(install, observe) {
  const key = Symbol.for('decision-browser.matrixReadiness');
  const check = (condition, name) => {
    if (!condition) throw Error(name);
  };
  function fixture(select = false) {
    document.body.innerHTML = select
      ? '<select aria-controls="items"><option>A</option><option>B</option></select><section id="items">Before</section>'
      : '<input role="combobox" aria-expanded="false" aria-controls="items"><div id="items" hidden></div>';
    const field = document.body.firstElementChild;
    const list = document.querySelector('#items');
    const show = label => {
      field.setAttribute('aria-expanded', 'true');
      list.hidden = false;
      list.innerHTML = '<div role="option">' + label + '</div>';
    };
    const input = () => {
      field.value = 'B';
      field.dispatchEvent(new Event('input', {bubbles: true}));
    };
    const start = () => {
      check(install(field, select ? 'select' : 'fill', location.href), 'install');
      return globalThis[key];
    };
    return {field, list, show, input, start};
  }
  for (const hiddenAt of ['install', 'focus', 'both']) {
    const {list, input, start} = fixture(true);
    list.hidden = hiddenAt !== 'focus';
    list.textContent = list.hidden ? 'Cached' : 'Initial';
    const probe = start();
    list.hidden = hiddenAt !== 'install';
    list.textContent = list.hidden ? 'Cached' : 'Focus result';
    probe.before('B');
    input();
    list.setAttribute('aria-busy', 'true');
    list.hidden = false;
    if (hiddenAt === 'install') list.textContent = 'Cached';
    list.removeAttribute('aria-busy');
    check(probe.sample() === 'pending' && probe.progress() === 'pending'
      && !probe.matches('Cached'), 'revealing a prefilled select result must not grant credit');
  }
  {
    const {start, input, show} = fixture();
    const named = document.createElement('form');
    named.id = '__matrixReadiness';
    named.innerHTML = '<input name="stop"><input name="sample">';
    document.body.append(named);
    const probe = start();
    check(probe.before('B'), 'named form must not block input');
    input();
    show('Fresh');
    check(probe.sample() === 'ready', 'named form must not intercept samples');
    probe.stop();
    check(globalThis[key] === undefined && named.isConnected, 'cleanup preserves the form');
  }
  {
    const {field, show} = fixture();
    show('First generation');
    const first = observe('Search');
    const resolver = globalThis.__matrixTarget;
    const reveal = globalThis.__matrixReveal;
    check(resolver.observe === observe, 'only the observation code is retained');
    const fieldId = first.choices.find(c => resolver(c.id) === field)?.id;
    check(fieldId && first.text.includes('First generation'), 'original public snapshot');
    show('Second generation');
    const inspected = resolver.observe('Search', true);
    check(inspected.text.includes('Second generation') && !inspected.text.includes('First generation'),
      'inspection reads current DOM');
    check(globalThis.__matrixTarget === resolver && globalThis.__matrixReveal === reveal,
      'inspection preserves both original bindings');
    field.replaceWith(field.cloneNode(true));
    const next = resolver.observe('Search');
    check(globalThis.__matrixTarget !== resolver && globalThis.__matrixReveal !== reveal,
      'full read installs new bindings');
    check(!globalThis.__matrixTarget(fieldId) && !resolver(fieldId), 'replacement loses old identity');
    check(JSON.stringify(next) === JSON.stringify(observe('Search', true)), 'same public state as full source');
  }
  {
    const {list, show, input, start} = fixture();
    const probe = start();
    show('Focus suggestions');
    check(probe.before('B'), 'bind after focus');
    input();
    show('Focus suggestions');
    check(probe.sample() === 'pending', 'same text on new nodes is stale');
    show('New');
    check(probe.sample() === 'ready' && probe.matches('New First Second After'), 'new list');
    check(!probe.matches('Something else'), 'missing in the public snapshot');
    observe('');
    observe('', true);
    check(probe.matches('New First Second After'), 'survives both observation modes');
    list.hidden = true;
    list.hidden = false;
    check(probe.sample() === 'lost', 'transient disappearance');
    show('Later');
    check(!probe.matches('New First Second After') && probe.sample() === 'lost', 'never rearm');
    check(probe.progress() === 'pending' && probe.progress() === 'ready' && !probe.matches('New First Second After'), 'new result only ends conservative wait');
    probe.stop();
    check(!globalThis[key], 'stop');
  }
  for (const initiallyHidden of [true, false]) {
    const {list, input, show, start} = fixture();
    show('Original');
    list.hidden = initiallyHidden;
    const probe = start();
    show('Focus choices');
    list.hidden = !initiallyHidden;
    probe.before('B');
    input();
    show(initiallyHidden ? 'Original' : 'Focus choices');
    check(probe.sample() === 'pending', 'hidden replacement before input');
  }
  for (const onFocus of [false, true]) {
    const {field, list, input, start} = fixture();
    const populate = () => { list.innerHTML = '<div role="option">Cached</div>'; };
    if (!onFocus) populate();
    const probe = start();
    if (onFocus) populate();
    probe.before('B');
    input();
    list.hidden = false;
    field.setAttribute('aria-expanded', 'true');
    check(probe.sample() === 'pending' && probe.progress() === 'pending',
      'revealing hidden pre-existing options must not grant credit');
    check(!probe.matches('New First Second After'), 'hidden labels are not a baseline');
  }
  {
    const {list, field, input, show, start} = fixture();
    const probe = start();
    probe.before('B');
    input();
    show('First');
    check(probe.sample() === 'ready', 'first generation');
    list.setAttribute('aria-busy', 'true');
    check(probe.progress() === 'pending' && probe.sample() === 'lost', 'reverted to busy');
    list.removeAttribute('aria-busy');
    check(probe.progress() === 'pending', 'same obsolete generation');
    show('Intermediate');
    check(probe.progress() === 'pending', 'first sample of a different result');
    show('Second');
    check(probe.progress() === 'pending', 'different consecutive results are unstable');
    show('Second');
    check(probe.progress() === 'pending', 'same labels on replacement nodes are unstable');
    check(probe.progress() === 'ready' && probe.sample() === 'lost', 'updated after busy');
    field.value = 'stale';
    check(probe.progress() === 'pending', 'invalid binding');
  }
  {
    const {field, list, show, input, start} = fixture();
    show('Original');
    const probe = start();
    list.hidden = true;
    field.setAttribute('aria-expanded', 'false');
    probe.before('B');
    input();
    show('Original');
    check(probe.sample() === 'pending', 'same options after reopening');
    show('Updated');
    check(probe.sample() === 'pending', 'hidden pre-input content has no public baseline');
  }
  {
    const {list, show, input, start} = fixture();
    const probe = start();
    probe.before('B');
    input();
    show('New');
    list.firstChild.setAttribute('aria-disabled', 'true');
    check(probe.sample() !== 'ready', 'disabled option');
    list.innerHTML = '<div role="option">Option</div>'.repeat(33);
    check(probe.sample() !== 'ready', 'too many options');
  }
  for (const mutate of [
    ({list}) => { list.hidden = true; },
    ({list}) => { list.setAttribute('aria-busy', 'true'); },
    ({list}) => { list.replaceWith(list.cloneNode(true)); },
    ({list}) => { list.firstChild.replaceWith(list.firstChild.cloneNode(true)); },
    ({field}) => { field.value = 'other'; },
    ({field}) => { field.setAttribute('aria-expanded', 'false'); }
  ]) {
    const f = fixture();
    const probe = f.start();
    probe.before('B');
    f.input();
    f.show('New');
    check(probe.sample() === 'ready' && probe.sample() === 'ready', 'stable generation');
    mutate(f);
    check(!probe.matches('New First Second After') && probe.sample() === 'lost', 'generation lost');
  }
  {
    const {field, list, show, start} = fixture();
    const probe = start();
    probe.before('B');
    field.value = 'B';
    show('Changed');
    check(probe.sample() !== 'ready', 'input event required');
    check(!probe.matches('New First Second After'), 'nothing latched');
    list.remove();
  }
  {
    const {list, input, start} = fixture(true);
    const probe = start();
    probe.before('B');
    input();
    list.textContent = 'Loading';
    check(probe.sample() !== 'ready', 'select requires busy');
    list.setAttribute('aria-busy', 'true');
    check(probe.sample() === 'pending', 'busy');
    list.textContent = 'After';
    list.removeAttribute('aria-busy');
    check(probe.sample() === 'ready' && probe.matches('New First Second After'), 'select ready');
  }
  for (const label of ['<span hidden>Secret</span>', '<span aria-hidden="true">Secret</span>',
    '<input type="password" value="Secret">', 'x'.repeat(4097)]) {
    const {show, input, start} = fixture();
    const probe = start();
    probe.before('B');
    input();
    show(label);
    check(probe.sample() !== 'ready', 'private or oversized');
  }
  {
    const {field, start} = fixture();
    field.removeAttribute('aria-controls');
    const probe = start();
    check(probe.before('B') && probe.sample() === 'unrelated', 'unlinked');
  }
}

test('action readiness binds the visible result to input and retains its generation', async () => {
  const chrome = process.env.DECISION_BROWSER_CHROME || (process.platform === 'darwin'
    ? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' : 'google-chrome');
  const observe = readFileSync(new URL('../assets/matrix_observation.js', import.meta.url), 'utf8');
  const retained = readFileSync(new URL('../assets/input_observation.js', import.meta.url), 'utf8');
  const dir = mkdtempSync(join(tmpdir(), 'readiness-test-'));
  // Use a private pipe to the test-owned process. Some headless Chromium
  // builds never exit after --dump-dom in a network-disabled container.
  const child = spawn(chrome, ['--headless=new', '--disable-background-networking',
    '--no-first-run', '--no-default-browser-check', '--disable-component-update',
    '--user-data-dir=' + dir, '--no-startup-window', '--remote-debugging-pipe'],
  {stdio: ['ignore','ignore','ignore','pipe','pipe']});
  const closed = once(child,'exit');
  const timer = setTimeout(() => child.kill(), 20000);
  const replies = child.stdio[4].setEncoding('utf8')[Symbol.asyncIterator]();
  let buffer = '', sequence = 0;
  async function call(method, params = {}, sessionId) {
    const id = ++sequence;
    child.stdio[3].write(JSON.stringify({id,method,params,sessionId}) + '\0');
    for (;;) {
      const end = buffer.indexOf('\0');
      if (end < 0) {
        const {done, value} = await replies.next();
        assert(!done, 'Chrome closed the test pipe');
        buffer += value;
        continue;
      }
      const response = JSON.parse(buffer.slice(0, end));
      buffer = buffer.slice(end + 1);
      if (response.id !== id) continue;
      assert(!response.error, method);
      return response.result;
    }
  }
  try {
    const {targetId} = await call('Target.createTarget', {url:'about:blank'});
    const {sessionId} = await call('Target.attachToTarget', {targetId, flatten:true});
    async function evaluate(expression, contextId) {
      const {result,exceptionDetails} = await call('Runtime.evaluate',
        {expression,contextId,returnByValue:true}, sessionId);
      assert(!exceptionDetails, exceptionDetails?.exception?.description);
      return result.value;
    }
    await evaluate(`document.body.innerHTML = '<form id="__matrixTarget"><input name="observe"></form><p>Current</p>';
      globalThis.__matrixTarget = Object.assign(() => null, {observe: () => 'page value'}); true`);
    const {frameTree} = await call('Page.getFrameTree', {}, sessionId);
    const {executionContextId} = await call('Page.createIsolatedWorld',
      {frameId:frameTree.frame.id,worldName:'decision-browser-matrix'}, sessionId);
    assert.equal(await evaluate(`${retained}('Search')`, executionContextId), null);
    const original = await evaluate(`${observe}('Search')`, executionContextId);
    assert.deepEqual(await evaluate(`${retained}('Search', true)`, executionContextId), original);
    assert.equal(await evaluate('globalThis.__matrixTarget.observe()'), 'page value');
    assert.equal(await evaluate(`(${exercise})(${script}, ${observe}); true`, executionContextId), true);
  } finally {
    if (child.exitCode === null) await call('Browser.close').catch(() => child.kill());
    child.stdio[3].end();    child.stdio[4].destroy();    await closed;
    clearTimeout(timer);
    rmSync(dir, {recursive: true, force: true, maxRetries: 3});
  }
});
