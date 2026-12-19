# Admission modes

The server operator selects an admission mode at startup. MCP task arguments
can request additional confirmation for a task while retaining that policy. Version 0.4.0 defaults to `task_scope` for
server startup and new managed installations. Version 0.3.0 defaulted to
`standard_form`.

```sh
decision-browser serve
decision-browser serve --admission task_scope
decision-browser serve --admission standard_form
```

An explicit startup argument or matching saved project policy selects its
configured mode. For managed registrations, select a mode through `setup`,
`install` or `upgrade`.

```sh
decision-browser setup codex --global --admission standard_form
decision-browser upgrade codex --global --admission task_scope
```

An explicitly selected mode is recorded per client and retained across later
managed installations and upgrades. An older registration with no recorded
choice adopts `task_scope` when upgraded to 0.4.0. Select the installation
with `--project PATH` or `--global` when managing its admission mode.

## Choose a workflow

Use `browser_run` for a goal call with a bounded wait, or `start_task` with
`request.require_confirmation: true` for explicit scope confirmation before
navigation. Both follow the configured admission mode. Read
[the workflow contract](mcp-tool-metadata.md#two-workflows) and live
`capabilities.workflows` before use. These entry points are available in the
development build. Published 0.4.0 uses `start_task` and polling.

Under `task_scope`, explicit confirmation adds an initial form for that run.
Accepting it preserves the exact origin for isolated and existing Chrome tasks.
Ordinary same-origin actions then use the task policy. Eligible unresolved
actions in isolated Chrome still need their own confirmation. Unresolved actions
in existing Chrome under `task_scope` stop without individual review.
Under `standard_form`, the existing initial form satisfies the request, with
individual action review in existing Chrome. Approval keeps the original task
limits and deadline. Later tasks that omit the flag use the configured policy.

Only `true` is accepted for `require_confirmation`. A client without form
support receives `no_supported_human_grant_channel` before an explicitly
confirmed task starts. The agent presents the actual proposal and lets the
user answer it. A task argument cannot supply that answer.

## Task scope

`task_scope` admits ordinary actions within the task's exact initial origin,
operations, budgets and deadline. Its returned `admission_class` identifies the
operator-selected policy. Ordinary startup proceeds without a form.
Consequential, foreign-origin or unsupported actions stop according to their
classification.

In the development build, an eligible scripted control with an unresolved
effect in isolated Chrome pauses the same run for one action confirmation.
Read `pending_proposal` and call `present_admission` with its exact `run_id`,
`proposal_id` and `digest`. The client presents a form for that action. The
human response allows one browser input operation and acknowledges the residual
risk of its page-defined handler. Its external effect remains `unknown` until
independently verified. The worker checks the original document and DOM target
again after the response. A replaced document or element invalidates the step.
The run keeps its original limits and deadline during the pause.

Each later eligible unresolved isolated action needs its own confirmation.
A client without a form channel stops with `no_supported_human_grant_channel`.
Unresolved controls outside this bound isolated path stop with
`task_scope_expansion_required`.
`capabilities.action_confirmation` reports the supported scope and the current
client's form capability.

When the task-scope admission gate rejects a proposal, the completed run's
`evidence` includes its operation and a coarse cause, for example
`task_scope_denied operation=click cause=unresolved_effect`. Other gate
causes are `origin_not_admitted` and `classification_not_admitted`.
The terminal reason remains `task_scope_expansion_required`. The diagnostic
uses fixed protocol terms and omits the page text, target, URL and field values.

`isolated` uses a fresh browser context. To enable `existing_chrome`, set
`DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT` in the server environment to the
absolute path of the selected Chrome session's `DevToolsActivePort` file. The
task shares that profile's account access and runs in its own background tab,
which it closes at the end. The coding client controls access to the MCP tools.
See the [Chrome setup](installation.md#existing-chrome).

Read the connected server's `capabilities` for available modes and operations.
To work on a different origin, start a separately agreed task there with its
own finite limits and admission.

## Standard forms

Select `standard_form` to request scope confirmation. Start a task once and
poll its retained run. When `pending_proposal` is present, call
`present_admission` with its exact identifiers. The coding client asks the user
to review the goal, origin, operations and limits. For an isolated task, the
accepted form covers ordinary actions at that exact origin until the task
deadline. Controls with unresolved effects and actions in existing Chrome are
reviewed individually. The agent must never synthesize a host response or its
`reviewed` value.

In a managed Codex registration, `start_task` queues the request directly and
`present_admission` opens the form. That form controls when provider and
browser work can begin.

The accepted form is bound to the live proposal and expiry. Decline, cancel,
expiry and unsupported form clients stop with a specific reason. Protocol
acceptance alone provides no evidence of a native user click.

## Cancellation and uncertainty

Use `cancel_task` for the retained run and poll while cleanup is pending.
An already dispatched effect can have happened before cancellation. Inspect
`terminal`, `reason`, `recovery` and evidence together. Reconcile unknown outcomes
before deciding whether another run is appropriate.

For retry-safe startup in the development build, supply the optional top-level
`idempotency_key` and current `capabilities.server_instance_id` together on
`start_task`. The same pair and canonical request recover the original run.
Consumed keys remain reserved for the lifetime of that server instance, even
after the result expires. Restarting the server changes the instance ID and
rejects the old pair. See the [MCP lifecycle](mcp-compatibility.md) for capacity,
conflict and expiry behavior.
