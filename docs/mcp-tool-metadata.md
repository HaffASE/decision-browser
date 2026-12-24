# MCP tool discovery

The development server advertises seven `tools/list` definitions. The six
existing tools retain their public contracts, with the optional confirmation
request added to `start_task`. Discovery derives `browser_run` from that task
schema and its output schema. The runtime validates the advertised inputs
before work starts.

- `browser_run` starts a task from flat arguments and returns its snapshot on
  completion, a pending proposal or 60 seconds of waiting.
- `start_task` starts one asynchronous run. Recover a lost response with
  `get_task` without an ID and retain the current run.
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
`mode`, `extract`, `visual` and `viewports` with the existing task semantics.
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
evidence while the legacy `verification.external_effect` remains `unknown`.

Development hosts advertise `capabilities.verification_v2` with `version: 2`
and `business_observer`. The optional task field `verification_goal` selects
`business`, `page` or `unspecified`. Business execution requires a matching
trusted host plan. A missing observer or plan returns `verification_unavailable`
before input. Page and unspecified tasks permit observation only. `extract`
cannot be combined with this field. Check capabilities first and
keep the requirement when recovering a rejected or interrupted task.

The version 2 `verification` object reports `goal`, `page_checks`, `data`,
`history`, `external_effect` and `reasons` alongside `version: 2`.
Business success requires independent page, stored-data and operation-history
checks. A missing source keeps the result unverified. After a possible save,
the planned operation permits only reading and reconciliation, which prevents
a second save and form for the same operation. Separate legitimate actions
need separate host plan entries. All task response surfaces share this result
schema. Calls omitting `verification_goal` retain the legacy contract.
[Business verification](mcp-compatibility.md#version-2-business-verification)

Check live discovery before use. Older servers can omit `workflows` and
`browser_run`. Use their existing `start_task` and polling contract. To require
confirmation on an older server, select its `standard_form` policy before
starting the task. A missing feature does not establish consent.

Never retry `browser_run` automatically after a lost response. Recover using
`get_task` without an ID and coordinate callers so that a newer task cannot be
mistaken for the original. A missing or expired run cannot establish which
effects happened. Use the keyed `start_task` contract when retry-safe startup
is needed.

## Optional page extraction

`start_task` accepts an optional `request.extract` object. It runs the existing
admission flow and reads one requested HTTP(S) page without creating a model
provider session. Provider readiness is reported separately by `capabilities`.
Omit `extract` for the existing model-driven task behavior.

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

Extraction reads the main document's light DOM. It does not traverse frames or
Shadow DOM. A truncated artifact names its limits in `truncation_reasons`;
text ends at a Unicode boundary, while links and tables retain only complete
records. A page with no matching content can still produce an empty artifact.

Independent `checks` still determine completion status. Passing checks yield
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

The six checked-in definitions originate from the migration's captured discovery
and include subsequent compatible changes. `tools/list` adds the derived
`browser_run` definition.
[Discovery](../contracts/generated-tools.json) · [Native validator](../src/tool_contracts.rs)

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
