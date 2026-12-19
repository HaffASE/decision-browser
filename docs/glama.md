# Glama deployment and verification

The Glama image uses `deploy/glama/start-glama` as its stdio entry point and
installs the native executable at `/opt/decision-browser/bin/decision-browser`.
It supplies Chromium through `deploy/glama/chromium-glama`. That wrapper disables
Chromium's sandbox for the isolated Glama image. Local installations use the
normal sandboxed Chrome path.

The entry point waits up to 45 seconds for a cold Chromium DevTools endpoint,
closes that warm-up browser, and requires the native page-and-click probe to pass
before starting MCP with `standard_form`. Startup diagnostics go to stderr.
The cold-start fix and its hosted verification are recorded in [PR #34](https://github.com/HaffASE/decision-browser/pull/34).

## Client requirements

Glama's public Inspector proxy can discover the advertised tools, but cannot
relay the `elicitation/create` form used by `standard_form`. A browser task through that
proxy can therefore wait for admission and expire. A hosted connection needs
form support in both the client and the transport back to the server.

For a direct stdio connection, install the published runtime for Codex in a
test project with `decision-browser setup codex --project "$PWD" --admission standard_form`.
Open the project in a fresh Codex session and ask it to run
[the model-free reading example](../examples/live-readonly-task.json). The
client calls `present_admission` with the identifiers from `get_task`. Accept
the form and verify the returned title and artifact hash. A separate declined
request should report `admission_declined` with zero provider calls. This
exercises the client directly on your machine. Glama's public Inspector
still has the proxy limitation described above.

The acceptance command below uses a temporary `task_scope` process for one
extraction after checking the deployed `standard_form` discovery path. It creates
no admission response and performs no model calls. Its scope and evidence do
not cover user interaction with a form.

## Repeatable acceptance

Linux CI also runs the entry point against the packaged executable and
the runner's installed Chrome. Its startup log and extraction report are
retained in the native evidence artifact. A Glama microVM has its own cold
start timings and must be checked on the deployed image.

Run this in a fresh Glama instance with the reviewed image, before starting its
normal MCP process. Use the full source commit used to build the image and a
new absolute evidence directory. The command runs the same cold-start warm-up
and native click probe as production, checks the seven tool definitions and
`standard_form`, then extracts an owned HTTP fixture through a temporary
`task_scope` process. The fixture is large enough to require multiple artifact
chunks.

```sh
deploy/glama/start-glama --smoke /tmp/glama-acceptance FULL_SOURCE_COMMIT
```

Public-page checks can append an agreed URL, its exact document title and an
optional literal expected in the extracted text. For a content check, supply all
three values. The report records the expected text and whether content was
verified. Public pages can change, so record failures and the observation date.

```sh
deploy/glama/start-glama --smoke /tmp/glama-public-acceptance FULL_SOURCE_COMMIT \
  https://example.com/ 'Example Domain' 'documentation examples'
```

After a completed verification, the result directory contains the startup log,
MCP transcript, extracted JSON and `report.json`. The report records the supplied
source revision, native binary and verification-script SHA-256 values, server
version, active admission modes, terminal task result, zero-call assertion,
process exit codes and signals, chunk count and verified artifact SHA-256.
It also compares the complete fixture text and extraction type with the expected
values. The supplied
revision is operator provenance; retain the image build record that binds it
to those executable bytes. A startup failure leaves `startup.log`; the MCP
transcript and `report.json` are created when the Node verification starts.
The extracted JSON is retained after its checks pass. A nonzero exit preserves
the evidence produced before that failure.

The command exits after verification. Start the normal entry point separately
for client use. A fresh hosted instance is needed to measure another cold
start. Repeating within one warmed instance verifies the workflow but gives
different startup conditions.

For local development, `node deploy/glama/smoke.cjs NATIVE OUTPUT_DIRECTORY
FULL_SOURCE_COMMIT` checks discovery, extraction and hashes using an installed
Chrome. Set `DECISION_BROWSER_CHROME` to its absolute executable when needed.
Direct invocation records startup as `not_run`; it does not exercise Glama's
warm-up or native click preflight. In `--smoke` mode only,
`DECISION_BROWSER_GLAMA_NATIVE` and `DECISION_BROWSER_CHROME` can select
alternative executables for an entry-point test image. Normal startup uses the
fixed Glama executable paths.

Run `node --test deploy/glama/smoke.test.cjs` for the protocol guards. Those tests
use a fixture process to exercise valid content, incorrect content and metadata,
and nonzero or signalled MCP exits. They require an available loopback port.
