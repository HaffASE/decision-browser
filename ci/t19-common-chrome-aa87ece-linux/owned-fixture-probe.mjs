import { createHash } from 'node:crypto';
import { createServer } from 'node:http';
import { spawn, execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync, existsSync, mkdirSync, realpathSync, rmSync, lstatSync } from 'node:fs';
import { resolve, join } from 'node:path';
import { platform, arch } from 'node:os';
import { setTimeout as delay } from 'node:timers/promises';

const args = process.argv.slice(2);
const option = name => {
  const index = args.indexOf(name);
  if (index < 0 || index + 1 >= args.length) throw new Error('MISSING_OPTION_' + name);
  return args[index + 1];
};
const check = (condition, code) => { if (!condition) throw new Error(code); };
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const chrome = realpathSync(option('--chrome'));
const profileRoot = realpathSync(option('--profile-root'));
const output = resolve(option('--output'));
check(args.length === 6 && new Set(args.filter((_, index) => index % 2 === 0)).size === 3, 'UNEXPECTED_ARGUMENTS');
check(lstatSync(chrome).isFile() && lstatSync(profileRoot).isDirectory(), 'INVALID_OWNED_PATH');
check(profileRoot.startsWith('/private/tmp/') || profileRoot.startsWith('/tmp/'), 'PROFILE_ROOT_NOT_TEMPORARY');
check(!existsSync(join(profileRoot, 'profile')) && !existsSync(output), 'PREEXISTING_PROFILE_OR_OUTPUT');
mkdirSync(output);
const profile = join(profileRoot, 'profile');
mkdirSync(profile, { mode: 0o700 });
const marker = 'owned-cft160-t19-readiness';
const html = '<!doctype html><html lang="en"><meta charset="utf-8"><title>Owned T19 Chrome fixture</title>'
  + '<body><h1>Owned T19 Chrome fixture</h1><p id="marker">' + marker + '</p></body></html>';
const requests = [];
const server = createServer((request, response) => {
  const ok = request.method === 'GET' && request.url === '/fixture/';
  requests.push({ method: request.method, path: request.url, status: ok ? 200 : 404,
    source: request.headers['x-t19-probe'] === 'diagnostic' ? 'node_readiness' : 'browser' });
  response.writeHead(ok ? 200 : 404, { 'Content-Type': 'text/html; charset=utf-8', 'Cache-Control': 'no-store' });
  response.end(ok ? html : 'Not found');
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const fixtureUrl = `http://127.0.0.1:${server.address().port}/fixture/`;
const readinessResponse = await fetch(fixtureUrl, { headers: { 'X-T19-Probe': 'diagnostic' }, signal: AbortSignal.timeout(5000) });
check(readinessResponse.status === 200 && await readinessResponse.text() === html, 'LOOPBACK_DIAGNOSTIC_FAILED');
const ownedHome = join(profileRoot, 'home');
const ownedTmp = join(profileRoot, 'tmp');
mkdirSync(ownedHome, { mode: 0o700 });
mkdirSync(ownedTmp, { mode: 0o700 });
const childEnvironment = { PATH: process.env.PATH, HOME: ownedHome, TMPDIR: ownedTmp, LANG: 'en_US.UTF-8', TZ: 'UTC' };
const chromeArgs = ['--headless=new', '--remote-debugging-port=0', '--remote-debugging-address=127.0.0.1',
  `--user-data-dir=${profile}`, '--no-first-run', '--no-default-browser-check',
  '--disable-background-networking', '--disable-component-update', '--disable-sync', '--metrics-recording-only',
  '--window-size=900,700', '--lang=en-US', `--log-net-log=${join(output, 'chrome-netlog.json')}`,
  '--net-log-capture-mode=Default', 'about:blank'];
const processListing = () => execFileSync('ps', ['-ax', '-o', 'pid=', '-o', 'command='], { encoding: 'utf8' });
const primaryChrome = listing => listing.split('\n').filter(line => {
  const match = line.trim().match(/^(\d+)\s+(.+)$/u);
  if (!match || match[2].includes('--type=')) return false;
  const command = match[2];
  return command.startsWith('/Applications/Google Chrome.app/Contents/MacOS/Google Chrome ')
    || command.startsWith(chrome + ' ')
    || /^(?:[^ ]*\/)?(?:chrome|chromium|google-chrome|google-chrome-stable)(?: |$)/u.test(command);
}).map(line => ({ pid: Number(line.trim().split(/\s+/u)[0]), commandSha256: sha(Buffer.from(line.trim())) }));
const preexisting = primaryChrome(processListing());
const child = spawn(chrome, chromeArgs, { env: childEnvironment, stdio: ['ignore', 'ignore', 'pipe'] });
const childExit = new Promise(resolve => child.once('exit', (code, signal) => resolve({ code, signal })));
let stderr = '';
child.stderr.on('data', bytes => { if (stderr.length < 32768) stderr += bytes; });
let socket;
let result = { status: 'INCOMPLETE', source_commit: 'aa87ece2878ded0b08362456d49e79d7a4ffd799',
  browserRequestedVersion: '160.0.8195.19', fixtureUrl, loopbackDiagnosticBeforeChrome: true,
  childEnvironmentKeys: Object.keys(childEnvironment).sort(), fixtureSha256: sha(Buffer.from(html)),
  chrome, chromeExecutableSha256: sha(readFileSync(chrome)), chromeArgs, profile, ownChromePid: child.pid,
  host: { system: platform(), architecture: arch() },
  settings: { processLocalTimezone: 'UTC', languageFlag: 'en-US', outerWindow: { width: 900, height: 700 } },
  commands: [], observedTargetRequests: [], modelCalls: 0, providerCalls: 0, paidCalls: 0, pairedScoredRuns: 0 };
let sequence = 0;
const pending = new Map();

function call(method, params = {}) {
  result.commands.push(method);
  const id = ++sequence;
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => { pending.delete(id); reject(new Error('CDP_TIMEOUT_' + method)); }, 15000);
    pending.set(id, { resolve, reject, timer });
    socket.send(JSON.stringify({ id, method, params }));
  });
}

