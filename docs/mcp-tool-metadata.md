# MCP tool discovery

Decision Browser 1.0.0 advertises seven `tools/list` definitions. It
accepts the original unkeyed requests and adds optional confirmation and keyed
startup to `start_task`. Discovery derives `browser_run` from the task schema
and its output schema. The runtime validates the advertised inputs before
work starts. Review the response and retention changes before upgrading a
client that uses the 0.4.0 schemas.
[MCP compatibility](mcp-compatibility.md#upgrading-from-040)

- `browser_run` starts a task from flat arguments and returns its snapshot on
  completion, a pending proposal or 60 seconds of waiting.
- `start_task` starts one asynchronous run. Retry keyed starts with the
  original key pair and request. For unkeyed starts, coordinate callers and
  try `get_task` without an ID after a lost response.
- `get_task` polls an exact run ID. Without an ID it recovers the current run,
  or the most recent completed run. A missing or expired run provides
  insufficient evidence about prior browser effects.
- `present_admission` uses the exact run ID, proposal ID and digest from the
  pending proposal. The client presents its scope form to the user.
- `cancel_task` revokes admission and requests cancellation. Poll until cleanup
  reaches a terminal result.
- `read_artifact` reads server-owned evidence with bounded whole or ranged
  envelopes and SHA-256 checksums.
- `capabilities` reports modes, actions, provider prerequisites and policy.
  Its `server_version` identifies the responding process build, matching
  `initialize.serverInfo.version`. Older servers may omit that field.

## Two workflows

`capabilities.workflows` advertises the supported entry points.

```json
{
  "simple": {"tool": "browser_run", "wait_seconds": 60},
  "confirmed": {"tool": "start_task", "require_confirmation": true}
}
```

`browser_run` requires flat `goal` and `start_url` arguments. Optional `values`,
`checks`, `limits` and `privacy` default to `{}`, `[]`, `{}` and `{}`. It accepts
`mode`, `find`, `extract`, `visual` and `viewports` with the same task semantics.
The default browser mode is `isolated`. It uses the same strict argument and
semantic validation as `start_task`. `require_confirmation`, `idempotency_key`
and `server_instance_id` are unavailable on this entry point.

The server holds the call until the first completed result after cleanup,
pending admission proposal, or 60 seconds of waiting. It returns the existing
`{result, pending_proposal}` snapshot. A wait timeout returns the current
snapshot and leaves the task running with its original deadline, which can be
up to 600 seconds. Retain the returned `result.run_id` and use `get_task`,
`present_admission`, `read_artifact` and `cancel_task` for that run. A pending
proposal ends the simple call before the human answers. Resume through the
existing lifecycle after presenting its form.

While the call waits, the server continues processing requests, including
`ping`, `get_task` and cancellation. `notifications/cancelled` with the outstanding
`browser_run` request ID cancels its task. After the reply, use `cancel_task`
with the run ID. A late cancellation notification for the answered request has
no task ownership.

For explicit confirmation, supply `start_task.request.require_confirmation`
with the value `true`. It adds an initial scope form under `task_scope` and
uses the configured form under `standard_form`. The confirmed request needs a
client form channel. Without one it returns
`no_supported_human_grant_channel` before starting work. The field accepts only
`true` and its presence participates in the canonical idempotency digest.
The caller cannot lower the operator's admission policy. Ordinary calls that
omit the field keep their configured behavior.

Both paths use the same executor, page checks, budgets, retention and cleanup.
`browser_run` follows `standard_form` if configured and can return an eligible
single-action proposal in isolated Chrome under `task_scope`. Unresolved actions
in existing Chrome under that policy stop without individual review. No checks
means completion remains unverified. `verification.page_checks` reports page
evidence while `verification.external_effect` remains `unknown`.

Check live discovery before use. Older servers can omit `workflows` and
`browser_run`. Use their existing `start_task` and polling contract. To require
confirmation on an older server, select its `standard_form` policy before
starting the task. A missing feature does not establish consent.

Never retry `browser_run` automatically after a lost response. Recover using
`get_task` without an ID and coordinate callers so that a newer task cannot be
mistaken for the original. A missing or expired run cannot establish which
effects happened. Use the keyed `start_task` contract when retry-safe startup
is needed.

## Find after actions

Set `browser_run.find` or `start_task.request.find` to a string such as
`"price | shipping"`. The server searches for any of the literal substrings.
It trims each term, collapses whitespace and compares text using Unicode
NFC normalization and case-insensitive matching. Repeated terms count once
during search. The pipe always separates terms. There is no regular expression
syntax or escape for a literal pipe.

The original string may contain up to 512 Unicode code points, with one to
eight terms of up to 80 code points each after trimming. Empty terms, C0
and C1 controls, DEL, `null`, arrays and requests combining `find` with
`extract` fail validation. Omit `find` to use the ordinary observation.
The original string participates in the keyed task digest, including spacing.

The first decision sees the ordinary page. After a browser action, the next
decision can use matching text from the loaded main document, including
offscreen text, open shadow roots and slotted content. Search skips hidden
content, field values, editable areas, frames and closed shadow roots. It
does not load missing rows or other pages. It can include headings and
neighboring table cells to clarify which value belongs to which item.
A complete row with at least three unambiguous columns can show each
value beside its column heading. A matching header remains eligible for
a separate hit. Matching still uses the original text.

For a textless `role="img"` in the viewport, the search can also match a
short, direct `aria-label` outside controls. Try a literal unit such as
`stars` for ratings. The label must match the query on its own. The
snippet prefers a short heading over nearby category text. A rating already
shown as text in the same item can suppress a duplicate icon. Text matches
take priority. The remaining budget can fit up to four labels. After the
first label each additional match needs a separate visible item with its
own caption. Coverage is partial when sampling icon labels.
The label describes the graphic. It does not verify the image pixels.

The scan is bounded by 10,000 node visits, depth 128, 1,000,000 UTF-16 units
of input text and 4,096 geometry checks. The model can receive up to six
snippets of up to 320 code points each, with a 3,072-byte limit on the
serialized search object. The task's input budget can reduce this further
or leave the original observation in place. A match can shorten the
viewport excerpt. The available actions and independent checks stay intact.

Within the model context, `coverage: partial` means the scan was incomplete.
`truncated: true` indicates omitted or shortened results. An empty result
cannot establish that the whole site lacks a fact. Matches guide the
current choice and are rechecked before input. They do not appear as a
search-results artifact or establish `verified` completion.

[Example request](browser-tasks.md#find-text-after-an-action) ·
[Privacy and approval](context-evidence-privacy.md#offscreen-text)

## Optional page extraction

`start_task` accepts an optional `request.extract` object. It runs the existing
admission flow and reads one requested HTTP(S) page without creating a model
provider session. Provider readiness is reported separately by `capabilities`.
Omit `extract` for the existing model-driven task behavior. In isolated mode a
single initial 301 or 308 may remove the final slash from a non-root path without
a query or fragment. The resulting URL identifies the captured document.
Extraction in `existing_chrome` refuses redirects before requesting the destination.

`extract.mode` is required and accepts `main`, `text`, `links` or `tables`.
`extract.max_bytes` is optional: it defaults to 64,000 bytes and cannot exceed
1,000,000 bytes or the task's remaining storage budget. This limit covers the
complete serialized UTF-8 JSON artifact, including its envelope. Structural
minimums are 146 bytes for `main`, 150 for `text`, 152 for `links` and 154 for
`tables`; a longer title or URL can require more. An insufficient storage
budget fails the task without publishing an artifact.

The version 1 artifact has the fields `version`, `kind`, `mode`, `url`,
`title`, `source`, `truncated`, `truncation_reasons` and `data`. `kind` is
`page_extract`. The `data` value depends on the mode:

| Mode | Captured content | `data` shape |
| --- | --- | --- |
| `main` | First visible `<main>`, otherwise first visible `<article>`, otherwise the body | `{"text":"…"}` |
| `text` | Visible text in the body | `{"text":"…"}` |
| `links` | Visible links with an `href` attribute | `{"links":[{"text":"…","href":"https://…"}]}` |
| `tables` | Visible top-level tables, rows and source cells | `{"tables":[{"rows":[{"cells":[{"text":"…","header":false,"row_span":1,"col_span":1}]}]}]}` |

Relative links, including an empty `href`, resolve against the validated
document URL.

All four modes include page-provided image descriptions in reading order,
for example `[image: Wind speed by month]`. For an HTML image, extraction
uses `alt`, falling back to `aria-label` only when `alt` is absent. For inline
SVG it uses `aria-label` or a direct plain-text `<title>`. Extraction skips
hidden images, empty descriptions, explicit `role="none"` or
`role="presentation"`, and images narrower or shorter than four CSS pixels.
It ignores the exact placeholder labels `image unavailable`, `spacer` and
`tracking pixel` regardless of case.
It does not read pixels or request a generated description.

Identical descriptions after whitespace normalization appear once per
selected text region, link or table cell. A matching visible figure caption,
link label, cell text or SVG text takes precedence over the image marker.
Ordinary repeated text, separate links and table cells are preserved.

Extraction reads the main document's light DOM. It does not traverse frames or
Shadow DOM. A truncated artifact names its limits in `truncation_reasons`;
text ends at a Unicode boundary, while links and tables retain only complete
records. A page with no matching content can still produce an empty artifact.

The browser reads the page content and evaluates `checks` in one synchronous
JavaScript call. Checks apply to the page before artifact truncation and can
refer to elements outside the selected region. Passing checks yield
`verified`; no checks yields `completed_unverified` with an artifact; failed
checks yield `verification_failed` and no artifact. Admission denial, privacy
filtering, navigation changes and resource limits also prevent publication.

The server preserves legacy, structured and resource artifact channels. Each
ranged read reports total size, offset, next offset, EOF and chunk checksum.
Chunks are at most 65,536 bytes. The whole-artifact SHA-256 stays constant
across chunks; structured/resource reads also report each chunk's SHA-256.
After cleanup completes, a new task can start immediately. Earlier results
and artifacts stay in memory for 120 seconds after completion and remain
accessible by their exact run IDs. `get_task` without an ID returns the current
run, or the most recent completed run. Cancelling an earlier completed run
returns its final snapshot and leaves the current task running.
Coordinate callers when recovering a lost start response. If another caller
started a task in between, the ID-less result may describe that newer task and
cannot establish which earlier goal ran.

One task can execute at a time, including admission and browser cleanup.
`start_task` returns `busy` while that slot is occupied. The server retains at
most 32 runs and reserves at most 100 MiB for their artifacts. A new task's
`max_stored_bytes` counts against the remaining capacity, with the usual 10 MiB
default. Extraction reserves the smaller of `max_stored_bytes` and
`extract.max_bytes`, whose default is 64,000 bytes. If that reservation or the
run count would exceed the limit, `start_task` returns `retention_limit` before
starting work. Read needed evidence and wait for completed runs to expire
before starting again. Existing results
stay available for their full retention period. A server restart loses all
results and artifacts.

The six checked-in definitions include the current request and result schemas.
`tools/list` adds the derived `browser_run` definition.
[Discovery](../contracts/generated-tools.json) · [Native validator](../src/tool_contracts.rs)

### Extraction network rules

For sites that move a section, append a temporary search parameter or
stream results over a socket, the MCP server operator can set
`DECISION_BROWSER_PAGE_RULES` at startup. Include only the lines needed.
Each line has an exact HTTPS page, one space and one permission.

```sh
DECISION_BROWSER_PAGE_RULES='https://www.bbc.com/news/business https://www.bbc.com/business
https://www.bbc.com/search +edgeauth
https://www.wolframalpha.com/input wss://gateway.wolframalpha.com/gateway' \
  decision-browser serve --admission standard_form
```

| Permission | Scope |
| --- | --- |
| HTTPS URL | The initial GET may redirect to this exact same-origin URL. Neither URL may have a query. |
| `+name` | The initial GET must already have a nonempty query without this parameter. A redirect can append only `&name=value` to the original URL. The value must be 1–4096 ASCII letters, digits or `-._~`. |
| WSS URL | Allow this WebSocket endpoint on the exact page, including page requests with a query. |

Use canonical URLs with DNS names and explicit non-root paths. Omit
credentials, ports, wildcards, query strings, fragments and trailing slashes
from the rules. Parameter names allow ASCII letters, digits, underscores and
hyphens. Invalid rules and duplicate pages prevent server startup.
Only isolated requests without a fragment can match a rule. WebSocket
and `+name` permissions apply exclusively to `extract`. An exact HTTPS
redirect can also authorize the first observation in a model-driven task.
Isolated model-driven tasks also accept the default permanent trailing
slash removal. In both cases Chrome must report a single HTTP redirect
from the starting URL to the expected destination on the observed loader.
The interactive browser can issue same-origin requests before this check.
Later actions still require their own destination checks.
The standard form displays the permission. In `task_scope` the operator
grants it at startup. Task arguments cannot change the rules.

A redirect must be a single HTTP 301, 302, 303, 307 or 308 before document
commit. Extraction checks the Location header and the actual next request,
then pins the document to its new URL. Further redirects are blocked.
The [privacy checks](context-evidence-privacy.md#model-free-page-extraction)
apply to captured data before URL cleanup.

The browser adds the WSS destination to its `connect-src` policy. Scripts can
exchange arbitrary messages and include query parameters on that path.
Existing site policies still apply. HTTP requests remain limited to GET and
HEAD on the starting origin. Within the task budget, capture waits up to
10 seconds for socket data and a 1.8-second quiet period. A quiet page
can still be incomplete. Use checks or inspect the captured evidence.

## Verification

```sh
cargo test --locked --test product_mcp
cargo test --locked --lib tool_contracts
cargo test --locked --lib product_mcp
```

The tests cover strict argument types, retained-run recovery, exact proposal
binding, form refusal/expiry, cancellation and artifact envelopes. The
[Codex cutover evidence](../fixtures/native-codex-cutover-2026-11-28.json) records
live counter acceptance, an existing disposable Chrome and public HTTPS
navigation through the client transport. Programmatic form responses are
protocol evidence. Record native user-click evidence separately.
