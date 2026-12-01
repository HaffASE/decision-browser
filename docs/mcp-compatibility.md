# MCP compatibility

The retention and `server_version` changes below are in the development
build. Published 0.4.0 retains one run and its artifacts until expiry.

Decision Browser implements JSON-RPC stdio MCP in Rust. The server advertises
protocol version `2025-11-25` and six tools. Its checked-in discovery schemas
preserve the public input and output fields.

`capabilities.server_version` identifies the responding process build and
matches `initialize.serverInfo.version`. It can differ from the newly installed
binary until the client restarts its MCP connection. Older servers may omit it.

Arguments use strict JSON types and reject unknown fields. A JSON-encoded object
inside a string fails validation. An omitted or JSON-null `get_task.run_id`
recovers the current run, or the most recent completed run. Earlier completed
runs require their exact IDs. Tool domain errors use `isError: true` and the
fixed `{"error": "code"}` envelope.
Callers should coordinate lost-response recovery. Another caller can start a
newer task before recovery, so the ID-less snapshot alone cannot identify the
original goal.

After browser cleanup, the next task can start while prior results and
artifacts remain readable for 120 seconds after completion. The server admits
one active task and retains at most 32 runs with a 100 MiB artifact reservation
limit. `busy` means a task is active or cleaning up. `retention_limit` means
starting another task would exceed the retained run count or artifact capacity.
Ordinary tasks reserve `max_stored_bytes`; extraction reserves the smaller of
that limit and `extract.max_bytes`.
Preserve needed evidence and wait for completed runs to expire before starting
again. Cancelling a completed run returns its final snapshot without affecting
another run. Restarting the server loses the retained state.

Version 0.4.0 defaults to `task_scope`, which starts ordinary tasks
without an admission form. Standard-form admission is optional and uses
`elicitation/create`. The client must support form
elicitation. Each response binds its form ID, pending proposal, digest and
expiry, with strict `reviewed: true` content. Decline, cancel and expiry retain
their terminal reason after worker cleanup. URL-only clients receive an explicit
unsupported-grant result.

## Optional model-free extraction

Page extraction uses the existing `start_task` request and `read_artifact`
response. It adds no MCP tool: it extends the `start_task` input and
`capabilities` output schemas; the other four tool schemas stay unchanged.
`request.extract` is optional; when present, it must be an object containing a
required `mode` (`main`, `text`, `links` or `tables`) and optional integer
`max_bytes`. The object is closed to unknown fields. The default limit is
64,000 bytes; the maximum is 1,000,000 bytes, further bounded by the task's
stored-artifact budget. Mode-specific structural minimums are 146, 150, 152
and 154 bytes, respectively.

Set `values` to `{}` and leave `visual` false (or omit it). Keep the required
`checks`, `limits` and `privacy` fields. The selected admission mode applies.
Under `standard_form`, the extraction proposal lists only `navigate` and `read`.
A rejected or expired
admission does not start page capture. Extraction does not call a configured
provider, and works when no provider is ready. If `extract` is omitted, the
existing model-provider requirement remains.

The initial requested HTTP(S) URL identifies the document to read. A redirect,
history URL change or document replacement invalidates capture, including a
same-origin redirect. Extraction does not follow links or inspect frames or
Shadow DOM. It captures only the page's main-document light DOM and returns a
version 1 `page_extract` JSON artifact through the existing artifact channels.
Use `capabilities` to discover the advertised extraction modes and limits.

Run native stdio and lifecycle tests after changing the protocol.

```sh
cargo test --locked --test product_mcp
cargo test --locked --test protocol
```

The [Codex acceptance example](../examples/codex_acceptance.rs) exercises the
actual client transport and programmatically responds to forms. Native user
interaction requires a separately observed client acceptance test.
[Discovery schemas](../contracts/generated-tools.json)
