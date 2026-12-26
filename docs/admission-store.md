# Admission and retained runs

Decision Browser 1.0.0 handles one active run at a time through the end of
browser cleanup. Its scope, pending proposal, worker, form response and
cancellation flag belong to that run. A new start returns `busy` while
the active slot is occupied. After cleanup, completed results and artifacts
remain readable by run ID for 120 seconds. The server can admit a new task
during that period, subject to its retention limits. Restarting the process
loses the retained state and changes the instance ID.
[MCP retention and recovery](mcp-compatibility.md)

The standard-form channel binds the current run ID, proposal ID, canonical
digest, exact form ID and deadline. The server checks strict `reviewed: true`
content after an `accept` response. It rechecks expiry and cancellation before
allowing the worker to continue. Responses for another request, stale proposals,
replay and URL-only elicitation provide no admission.

Each mutating input revalidates its observed target and semantic destination.
Cancellation prevents later dispatch and asks owned browser resources to close.
A cleanup failure is returned as `outcome_unknown` with `cleanup_unknown`.
Read that result and reconcile effects before another logical task.

Version 1.0.0 keeps the `task_scope` startup default introduced in 0.4.0
for exact-origin tasks in isolated Chrome or in a new tab in an explicitly
selected Chrome session. The operator can select `standard_form` to request
scope confirmation. Version 0.3.0 defaulted to `standard_form`.
[Mode guide](task-scoped-admission.md)

The native implementation and regression tests are in
[product_mcp.rs](../src/product_mcp.rs) and [stdio tests](../tests/product_mcp.rs).
The pre-migration design is preserved in
[the pinned source](https://github.com/HaffASE/decision-browser/blob/7babeb4114130e1bf97bd0f23599405b70965372/docs/admission-store.md).
