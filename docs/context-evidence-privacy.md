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

## Model-free page extraction

The optional `start_task.request.extract` path reads one page into a bounded
`page_extract` artifact without creating a model-provider session. The selected
admission policy still applies. Supply an empty `values` object and leave
`visual` false. Independent checks can verify the page; without checks, the
artifact is `completed_unverified`, not proof that a broader goal succeeded.

Extraction reads visible content from the main document's light DOM. It does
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

Extraction is constrained to GET and HEAD requests to the starting origin, and
the capture stays bound to the first requested document. A redirect, reload
or document replacement invalidates it. The full starting URL, including a
fragment when supplied, stays within the scope and privacy checks. The page's initial GET and its
same-origin requests can still cause server-side effects; "read-only" describes
the browser interaction, not a guarantee about the site's server. Inspect the
destination and resulting artifact as you would other page evidence.

[Security](../SECURITY.md) · [Provider configuration](providers.md)
· [Runner](../src/task_runner.rs)
