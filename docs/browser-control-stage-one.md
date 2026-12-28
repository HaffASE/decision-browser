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
isolated world. It normalizes the name and goal to NFC and lowercase.
An adjacent letter, number, combining mark or connector punctuation on
either side rules out that occurrence, including characters represented
by two UTF-16 code units. Links outside either viewport axis can qualify. The scroll
choice exports the matching label and an opaque ID. It cannot activate
the link. Clicking requires a fresh visible target, a separate model decision
and the usual policy and geometry checks. A stale link refused before scrolling
can use the task's single re-observation. Calls and dispatched steps still count
against the task budget.

The following optimizations apply only to model-driven navigation in a
fresh isolated context without checks, visual capture, blocked literals or
an explicit request for confirmation. In this section, **simple navigation**
means that combination. A task started with `browser_run` can also include
checks, so the tool name alone does not determine which path runs.

For simple navigation, Chrome starts without a default window. The runner
creates the task page in a new browser context and installs the request
filter before navigating. The first snapshot starts its network wait while
the browser parses the document. It still checks document readiness, waits
for applicable stylesheets and validates the URL and loader before the
first model request. Chrome shutdown and profile removal stay inside the call.

During simple navigation, Chrome can reuse resources according to their
HTTP cache headers within that task. The origin filter, document response
policy and service worker bypass stay active. The browser thread handles
intercepted requests while the model chooses an action or generates text.
Each intercepted reply has a three-second write limit within the task
deadline. A model reply cannot complete an unfinished quiet interval.

For generated text on this path, the runner checks the document, visible
instructions and original field before and after generation, after any
action confirmation, and during input. A field moved to another parent,
form or slot needs a new decision even if its label and ID are unchanged.
The runner can reconsider a stale choice once before input. Once focus or
key events have started, it stops on a mismatch without replaying the input.

Existing Chrome, extraction and tasks outside simple navigation keep the
cache disabled. They do not run this concurrent network loop or the extra
generated-text checks. In all model-driven tasks, cancellation can prevent
a pending send. The runner waits for a request already handed to the
transport and accounts for its response.

### Readiness after fill and select

The [paired comparison](benchmarks/2026-12-27-input-observation/README.md)
covers macOS and Linux, including the cost of reading the page again.
There is no task, page or environment switch for this behavior.

In simple navigation, an ordinary native `fill` or `select` without an
action approval can reuse one quiet interval for its next snapshot.
Tasks with strict form checks keep both intervals and refresh their
private form bindings on each snapshot. The
browser tracks main-frame Fetch and XHR GETs from before focus. It samples
the control and its linked region again just before changing the value.
This distinguishes suggestions shown on focus from a response to input.
The isolated observer checks the original control, expected value, input
event and visible result linked by `aria-controls` or `aria-owns`.

An expanded combobox needs changed options. A select needs a changed
panel that has left the busy state. If a nonempty result panel cannot be
read at installation or just before input, revealing it cannot shorten
the wait. Two matching samples at least 10 ms
apart are required. A change in geometry or the field value alone is
insufficient. When the signal holds and no relevant read or mandatory
activity intervenes, the 150 ms network interval starts at the end of
dispatch and includes the UI polling time. The next snapshot consumes
that interval once and drains the event queue again.

Ambiguous activity or a lost signal preserves the ordinary two 150 ms
intervals, after the UI poll and at the next snapshot. A linked result
can keep the browser waiting for rendering up to 1,000 ms from dispatch
completion, even after a successful GET. The browser can take the first
sample near the end of the second interval. It still requires a matching
sample after the interval and discards the pair if the network revision
changes. A write restarts the entire quiet interval. After both intervals
a stable result can be read while a GET is still open. The browser tracks at most
64 read chains per action. Overflow disables acceleration. The soft limit
never extends the three-second settlement budget or the task deadline.
Mandatory writes, origin filtering and document checks still apply.

The client attempts to flush an optional UI probe immediately. If a fully
sent probe times out, the next command ignores the late reply by ID.
An incomplete write at the deadline still stops the task. The client
never replays the input to recover a missing observation.

Before exposing the observation, the runner checks the document, network
activity and public snapshot again. For watched inputs the isolated world
keeps the observation function on its target resolver. Each invocation
scans the live DOM with fresh target maps and visibility checks. If the
resolver is missing, the runner sends the full script. An evaluation error
still stops the read. A race can cause one full local reread
shared by DOM and network changes. Further instability stops observation.
This check sends no model request, repeats no input and leaves the task's
stale-choice retry intact. Readiness affects timing only. A timer that
starts work after the last check can still change the page. The next
action and finish decision retain their ordinary validation.

### Link navigation

A page can intercept a link click, change the URL and render the destination
on separate timers. In simple navigation, the server watches ordinary links.
Until the main frame commits a document, the server allows up to 650 ms
for the expected same-document URL change. A handler can remove the link
target, and an HTTP 204 response leaves the original page open. After the
URL matches, the server allows up to 400 ms of quiet time for rendering,
including for fragment links. Both intervals run inside the network wait
and share a 1,050 ms cap and the task deadline.

If the expected URL is still current after the full 400 ms and the event
queue has drained, the next snapshot can reuse that quiet interval. It
drains the queue again and restarts the wait on new activity. If the cap
cut the render interval short or the page left the destination, the snapshot
starts a fresh network wait.

These intervals cannot prove that a page is ready. The server still waits
for network settlement and takes a fresh snapshot. Later updates can miss
that snapshot. If the page reaches the expected URL and returns to the source
before the snapshot, the runner stops with `action_outcome_unknown` before
asking for another decision.

For an ordinary link in a simple isolated task, the browser can overlap
the final network wait with the next model request. This requires a
single native click, a direct GET with status 200, the expected main-frame
URL and loader, a finished transfer, DOMContentLoaded and a drained event
queue. The navigation wait must have run for at least 150 ms. A write,
redirect, aborted request or same-document visit prevents this overlap.

The server can send an early snapshot to the model while the remainder
of the 150 ms post-load interval elapses. Before using the decision, it
finishes the wait, drains new activity and checks the document and full
snapshot again. If the page changed, the call still counts. The runner
discards the answer and uses its single stale-choice retry. With three or
fewer calls left or the retry already spent, it waits before taking the
snapshot. This reserves room for two actions and a final decision.

For a slow, direct document request, the browser can extend the wait once.
If the destination committed just before the timeout, the browser can
take up to 200 ms to finish the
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
