---
name: decision-browser
description: Run bounded browser tasks through the native Decision Browser MCP server in isolated mode or an explicitly selected Chrome session.
---

# Decision Browser

Read `capabilities` and the schemas of the connected tools. Use the agreed
HTTP(S) origin in `isolated` mode. Use `existing_chrome` only with an explicitly
selected Chrome. The default `task_scope` mode admits ordinary actions in
either advertised browser mode without a Decision Browser form. For
`existing_chrome`, set `DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT` to the selected
Chrome profile's `DevToolsActivePort` file. The optional `standard_form` mode
requests scope confirmation.
Read `capabilities` for the connected server's active policy. Use
`decision-browser doctor` to check local prerequisites.

1. Call `start_task` once with the agreed URL, goal, checks, values, and limits.
   Keep its run ID. If the response is lost, use `get_task` without a run ID to
   recover the current run, or the most recent completed run. Coordinate
   callers during recovery. If another caller started a task in between, an
   ID-less result may describe that task and cannot identify the original goal.
   A missing run does not establish what happened.
2. Poll `get_task` with the retained run ID. Under `task_scope` or `standard_form`,
   when it returns an actual pending proposal, call `present_admission` with
   that proposal's exact run ID, proposal ID and digest. The host asks the user
   to review the proposed scope or specific action. Only the human may answer.
   Never submit the host's answer or synthesize its `reviewed` value. Continue
   polling the same run after the host resolves the proposal. Under `task_scope`,
   a confirmation covers only the proposed action within the original limits.
   In `standard_form`, scope approval covers ordinary actions in the isolated
   browser. Unresolved actions and existing Chrome inputs need individual review.
3. Read evidence by artifact ID using `read_artifact`. Report the functional
   result separately from any visual diagnostics. A result of `outcome_unknown`
   requires inspecting the browser before deciding whether another run is safe.
4. If asked to stop, call `cancel_task` for the retained run and poll until
   cleanup finishes. Preserve the original request limits throughout the run.

After cleanup completes, the next task can start. Earlier results and artifacts
remain available by exact run ID for 120 seconds. `busy` means the current task
is active or cleaning up. `retention_limit` means the 32-run or 100 MiB artifact
capacity would be exceeded. Read needed evidence and wait for older results to
expire before starting again.

Never pass credentials, session data, or unrelated form values to the server.
