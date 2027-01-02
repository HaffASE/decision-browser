# Running browser tasks

[Prompts](../README.md#examples) · [MCP examples](#example-requests) · [Counter](#run-the-counter-example) ·
[Tools](#tool-reference) · [Recovery](#recover-a-run) ·
[Privacy](#browser-access-and-privacy) · [CLI](#command-line)

## Run the counter example

The [counter fixture](../examples/browser-control/counter.html) starts at
zero. Each click on `inc` adds one. The following command uses Node.js 20+
to serve just that file on the loopback interface. Run it from the repository
root and leave the terminal open during the test.

```sh
node --input-type=module <<'JS'
import { readFileSync } from 'node:fs'
import { createServer } from 'node:http'

const page = readFileSync('examples/browser-control/counter.html')
createServer((req, res) => {
  if (req.method !== 'GET' || req.url !== '/counter.html') {
    res.writeHead(404).end()
    return
  }
  res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' }).end(page)
}).listen(8765, '127.0.0.1')
JS
```

Use a configured model provider and a client with form support. Run the
[confirmed test](#confirm-a-test) or use the [prompt](../README.md#examples).
Review the origin, actions and limits before accepting. Keep the client open and review
each click if prompted. A successful run reports
`verified` for `#count` equal to `3`. This checks the final value. To establish
the exact sequence of clicks, inspect the action evidence as well.
Stop the server with Ctrl+C when finished.

The test allows four decisions, enough for three clicks and a finish if the
model takes the direct path. A different sequence can exhaust the budget.
Waiting for a form response counts against the task deadline.

## Example requests

After setup, restart your client. Check that `tools/list` includes
`browser_run` and that `capabilities` reports `server_version` as `1.0.2`.
These checks make no calls to the browser's model provider.

### Open a page

Call `browser_run` to navigate from the Python documentation home page.
This is one of the [benchmark tasks](benchmarks/2026-12-20-navigation/tasks.json).

```json
{
  "start_url": "https://docs.python.org/3/",
  "goal": "Open the Python Tutorial and stop on its overview page."
}
```

The configured model chooses the actions. Add a check for a specific
page state if you need a pass or fail result.

### Find text after an action

Search is opt-in. Use `find` on long pages, tables, catalogs and documentation
when the next choice depends on text that may be offscreen after an action.
Omit it when the necessary details are already visible.

For example, on a test page with a delivery selector, the rates
might appear several screens below the **Show details** button. Replace the
example URL with your own page and call `browser_run`.

```json
{
  "start_url": "https://example.test/product",
  "goal": "Open Show details. Choose Standard if standard shipping is free, otherwise choose Pickup.",
  "find": "price | shipping"
}
```

The model can see matches for either word with nearby text, even outside
the viewport. The search runs locally after browser actions. It keeps the
page open, leaves the scroll position alone and needs no extra model call
of its own. The model still chooses from the available controls.

After two consecutive waits with no observed change, the runner can remind
the model to use relevant matches or scroll for missing details when scrolling
is available. The hint must fit the request budget and privacy rules. A change
in the displayed search results resets the wait counter even if the viewport
stays the same. The model can still wait for a pending update.

When a scroll moves the viewport, the matching scroll option can suggest
continuing in that direction if the new view and search results still lack
the answer. After two unchanged waits and one successful scroll, the option
suggests continuing immediately if needed and keeping one decision for the
answer. Each subsequent scroll that advances in the same direction can
refresh that advice with the remaining decision count. Reversing direction
ends the sequence. The model decides whether to scroll.

After a second advancing scroll in that sequence, one wait remains available.
If that wait leaves the observation unchanged, the next menu can omit Wait
while further scrolling in that direction is available. The runner never
chooses a replacement action. Detected loading preserves Wait and resets
the sequence. A delayed update without any observable loading signal
may still look idle.

After an action exposes multiple radio options on a scrollable page, the
model can receive a reminder to verify conditional choices against the
facts. A missing detail alone cannot establish that a condition is false.

Check that `tools/list` advertises `find` before using it. With `start_task`,
place `find` inside `request`. Review the [search limits](mcp-tool-metadata.md#find-after-actions)
and [provider access](context-evidence-privacy.md#offscreen-text).
For a text artifact from a known URL, use `extract` in a separate task.

### Read and verify

If you already know the URL, `extract` reads the page without asking a model
to choose actions. This `browser_run` call checks the title and saves the text.

```json
{
  "start_url": "https://example.com/",
  "goal": "Read the main text and verify the page title.",
  "extract": { "mode": "main" },
  "checks": [{ "kind": "text", "target": "title", "expected": "Example Domain" }]
}
```

For `start_task`, pass [this example](../examples/live-readonly-task.json) as
the `request` argument. Use `read_artifact` with the returned run and artifact
IDs. You can also extract
[links, tables or all visible text](mcp-tool-metadata.md#optional-page-extraction).

### Plan follow-up reads

The optional [navigation hints](../scripts/research-navigation.mjs) and
the two helpers below run in a Node.js 20+ client. Keep one task's history
in order. Each screen is `{page, mode: 'screen', url, body}`, with a positive
page number, the observed URL and the original screen text.

- [Research follow-up](../scripts/research-followup.mjs) exports
  `researchFollowup(home, goal, pages)`. Pass the site's home URL
  (`https://github.com/`, `https://huggingface.co/` or
  `https://www.google.com/maps/`), the task description and its history.
  It can point to screens showing GitHub's star sort or Google Maps walking
  distances, or suggest what to check on a Hugging Face model card.
- [EV parking routes](../scripts/research-routes.mjs) exports
  `parkingSearch(page, landmark, locality)`. Pass a Maps search screen,
  a landmark name visible on that screen and its city or area. If it
  returns a search, check its URL before visiting it. Then call
  `parkingPlan({...search, pages, names, attempted, opened})` after each
  observation to compare walks and check tied addresses. Map listing keys
  to observed link names in `names` (for example, `p2.1` for the first
  listing on page 2). Keep arrays of attempted URLs and opened keys.

Check each suggested read against the task scope and admission policy.
Neither helper opens a page. Verify claims against the original observations.
A shared address alone cannot establish parking access or availability.

### Confirm a test

[Start the local counter](#run-the-counter-example).
Then call `start_task` from a client that supports forms. The client can ask
for approval before opening the page and again for each click. The test
passes when the page shows `3` in `#count`.

```json
{
  "request": {
    "start_url": "http://127.0.0.1:8765/counter.html",
    "goal": "Click inc three times. Stop when the count is 3.",
    "require_confirmation": true,
    "values": {},
    "checks": [{ "kind": "text", "target": "#count", "expected": "3" }],
    "limits": { "max_steps": 4, "max_provider_calls": 4, "max_seconds": 120 },
    "privacy": {}
  }
}
```

Confirmation controls **when work may begin**. A check defines **what counts
as success**. Either workflow can use checks. Both respect the server's
[approval policy](task-scoped-admission.md), so some actions can still
require a separate decision.

## Read the result

Keep `result.run_id`. Start a task once and follow the same run to completion.

| If you see | What to do |
| --- | --- |
| `queued` or `running` | Poll `get_task` with the run ID. `browser_run` can return after 60 seconds while work continues. |
| `pending_proposal` | Pass its exact identifiers to `present_admission`. Let the user answer the form, then poll again. |
| `verified` | Inspect the page checks. They establish what appeared on the page. An external effect needs separate evidence. |
| `completed_unverified` | The agent finished without an independent check. |
| `outcome_unknown` or a lost reply | [Recover the run and inspect the outcome](#recover-a-run) before considering another attempt. |

## Tool reference

Decision Browser is a Rust MCP server that communicates over stdio. Check
`tools/list` in the client and `capabilities.workflows` on the running server.
The client can restrict which tools the agent sees. See
[version compatibility](mcp-compatibility.md) before sending a new field.

| Tool | Arguments | Behaviour |
| --- | --- | --- |
| `capabilities` | `{}` | Reports browser modes, supported actions, provider prerequisites and limits. |
| `browser_run` | Flat `goal` and `start_url`, plus optional task fields | Returns a snapshot after cleanup, on a pending form or after a 60-second wait. |
| `start_task` | `request`, optionally with `require_confirmation: true` inside it | Starts one task. Keep the returned `result.run_id`. |
| `get_task` | `run_id`, optional for recovery | Reports the state and any pending proposal. |
| `present_admission` | `run_id`, `proposal_id`, `digest` | Presents the actual pending proposal to the user. |
| `cancel_task` | `run_id` | Requests cancellation and revokes approval for further actions. |
| `read_artifact` | `run_id`, `artifact_id`, optional `channel`, `offset` and `limit` | Reads evidence belonging to that run. |

The default `task_scope` policy permits ordinary actions within the agreed
origin, operations and limits. With `standard_form`, even `browser_run` starts
with a scope form. To request a form for a single test, set
`start_task.request.require_confirmation` to `true`. Omit the field to follow
the configured policy. If a required form cannot be displayed, the result
can carry `no_supported_human_grant_channel`.

A pending proposal requires a human answer. Pass the three identifiers
unchanged to `present_admission` and keep polling the same run. Under
`task_scope` an isolated task can still pause for a separate decision about
one action whose effect is unclear. The initial form does not preapprove
such actions. See [admission modes](task-scoped-admission.md) for the
rules in each browser mode.

## Recover a run

- **Covered links.** On a simple isolated task, `links_covered` means the
  first observation at the starting URL found the same element covering
  at least two same-origin links while the page was loading. The runner
  can observe the same document up to four more times, waiting 750 ms
  before each attempt while at least two seconds remain. The original
  deadline still applies. The diagnostic does not guarantee the links
  became accessible.
- **Slow reply.** When `browser_run` hands back a running task, poll
  `get_task` with `result.run_id`. The original deadline stays in force.
- **Lost start reply.** Coordinate with other callers. Call `get_task`
  without an ID to retrieve the current or most recently completed task.
  If another caller started work, the reply may belong to that newer task.
  Never automatically resubmit a browser action.
- **Uncertain outcome.** Inspect the page or independent records before
  repeating anything. Cancellation cannot undo an action already sent.
  Use [keyed startup](mcp-compatibility.md) when the client needs to retry a
  `start_task` request safely.
- **Busy server.** Only one task can run or clean up at a time. A server with
  multi-run retention allows the next task after cleanup. Previous results
  remain readable by exact ID for 120 seconds. `retention_limit` means the
  next task would exceed the 32-run or 100 MiB reservation limit. Wait for
  expiry. Restarting the server discards retained state.

### Read evidence

The default `legacy` channel returns whole artifacts up to 65,536 bytes.
Use `structured` or `resource` with `offset` and `limit` for larger results.
Verify each chunk and the final SHA-256. Extraction defaults to 64,000 bytes
and supports up to 1,000,000 bytes within the remaining storage budget.
Check `truncated` and `truncation_reasons` before treating a result as complete.

[Extraction formats](mcp-tool-metadata.md#optional-page-extraction) ·
[Tool schemas](../contracts/generated-tools.json) · [Verification](verification.md)

## Browser access and privacy

Start with `isolated` for a fresh context. To work with a signed-in session,
select its trusted `DevToolsActivePort` file through
`DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT`. The `existing_chrome` mode shares
cookies and account access. Under `task_scope` it opens a background task
tab and closes that tab on cleanup. See [browser control](browser-control-stage-one.md)
for focus, origin and cleanup constraints.

The browser can block requests and redirects outside the exact starting
origin. Keep Chrome's sandbox enabled. Recognized purchase, send, publish,
delete, transfer and booking actions are blocked. Ordinary controls can have
side effects such as autosaving. The runner rechecks the selected target
before input. Page checks establish page state. Visual diagnostics and
external effects have separate evidence.

Treat page content as untrusted. A decision provider can receive a bounded
view of the page. Keep credentials in [provider configuration](providers.md),
review [privacy controls](context-evidence-privacy.md) and inspect artifacts
before sharing them.

## Command line

Use `--project PATH` or `--global` consistently for installation management.
Close the coding client before upgrading. A conflicting change to a managed
skill or client configuration can stop an update.

| Command | Purpose |
| --- | --- |
| `setup` | Choose scope, client and provider interactively. |
| `install codex` | Register the named client. Use `claude` or `both` for other targets. |
| `configure PROVIDER` | Save a provider preset shared across projects. |
| `serve --admission standard_form` | Start stdio MCP with initial confirmation enabled. |
| `doctor --json` | Inspect local prerequisites. |
| `probe-browser` | Test Chrome communication against a local fixture. |
| `upgrade codex` or `uninstall codex` | Update or remove a managed registration. |
| `install-status` or `recover-install` | Inspect and recover an interrupted installation. |

[Install and upgrade](installation.md) · [Provider routes](providers.md) ·
[Recovery procedure](installation.md#inspect-an-interrupted-installation)

## Earlier measurements

- [24 December navigation](benchmarks/2026-12-24-repeat216/README.md) and the
  [previous full run](benchmarks/2026-12-24-final216/README.md)
- MDN studies of the [call limit](benchmarks/2026-12-24-mdn/README.md),
  [network settlement](benchmarks/2026-12-24-mdn-network/README.md),
  [section links](benchmarks/2026-12-24-mdn-luna/README.md) and
  [confirmation support](benchmarks/2026-12-24-mdn-grant/README.md)
- [Navigation timing](benchmarks/2026-12-24-latency/README.md) and Books studies of
  [link navigation](benchmarks/2026-12-24-books/README.md) and
  [Chrome shutdown](benchmarks/2026-12-24-books-cleanup/README.md)
- [23 December navigation, per-model costs and paired times](benchmarks/2026-12-23-ultrafast/README.md)
- [22 December navigation, standalone Terra and 21 browser scenarios](benchmarks/2026-12-22-navigation/README.md)
- [21 December navigation and standalone Terra](benchmarks/2026-12-21-navigation/report.md)
- [20 December navigation](benchmarks/2026-12-20-navigation/report.md)
- [Development MCP qualification](benchmarks/2026-12-01-development-mcp/report.md)
- [Published 0.4.0 through MCP](benchmarks/2026-12-01-product-0.4.0/report.md)
- [Live browser matrix for 0.3.0](benchmarks/2026-11-28-live-0.3.0/report.md)
- [Native Codex acceptance](benchmarks/2026-11-28-live-0.3.0/codex-acceptance.json)
- [UI settlement timings on Linux and macOS](benchmarks/2026-11-28-ui-settlement/report.md)
- [Earlier browser matrix](benchmarks/2026-11-17-browser-matrix/report.md),
  [failure reruns](benchmarks/2026-11-17-browser-remediation/report.md) and
  [OpenCode Console runs](benchmarks/2026-11-17-opencode-console-matrix/report.md)
