# Decision Browser 1.0.0 candidate

## Upgrade from 0.4.0

1. Close the coding client. Use a [local npm package](installation.md#install-through-npm),
   a [verified native archive](native-installation.md#verify-and-install) or a
   [source build](../README.md#quick-start). The published 0.4.0 package
   installs the previous version.
2. Run the new executable with `upgrade both --project /absolute/path/project`.
   Select `codex` or `claude` for a single client. For a user installation
   replace `--project PATH` with `--global`. Keep the original installation scope.
3. Run `doctor` and `install-status` with that scope. Check the registered
   runtime version, then restart the client and confirm that
   `capabilities.server_version` reports `1.0.0`. Check `tools/list` for
   the tools your client permits. A custom allowlist can exclude new tools.

## Choose a workflow

The six existing tool names and unkeyed requests remain available.
Use `browser_run` with flat arguments for an ordinary goal. It returns a
snapshot on completion, handoff or after 60 seconds. If the run is still
active, poll `get_task` with its `run_id`.

Use `start_task` for more control. Set `request.require_confirmation` to
`true` to request a scope form for one task. The default remains `task_scope`.
Upgrades preserve an explicit `standard_form` selection. Individual actions
can still require approval. See the [workflow examples](../README.md#examples).

## Update MCP clients

- Keep each `run_id`. A new task can start after cleanup while earlier
  results and artifacts remain available for 120 seconds. Without an ID,
  `get_task` selects the active run or the most recently completed one.
- For retryable startup, send `idempotency_key` and `server_instance_id`
  alongside `request` on `start_task`. Follow the [recovery rules](mcp-compatibility.md)
  after a lost reply. In-memory run records do not survive a server restart.
- Allow an object in `result.recovery` as well as a string or null,
  `unknown` in `result.effect_guarantee` and an optional `result.verification`.
  Page checks establish only what the browser observed. Without checks,
  completion alone cannot verify an external effect.

## Browser behavior

Same-origin navigation handles delayed page updates. When the task names
a destination before a form action, the browser waits for that transition
and locates the control again. It avoids dispatching the same choice twice
in a phase even when the page is slow or reverts a selection. Text entry
checks focus around the selection shortcut for both supplied and generated
text. If the outcome is uncertain, [inspect the run](browser-tasks.md#recover-a-run)
before trying the action again.
