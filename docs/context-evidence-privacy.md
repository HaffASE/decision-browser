# Model context and evidence

The configured provider receives the bounded page representation and action
choices needed for the current task. Page labels, destinations and text are
untrusted data. They cannot grant admission or change the requested goal.

Sensitive form controls are excluded from ordinary choices and provider state.
Known field text should be supplied through `values`. The runner checks requested
blocked literals before transferring context or retaining its corresponding
public result. Privacy checks add a local boundary around the selected context.

Review the provider route, endpoint and stored credential before using a private
site. Existing Chrome shares its selected browser account. Page text can contain
sensitive material outside known controls or blocked literals.

Functional check reports and bounded geometry are retained as local artifacts.
Unsafe pixels are withheld, and visual diagnostics report their own incomplete
state. Access artifacts using the server's returned ID and range metadata.
Inspect evidence before sharing it with another party.

## Offscreen text

Enabling [`find`](mcp-tool-metadata.md#find-after-actions) lets the decision
model receive matching text and nearby context from outside the current
viewport after actions. A short accessible label on a matching icon in
the viewport can also reach the model, even if the label is not displayed
as text. A hosted provider can receive signed-in content
when you use `existing_chrome`. Headings or other cells in a matching row
may themselves contain sensitive details. Use this option only on pages
whose content you can share with the configured provider.

The original search string is part of the initial admission scope and
appears in the form when that scope requires confirmation. The option
preserves the configured admission policy and action restrictions.
`privacy.blocked_literals` applies to the query before admission and to
the matching content before model transfer. The filter cannot identify
arbitrary sensitive text. Search results are local to the current decision
and are excluded from the public task result and evidence artifacts.

Chrome can render light DOM text through an inaccessible slot in a closed
shadow root. The browser checks shallow host metadata for the proposed
matches and their captions locally. The collector budgets for encoded
attributes and shared ancestors. The client also checks the returned
descriptors against the 32 KiB limit. An opaque host or an oversized
response suppresses the search results. If a further optional icon would
exceed the local budget, sampling stops at the preceding verified item.
No host metadata is included in the model input.

## Model-free page extraction

The optional `start_task.request.extract` path reads one page into a bounded
`page_extract` artifact without creating a model-provider session. The selected
admission policy still applies. Supply an empty `values` object and leave
`visual` false. Independent checks can verify the page; without checks, the
artifact is `completed_unverified`, not proof that a broader goal succeeded.

Extraction reads visible content from the main document's light DOM, including
[text descriptions of visible images](mcp-tool-metadata.md#optional-page-extraction).
These descriptions come from the page and may contain text that is not
visually displayed. Treat them as untrusted page content. Extraction does
not traverse frames or Shadow DOM, and excludes form controls and hidden,
private-marked or non-visible content. Link URLs in the artifact have their
query strings and fragments removed. These rules reduce exposure, but do not
detect arbitrary personal or sensitive text in visible page content. Review
the artifact before sharing it.

The blocked-literal filter checks the requested goal and starting URL before
navigation, then checks the raw captured data before URL sanitation and checks
the encoded artifact again. If a blocked literal occurs in the raw page data,
the complete artifact is withheld; extraction does not publish a partial
artifact. This ordering can reject a value in a URL query even though query
strings are removed from the exported URL.

Extraction permits HTTP GET and HEAD requests to the starting origin.
Existing Chrome extraction rejects all redirects. In isolated mode a
permanent 301 or 308 on the initial GET may remove a single trailing slash
from a non-root path with no query or fragment. Capture then uses that exact
URL. The operator can also authorize one exact same-origin redirect or the
addition of one named query parameter in isolated mode. Exported URLs omit
query strings. If the appended value appears verbatim in the captured title,
content or cleaned URLs, publication is blocked even when the byte limit
would truncate that value. This automatic check ignores artifact field
names and fixed metadata. Other redirects, reloads and document replacements
invalidate capture.
Scope and privacy checks include the full starting URL and any fragment.
Even a GET can have server-side effects.

The operator can explicitly [allow a WebSocket endpoint](mcp-tool-metadata.md#extraction-network-rules)
for one isolated page. Its scripts can send arbitrary messages and query
parameters to that endpoint, including data they read from the page.
Blocked literals filter evidence and do not inspect those messages. Only
enable the rule when both destinations are trusted for the task. The browser
uses message timing to wait for rendering and extracts the resulting DOM.
It does not add socket frames to artifacts or logs.

[Security](../SECURITY.md) · [Provider configuration](providers.md)
· [Runner](../src/task_runner.rs)
