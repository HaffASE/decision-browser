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
   recover the retained run. A missing run does not establish what happened.
2. Poll `get_task` with the run ID. Under `standard_form`, when it returns a
   pending proposal, call `present_admission` with the exact run ID, proposal ID,
   and digest. The host
   asks the user to review the scope. In an isolated browser, that confirmation
   covers ordinary actions within the accepted scope. Under `standard_form`,
   unresolved effects and actions in existing Chrome receive individual review.
   The agent must never submit the host's answer or synthesize its `reviewed` value.
3. Read evidence by artifact ID using `read_artifact`. Report the functional
   result separately from any visual diagnostics. A result of `outcome_unknown`
   requires inspecting the browser before deciding whether another run is safe.
4. If asked to stop, call `cancel_task` for the retained run and poll until
   cleanup finishes. Preserve the original request limits throughout the run.

Never pass credentials, session data, or unrelated form values to the server.
