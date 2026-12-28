// Diagnostic builds only. Record fixed phase names and offsets, never page
// data, CDP payloads or identifiers. The release comparison uses clean trees.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {mkdirSync, readFileSync, writeFileSync, unlinkSync} from 'node:fs';
import {join, resolve} from 'node:path';

const [revision, directory] = process.argv.slice(2);
assert.match(revision, /^[0-9a-f]{40}$/);
const root = resolve(directory);
mkdirSync(root);
const archive = join(root, 'source.tar');
execFileSync('git', ['archive','--output',archive,revision]);
execFileSync('tar',['-xf',archive,'-C',root]);
unlinkSync(archive);

function change(name, transform) {
  const file = join(root,name);
  writeFileSync(file, transform(readFileSync(file,'utf8')));
}
function before(source, needle, code) {
  assert.equal(source.split(needle).length,2,needle);
  return source.replace(needle,()=>code+'\n'+needle);
}
change('src/browser.rs', source => before(source,
  '            return response\n                .get("result")',
  `            matrix_browser::mark(match method {
                "Page.getFrameTree" => "frame",
                "Page.createIsolatedWorld" => "world",
                "Runtime.evaluate" => "eval",
                "Input.insertText" => "insert",
                _ => "other",
            });`));
change('src/matrix_browser.rs', source => {
  source = before(source, '                self.prepare_input_window(operation, target, guard)?;',
    '                PHASES.with_borrow_mut(|v| *v = vec![("start", Instant::now())]);');
  source = before(source, '            // The page can enqueue effects while the model is deciding.',
    '            mark("prepared");');
  source = before(source, '        self.timings.dispatch += started.elapsed();','        mark("dispatch");');
  source = before(source, '        self.ready_with_guard(guard)?;', '        mark("read");');
  return source + `
thread_local! {
    static PHASES: std::cell::RefCell<Vec<(&'static str, Instant)>> = const { std::cell::RefCell::new(Vec::new()) };
}
pub(super) fn mark(label: &'static str) {
    PHASES.with_borrow_mut(|v| {
        if !v.is_empty() { v.push((label,Instant::now())); }
    });
}
fn finish_phases() {
    let phases = PHASES.with_borrow_mut(std::mem::take);
    let start = phases[0].1;
    let timeline: Vec<_> = phases.iter().map(|(k,t)| (*k,(*t-start).as_micros())).collect();
    let file = std::fs::File::create_new(std::env::temp_dir().join("input-phases.json")).unwrap();
    serde_json::to_writer(file, &timeline).unwrap();
}
`;
});
change('src/action_readiness.rs', source => {
  for (const [key, needle] of [
    ['ui_done','        let ui_end = Instant::now();'],
    ['before_read','            let state = self.observe_with_guard(guard)?;'],
    ['observed','            self.timings.observe += started.elapsed();'],
    ['validated','            let original = self.same_input_document(&window);'],
    ['inspected','                stable = state == current;'],
    ['revalidated','                stable = before == self.input_revision(track_reads)\n                    && (!window.fast || self.can_credit_input());\n            }\n            if stable && original {'],
  ]) source = before(source,needle,'mark("'+key+'");');
  return before(source,'                return Ok(state);','mark("finished"); finish_phases();');
});
change('scripts/action-readiness-ab.mjs',source => before(source,
  '    rmSync(dir, {recursive:true,force:true});',
  `    if (side === 'B') {
      const timeline = JSON.parse(readFileSync(join(dir,'input-phases.json')));
      appendFileSync(path('phases.jsonl'),JSON.stringify({id,name,timeline})+'\\n');
    }`));
