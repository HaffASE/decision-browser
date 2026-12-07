# MCP tool discovery

The six `tools/list` definitions preserve the public protocol's descriptions,
argument types, annotations and response schemas. The runtime validates the
same advertised inputs before work starts.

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

The six checked-in definitions come from the migration's captured discovery.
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
