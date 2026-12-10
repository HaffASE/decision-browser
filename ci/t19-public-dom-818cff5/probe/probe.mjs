import { createHash } from 'node:crypto';
import { spawn, execFileSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync, mkdirSync, mkdtempSync, rmSync, realpathSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { tmpdir, platform, arch } from 'node:os';
import { setTimeout as delay } from 'node:timers/promises';

const flags = new Map();
checkArguments();
function checkArguments() {
  const values = process.argv.slice(2);
  if (values.length !== 8 || new Set(values.filter((_, index) => index % 2 === 0)).size !== 4)
    throw new Error('EXPECTED_OUTPUT_CORPUS_CHROME_PLATFORM_FLAGS');
  for (let index = 0; index < values.length; index += 2) flags.set(values[index], values[index + 1]);
  if (![...flags.keys()].every(key => ['--output', '--corpus', '--chrome', '--platform'].includes(key)))
    throw new Error('UNKNOWN_ARGUMENT');
}
const output = resolve(flags.get('--output'));
const corpusPath = resolve(flags.get('--corpus'));
const chrome = realpathSync(flags.get('--chrome'));
const requestedPlatform = flags.get('--platform');
const native = { linux: ['linux', 'x64'], macos: ['darwin', 'arm64'] };
const chromePins = {
  linux: 'eee6647fcd39aee31cbc3e343fc9bf36193baf72d7d984bd6cbf4d131711fcf9',
  macos: '8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb',
};
const sourceCommit = '818cff58f1db11a4ad80440168cd6987c4cea61c';
const sourceTree = 'a83a674f10d9f9527a5e733b73ace7a9232b3787';
const corpusBytes = readFileSync(corpusPath);
const corpus = JSON.parse(corpusBytes).tasks;
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const save = (path, value) => writeFileSync(path, JSON.stringify(value, null, 2) + '\n', { flag: 'wx' });
const check = (ok, code) => { if (!ok) throw new Error(code); };
const normalize = value => value.replace(/[¶#]$/u, '').replace(/\s+/gu, ' ').trim();
const publicUrl = value => { const url = new URL(value); url.hash = ''; return url.href; };

class Cdp {
  constructor(socket) {
    this.socket = socket;
    this.sequence = 0;
    this.pending = new Map();
    this.commands = [];
    this.documents = [];
    this.requestMethods = {};
    this.resourceTypes = {};
    this.readDiagnostics = [];
    this.readDiagnosticCounts = {};
    socket.addEventListener('message', event => {
      const value = JSON.parse(event.data);
      if (value.method === 'Network.requestWillBeSent') {
        const method = value.params.request.method;
        const resourceType = value.params.type ?? 'unknown';
        this.requestMethods[method] = (this.requestMethods[method] ?? 0) + 1;
        this.resourceTypes[resourceType] = (this.resourceTypes[resourceType] ?? 0) + 1;
      }
      if (value.method === 'Network.requestWillBeSent' && value.params.type === 'Document') {
        this.documents.push({ event: 'document_request', method: value.params.request.method,
          url: publicUrl(value.params.request.url),
          redirectStatus: value.params.redirectResponse?.status ?? null });
      }
      if (value.method === 'Network.responseReceived' && value.params.type === 'Document') {
        this.documents.push({ event: 'document_response', url: publicUrl(value.params.response.url),
          status: value.params.response.status, protocol: value.params.response.protocol });
      }
      const pending = this.pending.get(value.id);
      if (!pending) return;
      clearTimeout(pending.timer);
      this.pending.delete(value.id);
      if (value.error) pending.reject(new Error('CDP_COMMAND_FAILED_' + pending.method + ':' + value.error.code + ':' + value.error.message));
      else pending.resolve(value.result);
    });
  }
  async call(method, params = {}) {
    const id = ++this.sequence;
    this.commands.push(method);
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => { this.pending.delete(id); reject(new Error('CDP_TIMEOUT_' + method)); }, 10000);
      this.pending.set(id, { resolve, reject, timer, method });
      this.socket.send(JSON.stringify({ id, method, params }));
    });
  }
  async read(expression, byValue = true) {
    const reply = await this.call('Runtime.evaluate', { expression, returnByValue: byValue, awaitPromise: false });
    if (reply.exceptionDetails) {
      const details = reply.exceptionDetails;
      const name = String(details.exception?.className ?? 'JavaScriptError').slice(0, 80);
      const message = String(details.exception?.description ?? details.text ?? 'Unknown page exception')
        .split('\n')[0].slice(0, 240);
      this.noteReadDiagnostic({ kind: 'javascript_exception', name, message,
        line: details.lineNumber ?? null, column: details.columnNumber ?? null });
      throw new Error('PAGE_READ_EXCEPTION_' + name);
    }
    return reply.result;
  }
  noteReadDiagnostic(value) {
    this.readDiagnosticCounts[value.kind] = (this.readDiagnosticCounts[value.kind] ?? 0) + 1;
    if (this.readDiagnostics.length < 12) this.readDiagnostics.push(value);
  }
  close() { this.socket.close(); }
}

