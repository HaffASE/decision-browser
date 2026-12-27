// Create an isolated test archive. Never instrument the paired release binaries.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {mkdirSync, readFileSync, writeFileSync, unlinkSync} from 'node:fs';
import {join, resolve} from 'node:path';

const [ref, directory] = process.argv.slice(2);
assert.match(ref, /^[0-9a-f]{40}$/);
const out = resolve(directory);
mkdirSync(out);
const archive = join(out, 'src.tar');
execFileSync('git', ['archive', '--format=tar', '--output', archive, ref]);
execFileSync('tar', ['-xf', archive, '-C', out]);
unlinkSync(archive);
const browser = join(out, 'src/browser.rs');
const matrix = join(out, 'src/matrix_browser.rs');
const implementation = readFileSync(matrix, 'utf8');
const candidate = implementation.includes('self.prepare_input_window(');
const resumedFresh = readFileSync(browser, 'utf8').includes('FreshFrom(Instant)');
const replace = (s, needle, replacement) => {
  assert.equal(s.split(needle).length, 2, 'expected one measurement point');
  return s.replace(needle, () => replacement);
};
const network = '        let result = self.settle_network_with_limits(limits, wait);';
writeFileSync(browser, replace(readFileSync(browser, 'utf8'), network,
  `        #[cfg(test)]
        matrix_browser::mark_wait(match wait {
            NetworkWait::Fresh => "fresh",
            ${resumedFresh ? 'NetworkWait::FreshFrom(_) => "fresh_from", NetworkWait::ServeUntil(_) => "serve_until",' : ''}
            NetworkWait::Resume => "resume",
            ${candidate ? 'NetworkWait::Input(_) => "input",' : ''}
            _ => "other",
        });
` + network));
const dispatch = '        self.timings.dispatch += started.elapsed();';
const observe = '        self.ready_with_guard(guard)?;';
const diagnostic = readFileSync(new URL('./action-readiness-trace.rs', import.meta.url), 'utf8');
let source = replace(implementation, dispatch, dispatch + '\n        #[cfg(test)] mark_wait("dispatch");');
source = replace(source, observe, '        #[cfg(test)] mark_wait("read");\n' + observe);
source = replace(source, 'mod tests {', 'mod tests {\n' +
  replace(diagnostic, '/* opt-in */', candidate ? 'page.watch_next_input();' : ''));
writeFileSync(matrix, source + `
#[cfg(test)]
thread_local! {
    static WAITS: std::cell::RefCell<Vec<(&'static str, Instant)>> = const { std::cell::RefCell::new(Vec::new()) };
}
#[cfg(test)]
pub(super) fn mark_wait(event: &'static str) {
    WAITS.with_borrow_mut(|v| {
        if event == "dispatch" { v.clear(); }
        v.push((event, Instant::now()));
    });
}
`);
