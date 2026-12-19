# Native host acceptance

Run the local native suite and package lifecycle from [Verification](../../docs/verification.md). The Codex App Server test exercises stdio discovery, native input, independent completion checks, and artifact reads through a real host. The default scenario starts the server with bare `serve`, checks `task_scope` capabilities, and requires zero admission forms. It stops immediately if a pending admission or client elicitation appears.

```sh
cargo build --locked --release --bin decision-browser
cargo build --locked --example codex_acceptance
target/debug/examples/codex_acceptance target/release/decision-browser /tmp/native-counter-default luna --product-default
```

Use an empty evidence directory for each invocation. The counter requires exactly three increments in its own local server. Use the tools advertised by live discovery and check `capabilities.workflows`
for the simple and confirmed entry points. The existing host scenarios below
exercise `start_task` with their selected server policy. An unknown action outcome requires checking the page before considering a repeat.

The default scenario uses the fixture's `?control=native` HTML form and verifies its final counter through both the task check and fixture events. Its evidence includes `forms.json` containing an empty array and a summary with `forms: 0`. The provider named in the command may incur API charges.

Use `--product` for the explicit `standard_form` scenario. It checks programmatic form acceptance with the scripted counter. These form answers are test responses. Record human accept, decline and cancel separately when validating a client's form UI.

For an existing-mode regression use an isolated, disposable Chrome profile with a `DevToolsActivePort` file and set `DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT` to its absolute path. Pass `--product-existing` instead of `--product`. The local Chrome suite separately checks foreign tab preservation and same-profile cookie access. A real user's signed-in browser is outside these test fixtures.

When validating a different host, install its project registration and record separately the client version, artifact SHA-256, connection, human form outcomes, browser verification, cancellation, and cleanup. Keep credentials, cookies and private content out of the evidence.