try {
  check(child.pid > 0, 'CHROME_DID_NOT_START');
  check(!chromeArgs.some(flag => flag.startsWith('--no-sandbox') || flag.startsWith('--ignore-certificate-errors')
    || flag.startsWith('--disable-web-security')), 'UNSUPPORTED_SECURITY_FLAG');
  const portFile = join(profile, 'DevToolsActivePort');
  for (let index = 0; index < 100 && !existsSync(portFile); index++) {
    check(child.exitCode === null && child.signalCode === null, 'CHROME_EXITED_BEFORE_DEBUGGING');
    await delay(100);
  }
  const processLine = execFileSync('ps', ['-p', String(child.pid), '-o', 'command='], { encoding: 'utf8' }).trim();
  check(processLine.includes(`--user-data-dir=${profile}`) && processLine.includes(chrome), 'OWNED_PROCESS_IDENTITY_MISMATCH');
  result.ownedChromeCommandSha256 = sha(Buffer.from(processLine));
  const port = Number(readFileSync(portFile, 'utf8').split('\n')[0]);
  check(Number.isInteger(port) && port > 0 && port < 65536, 'OWNED_PORT_INVALID');
  const targetReply = await fetch(`http://127.0.0.1:${port}/json/list`, { signal: AbortSignal.timeout(5000) });
  check(targetReply.ok, 'OWNED_TARGET_LIST_FAILED');
  const targets = (await targetReply.json()).filter(item => item.type === 'page' && item.url === 'about:blank');
  check(targets.length === 1, 'OWNED_PAGE_NOT_UNIQUE');
  const endpoint = new URL(targets[0].webSocketDebuggerUrl);
  check(endpoint.protocol === 'ws:' && endpoint.hostname === '127.0.0.1' && Number(endpoint.port) === port,
    'OWNED_ENDPOINT_MISMATCH');
  socket = new WebSocket(endpoint.href);
  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('OWNED_SOCKET_TIMEOUT')), 5000);
    socket.addEventListener('open', () => { clearTimeout(timer); resolve(); }, { once: true });
    socket.addEventListener('error', () => { clearTimeout(timer); reject(new Error('OWNED_SOCKET_ERROR')); }, { once: true });
  });
  socket.addEventListener('message', event => {
    const value = JSON.parse(event.data);
    if (value.method === 'Network.requestWillBeSent') {
      const address = new URL(value.params.request.url);
      result.observedTargetRequests.push({ method: value.params.request.method, url: address.href,
        resourceType: value.params.type });
    }
    const request = pending.get(value.id);
    if (!request) return;
    pending.delete(value.id);
    clearTimeout(request.timer);
    if (value.error) request.reject(new Error('OWNED_CDP_COMMAND_FAILED'));
    else request.resolve(value.result);
  });
  result.browserVersion = await call('Browser.getVersion');
  check(result.browserVersion.product.endsWith('/160.0.8195.19'), 'BROWSER_VERSION_MISMATCH');
  await call('Page.enable');
  await call('Network.enable');
  const navigation = await call('Page.navigate', { url: fixtureUrl });
  check(!navigation.errorText, 'OWNED_FIXTURE_NAVIGATION_FAILED');
  let measured;
  for (let index = 0; index < 70; index++) {
    const snapshot = await call('Runtime.evaluate', { expression: `(() => {
      const heading=document.querySelector('h1');
      const rect=heading?.getBoundingClientRect();
      return { url:location.href, readyState:document.readyState,
        heading:heading?.innerText,headingVisible:!!rect && rect.width>0 && rect.height>0,
        marker:document.querySelector('#marker')?.innerText,
        navigatorLanguage:navigator.language,languages:Array.from(navigator.languages),
        timezone:Intl.DateTimeFormat().resolvedOptions().timeZone,
        viewport:{innerWidth,innerHeight,outerWidth,outerHeight,devicePixelRatio},
        userAgent:navigator.userAgent,documentLanguage:document.documentElement.lang };
    })()`, returnByValue: true, awaitPromise: false });
    check(!snapshot.exceptionDetails, 'OWNED_DOM_READ_FAILED');
    measured = snapshot.result.value;
    if (measured.readyState === 'complete' && measured.marker === marker) break;
    await delay(100);
  }
  result.measured = measured;
  check(measured.url === fixtureUrl && measured.readyState === 'complete' && measured.marker === marker
    && measured.heading === 'Owned T19 Chrome fixture' && measured.headingVisible, 'OWNED_FIXTURE_CONTENT_MISMATCH');
  check(result.observedTargetRequests.every(request => request.method === 'GET'
    && new URL(request.url).origin === new URL(fixtureUrl).origin), 'NON_LOOPBACK_TARGET_REQUEST');
  result.status = 'PASS_NATIVE_OWNED_CFT160_FIXTURE';
  result.draftEnvironmentMatch = {
    navigatorLanguage: measured.navigatorLanguage === 'en-US',
    timezone: measured.timezone === 'UTC',
    innerViewport: measured.viewport.innerWidth === 900 && measured.viewport.innerHeight === 700,
  };
  result.addedInputCommands = result.commands.filter(method => method.startsWith('Input.')).length;
} catch (error) {
  result.error = error.message;
} finally {
  if (socket?.readyState === WebSocket.OPEN) {
    try { await call('Browser.close'); } catch (error) { result.browserCloseError = error.message; }
    socket.close();
  }
  const outcome = await Promise.race([childExit, delay(7000).then(() => null)]);
  if (outcome === null) {
    const currentCommand = execFileSync('ps', ['-p', String(child.pid), '-o', 'command='], { encoding: 'utf8' }).trim();
    check(currentCommand.includes(`--user-data-dir=${profile}`) && currentCommand.includes(chrome),
      'CLEANUP_OWNED_PROCESS_IDENTITY_MISMATCH');
    child.kill('SIGTERM');
    result.fallbackTerminatedOwnPrimary = true;
    await Promise.race([childExit, delay(5000)]);
  }
  result.chromeExited = child.exitCode !== null || child.signalCode !== null;
  const finalListing = processListing();
  result.ownedProfileProcessPidsRemaining = finalListing.split('\n').filter(line => line.includes(`--user-data-dir=${profile}`))
    .map(line => Number(line.trim().split(/\s+/u)[0]));
  result.preexistingChromePreserved = preexisting.every(prior => primaryChrome(finalListing)
    .some(current => current.pid === prior.pid && current.commandSha256 === prior.commandSha256));
  result.preexistingPrimaryChromeCount = preexisting.length;
  if (result.chromeExited && result.ownedProfileProcessPidsRemaining.length === 0) {
    check(realpathSync(profileRoot) === profileRoot && realpathSync(profile) === join(profileRoot, 'profile'),
      'PROFILE_REMOVAL_IDENTITY_CHANGED');
    rmSync(profile, { recursive: true });
    result.profileRemoved = !existsSync(profile);
  } else {
    result.profileRemoved = false;
    result.status = 'OWNED_CLEANUP_INCOMPLETE';
  }
  await new Promise(resolve => server.close(resolve));
  result.fixtureRequests = requests;
  writeFileSync(join(output, 'chrome.stderr'), stderr, { flag: 'wx' });
  result.stderrSha256 = sha(Buffer.from(stderr));
  result.childExitCode = child.exitCode;
  result.childSignal = child.signalCode;
  writeFileSync(join(output, 'fixture.html'), html, { flag: 'wx' });
  writeFileSync(join(output, 'raw.json'), JSON.stringify(result, null, 2) + '\n', { flag: 'wx' });
}

console.log(JSON.stringify({ status: result.status, error: result.error ?? null, measured: result.measured,
  cleanup: result.chromeExited && result.profileRemoved && result.ownedProfileProcessPidsRemaining.length === 0 }));
if (result.status !== 'PASS_NATIVE_OWNED_CFT160_FIXTURE' || !result.preexistingChromePreserved || !result.profileRemoved) {
  process.exitCode = 1;
}
