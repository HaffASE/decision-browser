# Activation in the product task-scope matrix

The [preceding full matrix](../2026-12-02-full-product-matrix/report.md)
recorded six stops in `click` across Jev, Luna and Gemini on macOS and
Linux. Each row recorded one provider call, zero browser steps, no
activation events and the same diagnostic
`task_scope_denied operation=click cause=unresolved_effect`.

The original `Activate` button has `type="button"` and an `onclick`
handler. That handler makes a same-origin AJAX POST and updates the visible
status. The browser's observation has no native action destination for
that button. The policy classifies the proposed click as unresolved and
the gate stops it before dispatch. The final status check describes the
completion criterion. It supplies no information about the effect before
the click.
[Original fixture](../../../fixtures/cases.json) · [Admission policy](../../task-scoped-admission.md#task-scope)

## Native product fixture

Revision `37ecd85ce0d1006dc6239400f6f3ea5e4a438a77` gives the product
MCP matrix's `click` case a native Activate button in an HTML form. The
form declares a POST to `/click/` on its own origin. The browser observes
the form destination and classifies the interaction as a native submit.
The test server records one activation and returns the status `Activated`
at the original URL. The goal, initial status, check selectors and run
limits come from the same corpus case. The product harness identifies
the row as `fixture_variant: native_activation_form`.
[Harness and fixture variants](../../verification.md#published-executable-through-mcp)

The standalone corpus retains the scripted fixture. A local browser
regression verifies that the native form produces one ordinary submit,
one server event and an artifact. It also checks that the original
scripted control still proposes an unresolved click and is stopped before
the server records any event. The native variant and scripted fixture
measure different interaction paths.

## Whole-workflow verification

Each provider ran once on each platform through a fresh product MCP server
and isolated browser in `task_scope`. All six first attempts completed in
one provider call and one browser step.

| Platform | Jev | Luna | Gemini | Fixture ports in provider order |
| --- | --- | --- | --- | --- |
| macOS arm64, Google Chrome 158.0.8127.91 | Pass | Pass | Pass | 52112, 52113, 52114 |
| Debian amd64 under Rosetta, Chromium 156.0.8078.114 | Pass | Pass | Pass | 33137, 34527, 39983 |

Each server observed exactly one event
`{"name":"activate","query":null,"order":null}`. The product checks
verified the text `Activated` and the original `/click/` URL. Each run
reported ordinary task-scoped admission, returned a digest-checked
19-byte artifact, and exited cleanly. No run requested an approval form.

The complete macOS Rust suite passed all 296 tests, including ignored
browser tests and the new paired regression. Rust formatting, all-target
Clippy and the Python-free repository check also passed.

| Retained local evidence | SHA-256 |
| --- | --- |
| `.review/click-task-scope/macos/results.json` | `84f2096ce2e623ccef2046791fc9835cf660f077e0c6257200f678e92f633d79` |
| `.review/click-task-scope/linux/candidate/verification.json` | `3e6f6f8ce2591791c135dec31ec8ae1c51dbc7207d93593f4bdafd269cbdda85` |
