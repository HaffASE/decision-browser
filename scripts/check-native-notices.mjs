// Run from the checkout root after fetching Cargo sources for both release targets.
import { execFileSync } from 'node:child_process';
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

const file = 'THIRD_PARTY_NOTICES.md';
const original = readFileSync(file, 'utf8');
const marker = '## Native dependencies\n';
if (original.split(marker).length !== 2) throw new Error('Expected one native notices section');
const crates = new Map();
const read = path => readFileSync(path, 'utf8');
const cargo = (...args) => execFileSync('cargo', [...args, '--offline', '--locked'], {
  encoding: 'utf8', maxBuffer: 16 * 1024 * 1024,
});

for (const target of ['aarch64-apple-darwin', 'x86_64-unknown-linux-gnu']) {
  // Metadata alone also includes optional crates that this build never enables.
  const metadata = JSON.parse(cargo('metadata', '--format-version', '1', '--filter-platform', target));
  const packages = new Map(metadata.packages.map(pkg => [pkg.name + ' v' + pkg.version, pkg]));
  const tree = cargo('tree', '--target', target, '--edges', 'normal,build', '--prefix', 'none');
  for (const line of tree.trimEnd().split('\n')) {
    const key = line.split(' ', 2).join(' ');
    const pkg = packages.get(key);
    if (!pkg || pkg.id !== metadata.resolve.root && !pkg.source?.startsWith('registry+')) {
      throw new Error('Review unrecognized dependency ' + line);
    }
    if (pkg.id !== metadata.resolve.root) crates.set(key, pkg);
  }
}

const texts = new Map();
function add(label, body) {
  const text = body.replace(/[ \t\r]+$/gm, '').trimEnd();
  if (!text) throw new Error('Empty notice for ' + label);
  if (!texts.has(text)) texts.set(text, []);
  texts.get(text).push(label);
}

for (const name of [...crates.keys()].sort()) {
  const pkg = crates.get(name);
  const dir = dirname(pkg.manifest_path);
  const files = readdirSync(dir, { recursive: true }).sort();
  const licenses = files.filter(f => /(^|\/)(licen[cs]e|copying|copyright|notice|unlicense)\b/i.test(f));
  if (!pkg.license || !licenses.length) throw new Error('Review licensing for ' + name);
  for (const f of licenses) {
    // Retain the MIT option for dual-licensed crates. Keep compound terms,
    // nested licenses, data licenses and copyright files independently.
    if (f === 'LICENSE-APACHE' && licenses.includes('LICENSE-MIT')
        && /^(MIT OR Apache-2.0|Apache-2.0 OR MIT|MIT\/Apache-2.0|Apache-2.0 OR ISC OR MIT|\(MIT OR Apache-2.0\) AND Unicode-3.0)$/.test(pkg.license)) continue;
    add(name + ' / ' + f, read(join(dir, f)));
  }
  // ring's LICENSE refers readers to per-file copyright notices.
  if (pkg.name === 'ring') {
    const headers = new Set();
    for (const f of files.filter(f => /\.(rs|c|h|S|asm|pl|inl)$/.test(f))) {
      for (const line of read(join(dir, f)).split('\n', 45)) {
        const text = line.replace(/^[ */#;]+/, '').replace(/\s*\*\/$/, '').trim();
        if (/^(Portions )?Copyright (\(c\) )?\d/i.test(text)) headers.add(text);
      }
    }
    add(name + ' / source headers', [...headers].sort().join('\n'));
  }
}

const output = [
  original.split(marker)[0] + marker,
  'This inventory covers the normal and build dependencies of the macOS arm64',
  'and Linux x64 Cargo builds, including build tools and procedural macros.',
  'The webpki-roots crate supplies the compiled Mozilla trust anchors.',
  'For crates offering MIT as an alternative to Apache-2.0, the MIT text is',
  'included. Identical notices are grouped by package version and file name.',
  '',
  'Run `node scripts/check-native-notices.mjs --write` in the source checkout',
  'to regenerate this section from Cargo.lock and the cached crate sources.',
  'Review changes to licensing and source attribution before distribution.',
];
for (const [text, labels] of texts) {
  output.push('', ...labels.map(label => '- `' + label + '`'), '', '```text', text, '```');
}
const expected = output.join('\n') + '\n';
if (process.argv[2] === '--write') writeFileSync(file, expected);
else if (expected !== original) throw new Error('Native notices are stale. Regenerate with --write.');
console.log(crates.size + ' external packages, ' + texts.size + ' distinct notices.');