async function connect(port) {
  const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`, { signal: AbortSignal.timeout(5000) })).json();
  const pages = targets.filter(t => t.type === 'page' && t.url === 'about:blank');
  check(pages.length === 1, 'OWNED_PAGE_NOT_UNIQUE');
  const endpoint = new URL(pages[0].webSocketDebuggerUrl);
  check(endpoint.hostname === '127.0.0.1' && endpoint.protocol === 'ws:' && Number(endpoint.port) === port,
    'OWNED_ENDPOINT_MISMATCH');
  const socket = new WebSocket(endpoint.href);
  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('OWNED_SOCKET_TIMEOUT')), 5000);
    socket.addEventListener('open', () => { clearTimeout(timer); resolve(); }, { once: true });
    socket.addEventListener('error', () => { clearTimeout(timer); reject(new Error('OWNED_SOCKET_FAILED')); }, { once: true });
  });
  return new Cdp(socket);
}

function snapshotDocument(args) {
  if (!document.documentElement || !document.body || document.readyState === 'loading') {
    return { pending: 'document_not_ready', url: location.href, readyState: document.readyState };
  }
  const visible = node => {
    const box = node.getBoundingClientRect();
    const style = getComputedStyle(node);
    return box.width > 0 && box.height > 0 && style.visibility !== 'hidden' && style.display !== 'none';
  };
  const clean = value => value.replace(/[¶#]$/u, '').replace(/\s+/gu, ' ').trim();
  const body = document.body.innerText;
  const links = args.includeLinks ? Array.from(document.querySelectorAll('a[href]')).filter(anchor => {
    if (anchor.namespaceURI !== 'http://www.w3.org/1999/xhtml' || anchor.localName !== 'a'
      || typeof anchor.href !== 'string' || typeof anchor.innerText !== 'string' || !URL.canParse(anchor.href)) return false;
    const url = new URL(anchor.href);
    url.hash = '';
    return url.href === args.expected;
  }).map(anchor => ({
    text: clean(anchor.innerText), rawHref: anchor.getAttribute('href'), href: anchor.href,
    visible: visible(anchor), download: anchor.hasAttribute('download'), target: anchor.target,
    inlineHandler: anchor.hasAttribute('onclick'),
  })) : [];
  return {
    url: location.href, readyState: document.readyState, title: document.title,
    h1: Array.from(document.querySelectorAll('h1')).filter(visible).map(node => clean(node.innerText)),
    bodyMarkers: args.markers.map(marker => ({ marker, present: body.includes(marker) })),
    bodyLength: body.length, bodyText: body, links,
    language: document.documentElement.lang, navigatorLanguage: navigator.language,
    navigatorLanguages: [...navigator.languages], timezone: Intl.DateTimeFormat().resolvedOptions().timeZone,
    viewport: { innerWidth, innerHeight, outerWidth, outerHeight, devicePixelRatio },
  };
}

async function snapshot(cdp, task, includeLinks) {
  const args = JSON.stringify({ expected: task.finalUrl, markers: task.bodyMarkers, includeLinks });
  let reply;
  try {
    reply = await cdp.read('(' + snapshotDocument.toString() + ')(' + args + ')');
  } catch (error) {
    if (error.message.startsWith('CDP_COMMAND_FAILED_Runtime.evaluate:-32000:')
      && /Execution context was destroyed|Cannot find context|Cannot find default execution context/u.test(error.message)) {
      cdp.noteReadDiagnostic({ kind: 'navigation_context_replaced', phase: includeLinks ? 'before_input' : 'after_input' });
      return { pending: 'navigation_context_replaced', url: 'about:blank', readyState: 'loading' };
    }
    throw error;
  }
  const { value } = reply;
  if (value.pending) {
    cdp.noteReadDiagnostic({ kind: value.pending, phase: includeLinks ? 'before_input' : 'after_input' });
    return value;
  }
  value.bodySha256 = digest(Buffer.from(value.bodyText));
  value.markerEvidence = task.bodyMarkers.map(marker => {
    const offset = value.bodyText.indexOf(marker);
    return { marker, offset, context: offset < 0 ? '' : value.bodyText.slice(Math.max(0, offset - 60), offset + marker.length + 60) };
  });
  value.bodyHashScope = 'recorded_by_probe_from_visible_body';
  delete value.bodyText;
  return value;
}

async function trial(task) {
  const directory = join(output, task.id);
  mkdirSync(directory);
  const root = mkdtempSync(join(tmpdir(), 'db-t19-dom-'));
  const profile = join(root, 'profile');
  mkdirSync(profile);
  const args = ['--headless=new', '--remote-debugging-port=0', '--remote-debugging-address=127.0.0.1', `--user-data-dir=${profile}`,
    '--no-first-run', '--no-default-browser-check', '--lang=en-US', '--window-size=900,700', 'about:blank'];
  const ownedTmp = join(root, 'tmp');
  mkdirSync(ownedTmp);
  const childEnvironment = { PATH: process.env.PATH, TMPDIR: ownedTmp, LANG: 'en_US.UTF-8', TZ: 'UTC' };
  if (requestedPlatform === 'linux') {
    childEnvironment.HOME = join(root, 'home');
    mkdirSync(childEnvironment.HOME);
  }
  const processHandle = spawn(chrome, args, { stdio: ['ignore', 'ignore', 'pipe'], env: childEnvironment });
  let processExited = false;
  let spawnError;
  processHandle.once('exit', () => { processExited = true; });
  processHandle.once('error', error => { spawnError = error.message; processExited = true; });
  let stderr = '';
  processHandle.stderr.on('data', chunk => { if (stderr.length < 32768) stderr += chunk; });
  let cdp;
  const evidence = { id: task.id, startUrl: task.startUrl, expectedFinalUrl: task.finalUrl,
    ownChromePid: processHandle.pid, profile, chromeArgs: args, status: 'INCOMPLETE',
    providerCalls: 0, modelCalls: 0, paidCalls: 0, pairedScoring: false, inputEvents: [], externalEffect: 'unknown',
    source_commit: sourceCommit, source_tree: sourceTree, childEnvironmentKeys: Object.keys(childEnvironment).sort(),
    nativePlatform: requestedPlatform, attempt: 1, observationStartedAt: new Date().toISOString() };
  try {
    check(platform() === native[requestedPlatform][0] && arch() === native[requestedPlatform][1], 'WRONG_NATIVE_PLATFORM');
    check(task.readOnly && new URL(task.startUrl).protocol === 'https:' && new URL(task.finalUrl).protocol === 'https:',
      'NON_PUBLIC_DOCUMENTATION_TASK');
    const portFile = join(profile, 'DevToolsActivePort');
    for (let i = 0; i < 100 && !existsSync(portFile); i++) {
      check(!processExited, 'OWNED_CHROME_EXITED_BEFORE_DEBUGGING_' + (spawnError ?? processHandle.exitCode));
      await delay(100);
    }
    const port = Number(readFileSync(portFile, 'utf8').split('\n')[0]);
    check(Number.isInteger(port) && port > 0 && port < 65536, 'OWNED_PORT_INVALID');
    const processLine = execFileSync('ps', ['-p', String(processHandle.pid), '-o', 'command='], { encoding: 'utf8' }).trim();
    check(processLine.includes(`--user-data-dir=${profile}`), 'OWNED_PROCESS_BINDING_FAILED');
    evidence.chromeProcessCommandSha256 = digest(Buffer.from(processLine));
    cdp = await connect(port);
    evidence.browserVersion = await cdp.call('Browser.getVersion');
    check(evidence.browserVersion.product === 'Chrome/160.0.8195.19', 'UNEXPECTED_BROWSER_VERSION');
    await cdp.call('Page.enable');
    await cdp.call('Network.enable');
    const nav = await cdp.call('Page.navigate', { url: task.startUrl });
    check(!nav.errorText, 'START_NAVIGATION_' + (nav.errorText ?? 'FAILED'));
    let start;
    for (let i = 0; i < 150; i++) {
      start = await snapshot(cdp, task, true);
      if (!start.pending && start.readyState === 'complete' && start.bodyLength > 200 && start.links.length) break;
      await delay(200);
    }
    evidence.startSnapshot = start;
    check(!start.pending, 'START_DOM_NOT_READY');
    check(publicUrl(start.url) === task.startUrl, 'START_URL_DRIFT');
    const candidates = start.links.filter(a => a.visible && !a.download && !a.inlineHandler
      && (!a.target || a.target === '_self') && task.linkLabels.some(label => normalize(a.text).toLowerCase() === label.toLowerCase()));
    check(candidates.length > 0, 'EXPECTED_ORDINARY_ANCHOR_MISSING');
    const link = candidates[0];
    evidence.chosenAnchor = link;
    evidence.anchorLabelMatchesCaseSensitive = task.linkLabels.includes(normalize(link.text));
    evidence.anchorLabelMatchesCaseFolded = task.linkLabels.some(label => normalize(link.text).toLowerCase() === label.toLowerCase());
    const criteria = JSON.stringify({ href: task.finalUrl, rawHref: link.rawHref, text: link.text });
    const anchor = await cdp.read(`((c) => Array.from(document.querySelectorAll('a[href]')).find(a => {
      if(a.namespaceURI!=='http://www.w3.org/1999/xhtml'||a.localName!=='a'
        ||typeof a.href!=='string'||typeof a.innerText!=='string'||!URL.canParse(a.href))return false;
      const u=new URL(a.href);u.hash='';const b=a.getBoundingClientRect();const s=getComputedStyle(a);
      return b.width>0 && b.height>0 && s.visibility!=='hidden' && s.display!=='none'
        && u.href===c.href && a.getAttribute('href')===c.rawHref
        && a.innerText.replace(/\\s+/gu,' ').trim()===c.text;
    }))(${criteria})`, false);
    check(anchor.objectId, 'ANCHOR_OBJECT_MISSING');
    await cdp.call('DOM.getDocument', { depth: 1 });
    const { nodeId } = await cdp.call('DOM.requestNode', { objectId: anchor.objectId });
    check(Number.isInteger(nodeId) && nodeId > 0, 'ANCHOR_DOM_NODE_MISSING');
    await cdp.call('DOM.scrollIntoViewIfNeeded', { nodeId });
    const { model } = await cdp.call('DOM.getBoxModel', { nodeId });
    const quad = model.content;
    const x = (quad[0] + quad[2] + quad[4] + quad[6]) / 4;
    const y = (quad[1] + quad[3] + quad[5] + quad[7]) / 4;
    const before = await cdp.call('Runtime.callFunctionOn', { objectId: anchor.objectId,
      functionDeclaration: `function(x,y){
        const box=this.getBoundingClientRect();const style=getComputedStyle(this);
        const hit=document.elementFromPoint(x,y);
        return {connected:this.isConnected,href:this.href,download:this.hasAttribute('download'),
          inlineHandler:this.hasAttribute('onclick'),target:this.target,
          rendered:box.width>0&&box.height>0&&style.visibility!=='hidden'&&style.display!=='none',
          point:{x,y},hitBound:hit!==null&&(hit===this||this.contains(hit))};
      }`, arguments: [{ value: x }, { value: y }], returnByValue: true });
    const binding = before.result.value;
    evidence.preInputAnchorBinding = binding;
    check(binding.connected && publicUrl(binding.href) === task.finalUrl
      && !binding.download && !binding.inlineHandler && (!binding.target || binding.target === '_self')
      && binding.rendered && binding.hitBound, 'ANCHOR_CHANGED_OR_COVERED_BEFORE_CLICK');
    await cdp.call('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y });
    await cdp.call('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', clickCount: 1 });
    evidence.inputEvents.push('mousePressed');
    await cdp.call('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', clickCount: 1 });
    evidence.inputEvents.push('mouseReleased');
    let final;
    for (let i = 0; i < 150; i++) {
      final = await snapshot(cdp, task, false);
      if (!final.pending && publicUrl(final.url) === task.finalUrl && final.readyState === 'complete'
        && final.h1.includes(task.heading) && final.bodyMarkers.every(m => m.present)) break;
      await delay(200);
    }
    evidence.finalSnapshot = final;
    check(!final.pending, 'FINAL_DOM_NOT_READY');
    check(publicUrl(final.url) === task.finalUrl, 'FINAL_URL_DRIFT');
    check(final.h1.includes(task.heading), 'FINAL_H1_DRIFT');
    check(final.bodyMarkers.every(m => m.present), 'FINAL_BODY_MARKER_DRIFT');
    const image = await cdp.call('Page.captureScreenshot', { format: 'png', captureBeyondViewport: false });
    const png = Buffer.from(image.data, 'base64');
    writeFileSync(join(directory, 'final-viewport.png'), png, { flag: 'wx' });
    evidence.screenshotSha256 = digest(png);
    evidence.status = 'PASS_NATIVE_PUBLIC_DOCUMENTATION_DOM';
  } catch (error) {
    evidence.error = String(error.message);
  } finally {
    if (cdp) {
      if (!evidence.screenshotSha256) {
        try {
          const image = await cdp.call('Page.captureScreenshot', { format: 'png', captureBeyondViewport: false });
          const png = Buffer.from(image.data, 'base64');
          writeFileSync(join(directory, 'final-viewport.png'), png, { flag: 'wx' });
          evidence.screenshotSha256 = digest(png);
        } catch (error) { evidence.screenshotError = error.message; }
      }
      try { await cdp.call('Browser.close'); } catch (error) { evidence.closeError = error.message; }
      evidence.commands = [...cdp.commands];
      evidence.pageReadDiagnostics = cdp.readDiagnostics;
      evidence.pageReadDiagnosticCounts = cdp.readDiagnosticCounts;
      evidence.documentNavigation = cdp.documents;
      evidence.httpSummary = { requestMethods: cdp.requestMethods, resourceTypes: cdp.resourceTypes };
      cdp.close();
    }
    for (let index = 0; index < 50 && !processExited; index++) await delay(100);
    if (!processExited) {
      const command = execFileSync('ps', ['-p', String(processHandle.pid), '-o', 'command='], { encoding: 'utf8' }).trim();
      if (command.includes('--user-data-dir=' + profile)) {
        processHandle.kill('SIGTERM');
        for (let index = 0; index < 50 && !processExited; index++) await delay(100);
      } else evidence.cleanupError = 'OWNED_CLEANUP_BINDING_CHANGED';
    }
    evidence.chromeExited = processExited;
    const listing = execFileSync('ps', ['-ax', '-o', 'pid=', '-o', 'command='], { encoding: 'utf8' });
    const remaining = listing.split('\n').filter(line => line.includes('--user-data-dir=' + profile));
    evidence.ownedProfileProcessesRemaining = remaining.map(line => Number(line.trim().split(/\s+/u)[0]));
    const ownedRoot = realpathSync(root).startsWith(realpathSync(tmpdir()) + '/') && root.includes('db-t19-dom-');
    if (processExited && remaining.length === 0 && ownedRoot) rmSync(root, { recursive: true });
    evidence.profileRemoved = !existsSync(profile);
    if (!(evidence.chromeExited && evidence.profileRemoved && remaining.length === 0)) {
      evidence.status = 'INCOMPLETE';
      evidence.cleanupError ??= 'OWNED_BROWSER_CLEANUP_INCOMPLETE';
    }
    writeFileSync(join(directory, 'chrome.stderr'), stderr, { flag: 'wx' });
    evidence.chromeStderrSha256 = digest(Buffer.from(stderr));
    evidence.observationEndedAt = new Date().toISOString();
    save(join(directory, 'evidence.json'), evidence);
  }
  return evidence;
}

check(native[requestedPlatform] && platform() === native[requestedPlatform][0] && arch() === native[requestedPlatform][1],
  'WRONG_NATIVE_PLATFORM');
check(Number(process.versions.node.split('.')[0]) >= 22, 'NODE_22_REQUIRED');
check(digest(corpusBytes) === '3f248b8a690b5009596c776561bd2f8498c13b493464079f8d2f2f2e41af0b04',
  'CORPUS_HASH_MISMATCH');
check(corpus.length === 5 && new Set(corpus.map(task => task.id)).size === 5, 'CORPUS_INVALID');
check(digest(readFileSync(chrome)) === chromePins[requestedPlatform], 'CHROME_BINARY_HASH_MISMATCH');
mkdirSync(output, { mode: 0o700 });
const processListing = () => execFileSync('ps', ['-ax', '-o', 'pid=', '-o', 'command='], { encoding: 'utf8' });
const primaryChrome = text => text.split('\n').filter(line => {
  const row = line.trim().match(/^(\d+)\s+(.+)$/u);
  if (!row || row[2].includes('--type=')) return false;
  return row[2].startsWith(chrome + ' ')
    || row[2].startsWith('/Applications/Google Chrome.app/Contents/MacOS/Google Chrome ')
    || /^(?:[^ ]*\/)?(?:chrome|chromium|google-chrome|google-chrome-stable)(?: |$)/u.test(row[2]);
}).map(line => ({ pid: Number(line.trim().split(/\s+/u)[0]), commandSha256: digest(Buffer.from(line.trim())) }));
const foreignBefore = primaryChrome(processListing());
const rows = [];
for (const task of corpus) rows.push(await trial(task));
const foreignAfter = primaryChrome(processListing());
const foreignPreserved = foreignBefore.every(p => foreignAfter.some(q => p.pid === q.pid && p.commandSha256 === q.commandSha256));
const complete = rows.every(row => row.status === 'PASS_NATIVE_PUBLIC_DOCUMENTATION_DOM') && foreignPreserved;
save(join(output, 'verification.json'), {
  status: complete ? 'PASS_FIVE_NATIVE_PUBLIC_DOCUMENTATION_TARGETS' : 'INCOMPLETE_PUBLIC_DOM_TASKS',
  source_commit: sourceCommit, source_tree: sourceTree, corpusSha256: digest(corpusBytes),
  recordedAt: new Date().toISOString(), platform: platform(), architecture: arch(), nativePlatform: requestedPlatform,
  node: process.version, chromeBinarySha256: digest(readFileSync(chrome)), chromeExecutable: chrome,
  tasks: rows.map(row => ({ id: row.id, status: row.status, error: row.error ?? null,
    evidenceSha256: digest(readFileSync(join(output, row.id, 'evidence.json'))) })),
  foreignChromePreserved: foreignPreserved, foreignPrimaryChromeBefore: foreignBefore, foreignPrimaryChromeAfter: foreignAfter,
  profileCleanupPassed: rows.every(row => row.chromeExited && row.profileRemoved && row.ownedProfileProcessesRemaining.length === 0),
  externalProviderCalls: 0, paidCalls: 0, modelCalls: 0, pairedScoredRuns: 0, mcpStarts: 0,
  externalEffectOracle: 'unknown', environmentParity: 'PENDING_MATCHED_REAL_CLIENTS',
});
console.log(JSON.stringify(rows.map(row => ({ id: row.id, status: row.status, error: row.error ?? null }))));
if (!complete) process.exitCode = 1;
