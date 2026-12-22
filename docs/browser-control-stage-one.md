# Browser control through CDP

The native server uses Chrome DevTools Protocol for observation, target checks
and browser input. `DECISION_BROWSER_CHROME` selects an absolute executable
when the browser is outside supported discovery paths. Keep its sandbox enabled.

## Isolated browser

An isolated task creates a fresh browser context and owns its task resources.
The task's start URL, origin, operation set and finite limits define its scope.
The runner rechecks observed controls and evaluates independent completion checks.

Forms, redirects, document navigation and network requests are constrained by the
exact-origin scope. External resources can be prevented by this policy. Sites
that require an unsupported interaction return a reason within the same limits.

## Existing Chrome

Select a Chrome debugging session through its trusted local `DevToolsActivePort`
file. `DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT` accepts its absolute path. The
server checks the file and loopback debugging endpoint before attaching.

The runner creates an acknowledged task tab in the selected context. Existing
cookies and account access are shared. Other tabs belong to the user, and task
cleanup closes its acknowledged resources. Ambiguous cleanup returns
`outcome_unknown` with a cleanup reason.

With an explicit `DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT` selection, the
`task_scope` policy admits ordinary actions without a form and creates the task
tab in the background. Focus emulation applies to the task tab's page session.
If Chrome explicitly rejects focus emulation, the task records
`browser:background_focus_emulation_unavailable` and can activate supported
HTML links with `href`, form submit buttons, checkboxes and radio buttons inside
its task page. The runner rechecks the observed control immediately before
calling `HTMLElement.click()` in the isolated world. This emits an untrusted
click event without physical pointer input or transient user activation. Sites
that require trusted input, transient activation, focus or visibility may not
work through this fallback. [The HTML Standard defines `click()` as dispatching
an untrusted synthetic click](https://html.spec.whatwg.org/multipage/interaction.html#dom-click).
If Chrome rejects background tab creation as unsupported, the task stops. The
`standard_form` policy uses the regular task tab for interactive review.

## Actions and evidence

Read `capabilities.ops` for the connected build's supported actions. The native
runner discovers controls, builds choices, binds model selections to those
choices and rechecks target semantics before input. Field values, selected
options, destination URLs and form metadata contribute to effect checks.

Observation reports rendered text in the current viewport. Controls can use
native labels, `aria-label` and bounded `aria-labelledby` references. Hidden
and private ancestors exclude text and controls. ARIA roles can reveal tabs,
options, menus, switches and similar controls. Custom controls with scripted
effects and contenteditable fields use the unresolved classification.

Isolated model tasks without explicit initial confirmation start with a
1280 × 900 browser window so desktop navigation can appear on first load.
The observer waits up to two seconds for applicable stylesheets on a new
document. A visible label can operate a standalone, unnamed checkbox that
toggles a navigation panel. The label click needs action confirmation because
it can invoke page scripts. Replacing the checkbox, panel or label invalidates
the approval.
The runner can also offer up to four scroll choices for rendered same-origin
links named in the goal, including links to other fragments of the page.
The observer matches rendered text or a public accessible name inside the
isolated world. Links outside either viewport axis can qualify. The scroll
choice exports the matching label and an opaque ID. It cannot activate
the link. Clicking requires a fresh visible target, a separate model decision
and the usual policy and geometry checks. A stale link refused before scrolling
can use the task's single re-observation. Calls and dispatched steps still count
against the task budget.

Simple navigation in a fresh isolated context lets Chrome reuse resources
according to their HTTP cache headers for the lifetime of that task. Existing
Chrome, extraction, and tasks with checks, blocked literals, visual capture
or explicit confirmation keep the cache disabled. The origin filter, document
response policy and service worker bypass stay active.

While one model request is in flight, the browser thread continues handling
intercepted requests under the task guard. This lets page loads and network
settlement progress during the decision. A model reply cannot complete an
unfinished quiet interval. Each intercepted reply has a three-second write
limit within the task deadline. Cancellation stops a pending send. The
runner waits for requests already sent and accounts for their responses.

If a fill needs a generated value, the runner checks the page text, document
and field before requesting the value and again before using it. A field
moved to a different parent, form or slot needs a fresh decision even if its
label and ID are unchanged. If the user must approve the action, the runner
repeats the check after the form closes. A stale choice or value is discarded. The runner can ask for a fresh decision once
within the existing budget for recovering from a changed target.

For an ordinary link in a simple isolated task, the browser can wait once
more for a slow, direct document request. If the destination committed
just before the timeout, the browser can take up to 200 ms to finish the
150 ms quiet interval. Both paths respect the task deadline. Neither sends
another click. The next decision requires a matching navigation and a fresh
snapshot. A finished or failed network request ends the transport wait.
If Chrome omits that terminal event for a source-page beacon, a correlated
2xx response can unblock observation only after the destination document
commits. Before asking the model for a decision, the runner checks the
snapshot URL and document loader. A mismatch stops the task. If a write
or navigation overlapped the read and the document still matches, the
runner waits and reads the page once more. It stops if that read is also
unstable. Every finish decision in simple navigation requires another live
document check, including `DONE` or `UNABLE` on the first response. These checks
respect cancellation and the task deadline.
Transport events never verify the goal or an external effect.

Open shadow roots and assigned slots participate in observation. Before input,
the runner verifies the original element and its host, root and slot chain, then
hit-tests the visible target through the open roots. Removing a host, moving a
control to another slot or covering the target invalidates the old choice.
Isolated navigation can defer offscreen shadow content until it scrolls into
view. Such snapshots are marked incomplete for progress detection.
Public CSS checks use the main document.

Supported completion checks query the resulting page independently of a model's
chosen action. Artifacts are accessed through MCP IDs. Geometry diagnostics
remain distinct from functional verification.

```sh
cargo test --locked --lib browser -- --include-ignored --test-threads=1
cargo test --locked --lib task_runner -- --include-ignored --test-threads=1
```

[Request example](../examples/browser-control-task.json) ·
[Verification](verification.md) · [Security](../SECURITY.md)
