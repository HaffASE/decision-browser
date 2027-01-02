// Run the real observer and three in-memory variants on identical local fixtures.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {pathToFileURL} from 'node:url';

const chrome = process.argv[2] || 'chromium';
const source = readFileSync(new URL('../../../assets/matrix_observation.js', import.meta.url), 'utf8');
const original = 'coveredLinks = blockers.has(blocker);';
assert.equal(source.split(original).length, 2, 'Check the observer before updating the variants');
const variants = [
  source,
  source.replace(original, 'coveredLinks ||= blockers.has(blocker);'),
  source.replace(original, `
    let root = blocker;
    for (let n = blocker, depth = 0; n && n !== document.body && depth < 8; n = n.parentElement, depth++) {
      if (n.contains(element)) break;
      if (getComputedStyle(n).position === 'fixed') { root = n; break; }
    }
    coveredLinks = blockers.has(blocker) || blockers.has(root);
    blockers.add(root);`),
  source.replace('const blockers = new WeakSet();', 'let count = 0;')
    .replace(original, 'coveredLinks = ++count >= 2;').replace('blockers.add(blocker);', ''),
];

// Every link is 40 px tall. The mask or an individual child covers its centre.
const shared = '<div class="fixed" id="A"></div>';
const split = '<span id="B"></span><span id="C"></span>';
const separate = '<span id="B" class="fixed"></span><span class="fixed" style="top:40px" id="C"></span>';
// Name, markup, expected hit IDs, signal bits (current, ||=, fixed, any), options.
const cases = [
  ['same', shared, 'AA', '1111'],
  ['repeat-first', shared + '<span class="fixed" style="top:80px" id="B"></span>', 'AAB', '1111'],
  ['repeat-apart', shared + '<span class="fixed" style="top:40px" id="B"></span>', 'ABA', '1111'],
  ['repeat-last', shared + '<span class="fixed" id="B"></span>', 'BAA', '1111'],
  ['child-parent', '<div class="fixed" id="A"><div><span id="B"></span></div></div>', 'BA', '0011'],
  ['siblings', '<div class="fixed">' + split + '</div>', 'BC', '0011'],
  ['absolute', '<div style="position:absolute;inset:0">' + split + '</div>', 'BC', '0001'],
  ['independent', separate, 'BC', '0001'],
  ['fixed-toolbar', '<div class="fixed toolbar">' + split + '</div>', 'BC', '0011'],
  ['single', shared, 'A', '0000'],
  ['not-busy', shared, 'AA', '0000', {idle: true}],
  ['foreign-second', shared, 'AA', '0000', {foreign: true}],
  ['inspect', shared, 'AA', '0000', {inspect: true}],
];

function probe(observers, fixtures) {
  const results = [];
  for (const [name, html, ids, , options = {}] of fixtures) {
    document.body.setAttribute('aria-busy', String(!options.idle));
    const links = Array.from(ids, (_, i) => {
      const href = i && options.foreign ? 'https://example.invalid/#other' : '#' + i;
      return '<a href="' + href + '">Link ' + i + '</a>';
    }).join('');
    document.body.innerHTML = links + '<aside>' + html + '</aside>';
    const hits = [...document.links].map(a => {
      const box = a.getBoundingClientRect();
      return document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2).id;
    }).join('');
    const snapshots = observers.map(observe => observe('', !!options.inspect));
    document.querySelector('aside').remove();
    const exposed = observers[0]().choices.length;
    results.push({
      name, hits, signals: snapshots.map(s => Number(!!s.coveredLinks)).join(''),
      blocked: snapshots.every(s => !s.oversized && !s.choices.length),
      loading: !!snapshots[0].loading, exposed,
    });
  }
  document.body.innerHTML = '<pre>' + JSON.stringify(results) + '</pre>';
}

const dir = mkdtempSync(join(tmpdir(), 'covered-links-'));
try {
  const page = join(dir, 'probe.html');
  writeFileSync(page, `<!doctype html><style>
    body {margin:0} a,span {display:block;width:160px;height:40px}
    .fixed {position:fixed;left:0;top:0} div.fixed {inset:0}
    .toolbar {pointer-events:none} .toolbar span {pointer-events:auto}
    </style><body><script>
    window.addEventListener('load', () => (${probe})([${variants.join(',\n')}], ${JSON.stringify(cases)}));
    </script>`);
  const output = execFileSync(chrome, ['--headless', '--disable-background-networking',
    '--user-data-dir=' + dir, '--window-size=800,600', '--dump-dom', pathToFileURL(page).href],
    {encoding: 'utf8', timeout: 30000});
  const match = output.match(/<pre>(.*?)<\/pre>/);
  assert.ok(match, 'Browser did not complete the probe');
  const results = JSON.parse(match[1]);
  assert.equal(results.length, cases.length);
  for (const [i, result] of results.entries()) {
    const [name, , hits, signals, options] = cases[i];
    console.log(result.name, result.hits, result.signals);
    assert.deepEqual(result, {name, hits, signals, blocked: true,
      loading: !options?.idle && !options?.inspect, exposed: hits.length});
  }
} finally {
  rmSync(dir, {recursive: true, force: true});
}
