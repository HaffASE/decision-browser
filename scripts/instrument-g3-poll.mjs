// Build a disposable source tree for the G3-reverse scheduling fault.
// The paired qualification uses unmodified release binaries, never this tree.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {appendFileSync, mkdirSync, readFileSync, unlinkSync, writeFileSync} from 'node:fs';
import {join, resolve} from 'node:path';

const [revision, destination, extra = '0'] = process.argv.slice(2);
assert(['0','35'].includes(extra));
assert.match(revision, /^[0-9a-f]{40}$/);
const root = resolve(destination);
mkdirSync(root);
const archive = join(root, 'source.tar');
execFileSync('git', ['archive','--output',archive,'--format=tar',revision]);
execFileSync('tar',['-xf',archive,'-C',root]);
unlinkSync(archive);

appendFileSync(join(root,'src/browser/action_reads.rs'), `
impl ActionReads {
    pub(super) fn two_pending(&self) -> bool {
        self.requests.values().filter(|r| r.allowed && !r.finished).count() == 2
    }
}
`);
const browser = join(root,'src/browser.rs');
const source = readFileSync(browser,'utf8');
const probe = source.indexOf('    fn call_ui_probe(');
const call = source.indexOf('        self.call_with_deadlines(',probe);
assert(probe >= 0 && call > probe && call < source.indexOf('    fn call_with_deadlines(',probe));
// The first two guards run on entry and before queueing. Suspend on the
// next guard at or just past the original deadline. All real checks still run.
const delay = `        let pause = params["expression"].as_str().is_some_and(|s| s.contains("__matrixSettle?.poll()"))
            && self.action_reads.as_ref().is_some_and(ActionReads::two_pending);
        let calls = std::cell::Cell::new(0);
        let guard = &|| {
            calls.set(calls.get() + 1);
            if pause && calls.get() == 3 {
                thread::sleep((deadline + Duration::from_millis(${extra})).saturating_duration_since(Instant::now()));
                std::fs::File::create_new(std::env::temp_dir().join("g3-delay-fired"))?;
            }
            guard()
        };
`;
writeFileSync(browser, source.slice(0,call)+delay+source.slice(call));

// Witness the pause before the local driver removes its per-attempt directory.
// Use the same current diagnostic driver and reporter for both source archives.
for (const name of ['action-readiness-fixtures.mjs','verify-action-readiness.mjs']) {
  writeFileSync(join(root,'scripts',name),readFileSync(new URL(name,import.meta.url)));
}
const driver = readFileSync(new URL('action-readiness-ab.mjs',import.meta.url),'utf8');
const cleanup = '    rmSync(dir, {recursive:true,force:true});';
assert.equal(driver.split(cleanup).length,2);
writeFileSync(join(root,'scripts/g3-diagnostic.mjs'), `import {existsSync} from 'node:fs';\n`+
  driver.replace(cleanup,`    const fired = existsSync(join(dir,'g3-delay-fired'));
    recordDelay(id, side, fired);
${cleanup}
    assert.equal(fired, side === 'B', 'unexpected delay witness');`) +
  `\nfunction recordDelay(id,side,fired) {
  appendFileSync(path('delays.jsonl'), JSON.stringify({id,side,fired})+'\\n');
}\n`);
