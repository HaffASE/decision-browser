<h1 align="center">Decision Browser</h1>

Decision Browser is a Rust stdio MCP server for Codex and Claude Code. Give your
agent a URL and a goal with `browser_run`, or request confirmation and final
checks with `start_task`. The server observes controls, selects bounded actions
through the configured model, rechecks each
target through CDP and returns a verifiable result. Scoped page extraction can
return text, links or tables without a model provider.

[Download v0.4.0](https://github.com/HaffASE/decision-browser/releases/tag/v0.4.0) ·
[Installation](docs/installation.md) · [MCP tools](#mcp-tools) ·
[Providers](docs/providers.md) · [Benchmarks](#benchmarks) ·
[Verification](docs/verification.md) ·
[Release procedure](docs/releasing.md)

## Quick start

Version 0.4.0 includes guided setup for one project or all your projects.
Ordinary tasks use `task_scope` without a Decision Browser form. Choose
`standard_form` if you want scope confirmation before browser work.

### Install through npm

Install Node.js 20 or newer and Chrome or Chromium, then run:

```sh
npm exec --yes --package=@haffa/decision-browser@0.4.0 -- decision-browser setup
```

The wizard asks where to install, which coding client to use (Codex, Claude
Code or both), and which provider to configure. Choose an existing project
directory or install for all your projects. For a hosted provider, use existing
credentials or enter an API key through hidden input. A local System One
service can run without a key. Review the choices before installation.

To install for all your projects and skip the scope question, use:

```sh
npm exec --yes --package=@haffa/decision-browser@0.4.0 -- decision-browser setup --global
```

The package includes the Rust executables for macOS arm64 and Linux x64 and
verifies the matching executable before launch. Setup copies it into a
persistent runtime, registers MCP and installs the agent skill. Restart your
coding client, review its trust and MCP prompts, then ask it to call
`capabilities`. Setup performs no model API call; provider access and a real
browser task require their own verification.

### Install a native archive

[Download the 0.4.0 archive](https://github.com/HaffASE/decision-browser/releases/tag/v0.4.0)
for macOS arm64 or Linux x86-64. Verify the archive against the release's
`SHA256SUMS`, extract it, and verify the enclosed checksums. With Chrome or
Chromium installed, run:

```sh
/absolute/path/to/decision-browser/bin/decision-browser setup
```

The archive provides the same wizard without Node.js, Python or uv. Add
`--global` to install for all your projects, or
`--project /absolute/path/project` to select a project directly. A client such
as `setup codex` skips the client question.

### Manage the installation

Use the same installation scope for upgrades, removal, diagnostics and
recovery: `--project PATH` for one project or `--global` for your user
installation. For unattended registration, use `install codex` with the
selected scope; add `--json` for machine output. See
[installation locations](docs/installation.md#install-for-all-your-projects).

The provider profile is shared across projects. An entered key is saved in a
private local file in your user configuration directory by default. You can
also keep the current provider settings. See the
[installation guide](docs/installation.md#guided-setup) for credential storage
and cancellation details.

To request scope confirmation, add `--admission standard_form` to `setup`,
`install` or `upgrade`. An explicit choice is retained across later managed
installations and upgrades. An older registration with no recorded choice
adopts `task_scope` on upgrade to 0.4.0. For direct server startup, use
`serve --admission standard_form`. [Admission modes](docs/task-scoped-admission.md)

Close the coding client before upgrading. For example, update a user
installation with:

```sh
npm exec --yes --package=@haffa/decision-browser@0.4.0 -- decision-browser upgrade codex --global
npm exec --yes --package=@haffa/decision-browser@0.4.0 -- decision-browser doctor --global --json
```

Choose `claude` or `both` to manage the corresponding registrations.
Version 0.2 marks the compatibility break from the Python distribution. The
native installer can migrate recognized, unchanged project registrations.
Edited client settings or managed skills stop conflicting changes.

### Build from source

A source build requires Rust 1.100.0 or newer and Cargo. The first build may
download dependencies pinned by Cargo.lock.

```sh
cargo build --locked --release --bin decision-browser
./target/release/decision-browser setup
```

See the [installation guide](docs/installation.md) for configuration and recovery.

For Glama, use the [deployment and verification guide](docs/glama.md) for cold
startup checks, artifact verification and the public Inspector's form limitation.

## Browser tasks

Supply a URL you are authorized to use, an exact goal and independent checks.
For example, ask the agent to choose Zurich Airport from an autocomplete and
verify the selected field value. Provide known form text in `values`.

`isolated` mode creates a fresh browser context. `existing_chrome` uses an
acknowledged task tab in a selected Chrome debugging session and shares that
session's account access. To admit ordinary actions without a Decision Browser
form, start the server in `task_scope` and set
`DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT` to the chosen Chrome session's
`DevToolsActivePort` file. The tab opens in the background, the active tab
stays selected, and cleanup closes the task tab.
Task navigation and requests follow the agreed
origin, which can block cross-origin resources and transitions. Check
`capabilities` before selecting a mode. [Browser control](docs/browser-control-stage-one.md)

Ordinary actions wait briefly for relevant UI changes, including delayed
autocomplete suggestions. The observer recognizes ARIA controls, editable
fields, viewport text, and controls in open shadow roots.
Same-origin iframe actions remain disabled.

The runner enforces the request's step, provider-call, byte and elapsed-time
limits. Browser inputs operate on observed controls. Functional verification
uses the requested page checks. Visual diagnostics are reported separately.

### Read a page

Set `request.extract.mode` in `start_task` to `main`, `text`, `links`, or
`tables`. Use empty `values` and `visual: false`. The optional
`request.extract.max_bytes` defaults to 64,000 bytes and caps the UTF-8 JSON
artifact at up to 1,000,000 bytes. The task reads one HTTP(S) page through
Chrome under the existing admission and privacy rules. When the task completes,
read the `page_extract` artifact and verify its hash. [Extraction contract](docs/mcp-tool-metadata.md#optional-page-extraction)

Try the [model-free reading example](examples/live-readonly-task.json) as the
`request` argument to `start_task`. It reads `https://example.com/` and checks
the document title. Poll the returned run ID with `get_task`, then use
`read_artifact` to read the result. A successful run reports `verified` and
zero provider calls.

## Two browser workflows

The development build offers a simple goal call and a confirmed workflow for
browser tests. Read `capabilities.workflows` and `tools/list` on the connected
server before choosing either. Published 0.4.0 uses the existing `start_task`
and polling workflow.

For an ordinary task, call `browser_run` with flat arguments. Only `goal` and
`start_url` are required. The configured model selects the actions for this
request.

```json
{
  "goal": "Open the Downloads page",
  "start_url": "https://www.python.org/"
}
```

This minimal request uses the default limits and has no independent completion
checks, so completion remains unverified. Add checks when the result needs a
testable postcondition. For reading without a model, supply `extract` and an
exact page check.

```json
{
  "goal": "Read the page and verify its title",
  "start_url": "https://example.com/",
  "checks": [{"kind": "text", "target": "title", "expected": "Example Domain"}],
  "extract": {"mode": "main"}
}
```

The call returns a task snapshot after cleanup, when human admission is needed,
or after 60 seconds. A running snapshot means the task continues within its
original limits. Retain `result.run_id` and use `get_task` for that same run.
When `pending_proposal` exists, call `present_admission` with its exact
identifiers and let the user answer the form. `browser_run` follows the
operator's admission policy, including `standard_form` when configured.

For a browser test that needs confirmation before navigation, call `start_task`
with an explicit confirmation request and an independently observable check.

```json
{
  "request": {
    "goal": "Open the documentation and verify its title",
    "start_url": "https://example.com/",
    "require_confirmation": true,
    "values": {},
    "checks": [{"kind": "text", "target": "title", "expected": "Example Domain"}],
    "limits": {"max_seconds": 40},
    "privacy": {},
    "extract": {"mode": "main"}
  }
}
```

Poll `get_task`, present the pending scope, and continue polling the same run
after the user's answer. A client without form support receives
`no_supported_human_grant_channel` before this explicitly confirmed task starts.
Omit `require_confirmation` for the configured policy. The only accepted value
for this optional field is `true`.

Both workflows share execution limits, cancellation, artifacts and page checks.
Omitted checks cannot establish verified completion. Page checks and external
effects have separate evidence. Read the [workflow contract](docs/mcp-tool-metadata.md#two-workflows)
and [admission rules](docs/task-scoped-admission.md) for recovery and policy details.

## MCP tools

| Tool | Arguments | Result |
| --- | --- | --- |
| `capabilities` | None | Browser modes, actions, admission, provider prerequisites and extraction limits |
| `browser_run` | Flat `goal`, `start_url` and optional task fields | Returns a completed or continuing snapshot, or a human handoff, within 60 seconds |
| `start_task` | `request`, including optional `require_confirmation: true` and `extract` | Starts a browser task and returns its run ID |
| `get_task` | `run_id?` | Polls a run or recovers the current or most recent completed run after a lost start response |
| `present_admission` | `run_id`, `proposal_id`, `digest` | Asks the client to show the pending scope form |
| `cancel_task` | `run_id` | Revokes admission and requests cancellation |
| `read_artifact` | `run_id`, `artifact_id`, optional `channel`, `offset` and `limit` | Reads bounded task evidence or page extraction by server ID |

Start once and poll `queued`, `awaiting_human_admission` and `running` results.
Under `task_scope`, ordinary tasks start without a Decision Browser form.
When a pending proposal exists, pass its exact identifiers to
`present_admission` and let the user answer the client form. Under
`standard_form`, one scope confirmation covers ordinary isolated actions within
the displayed origin, operations and limits. Unresolved effects and existing
Chrome actions receive individual review under that policy. Under `task_scope`,
an explicit initial confirmation retains the ordinary same-origin action rules
for both browser modes. Eligible unresolved isolated actions require their own
confirmation. Unresolved actions in existing Chrome under `task_scope` stop
without individual review. Read a terminal result's reason and recovery fields.
An `outcome_unknown` result requires inspecting the outcome before deciding
whether another run is safe.

The published 0.4.0 server keeps one run for 120 seconds after completion
and returns `busy` during that interval. On the development branch, after
browser cleanup the next task can start immediately. Completed results
and artifacts remain readable by exact run ID for 120 seconds. Recover a lost
start reply with `get_task` without a run ID to retrieve the current run, or
the most recent completed run. One task can execute at a time. `busy` means
that task is active or finalizing. `retention_limit` means starting would exceed
32 retained runs or the 100 MiB artifact reservation limit, including the new
task's `max_stored_bytes`. Read needed evidence and wait for prior results to
expire before starting again. Restarting the server loses all retained state.
A missing retained run provides insufficient evidence to repeat a potentially
completed action.
Extraction reserves the smaller of `max_stored_bytes` and `extract.max_bytes`.
Coordinate callers while recovering a lost start reply. If another task started
in between, the ID-less result may belong to that newer task and cannot identify
the original goal.

The artifact channels are `legacy`, `structured` and `resource`. The default
`legacy` envelope carries whole artifacts up to 65,536 bytes. Use `structured`
or `resource` with `offset` and `limit` for larger artifacts. Verify each chunk's
hash and the final artifact SHA-256. [Wire schemas](contracts/generated-tools.json)
· [Agent workflow](skills/decision-browser/SKILL.md)

## Providers

Choose a provider with `decision-browser configure <provider>`. Credentials and route
settings belong in operator configuration. The MCP task arguments contain the
browser goal and values.

| Provider | Route | Credential | Model in the 0.3.0 matrix |
| --- | --- | --- | --- |
| `openai` | OpenAI Decisions | `OPENAI_API_KEY` | `gpt-6-luna` |
| `typesafe` / `jev` | TypeSafe System One | `TYPESAFE_API_KEY` | `jev-1.14.0` via `jev-latest` |
| `openrouter` | OpenRouter Decisions | `OPENROUTER_API_KEY` | — |
| `opencode` | OpenCode Console System One | `OPENCODE_API_KEY` | — |
| `gemini` | [OpenCode Console API](docs/providers.md#gemini-decision-1) | `OPENCODE_API_KEY` | `gemini-decision-1` |
| `local` / `nimble` | Loopback System One service | Optional operator configuration | — |

On macOS, supported routes can load named Keychain credentials. Saved profiles
use private files outside projects. `capabilities` reports configuration
prerequisites. A successful API task establishes access for its recorded route
and model. [Provider configuration](docs/providers.md)

## CLI

| Command | Purpose |
| --- | --- |
| `setup [codex\|claude\|both]` | Guide installation scope, client and provider setup in a terminal |
| `install [codex\|claude\|both]` | Register a named client, or open guided setup in a terminal |
| `configure <provider>` | Save the selected provider preset |
| `serve [--admission standard_form\|task_scope]` | Serve MCP over stdio |
| `doctor --json` | Inspect local prerequisites |
| `upgrade codex\|claude\|both` / `uninstall codex\|claude\|both` | Update or remove owned client registrations |
| `install-status` / `recover-install` | Inspect interrupted installation and recovery |
| `probe-browser [--existing]` | Verify CDP against an owned local fixture and report phase and elapsed time if it fails |

Use `--project /absolute/path/project` or `--global` to select the installation
for management commands. Edited client settings or managed skills stop
conflicting changes. The recovery preview reports the retained state, and
`recover-install --apply` performs eligible recovery. See [installation](docs/installation.md).

This table describes version 0.4.0. Installation and configuration
commands print readable summaries in a terminal. Use `--json` for machine
output. Unattended invocations retain machine output by default.

## Boundaries

Use authorized sites and minimally privileged accounts. Existing Chrome shares
its selected account context. Page content is untrusted, and selected providers
receive the bounded page context needed for decisions. Sensitive controls and
blocked literals have local checks. Review evidence before sharing it.

Recognized purchase, send, publish, delete, transfer and booking actions are
blocked. Ordinary controls can autosave or trigger other site effects. Target
validation, admission and same-origin request controls constrain supported work.
Browser mechanisms outside the advertised action set stop with a reason.

Chrome's sandbox stays enabled. Functional checks determine task success.
Geometry diagnostics can report `incomplete` and do not establish visual success.
[Security](SECURITY.md) · [Action policy](docs/action-classification.md)

## Native validation

The 0.3.0 acceptance run through Codex App Server exercised a local counter in
visible Chrome with focus emulation unavailable. All three clicks completed in 3.735 s with zero
Decision Browser forms. The originally selected tab stayed active and only
the task tab closed. A separate Codex App Server run read the expected page
content, verified the artifact SHA-256 and made zero model calls.
[Background-tab verification](docs/verification.md#headed-chrome-acceptance) ·
[Extraction verification](docs/verification.md#page-extraction-fixtures) ·
[Codex acceptance results](docs/benchmarks/2026-11-28-live-0.3.0/codex-acceptance.json) ·
[Original Rust cutover evidence](fixtures/native-codex-cutover-2026-11-28.json)

## Benchmarks

### Public navigation with jev-ra and standalone Terra

On 21 December 2026, Decision Browser's `browser_run` finished **71 of 72**
public navigation tasks, compared with **48 of 72** for jev-ra 0.2.8.
The [development build `a40bb25`](https://github.com/HaffASE/decision-browser/commit/a40bb250ff9959f57d3639b4da51b7dd1acd22e5)
finished 24/24 with Jev 1.16 and 24/24 with GPT-6 Luna. Jev had the lowest
cost and Luna had the shortest median time.

Each row covers six sites × four attempts in isolated Chrome 159 on macOS
arm64. **Reached** means the final URL and title matched. **Finished** also
requires the agent to report completion. Median time includes startup.
Time and API-equivalent cost cover all 24 attempts, including failures.

| Tool | Model | Reached | Finished | Median | Cost (USD) |
| --- | --- | ---: | ---: | ---: | ---: |
| Decision Browser | Jev 1.16 | 24/24 | 24/24 | 6.59 s | 0.003689 |
| Decision Browser | GPT-6 Luna | 24/24 | 24/24 | 6.05 s | 0.010575 |
| Decision Browser | Gemini Decision 2 | 23/24 | 23/24 | 6.24 s | 0.014074 |
| jev-ra | Jev 1.16 | 20/24 | 20/24 | 6.80 s | 0.006194 |
| jev-ra | GPT-6 Luna | 24/24 | 8/24 | 6.61 s | 0.024019 |
| jev-ra | Gemini Decision 2 | 20/24 | 20/24 | 6.44 s | 0.019852 |
| Playwright | GPT-6.1 Terra Medium | 24/24 | 21/24 | 9.85 s | 0.095276 |

Decision Browser and jev-ra both finished 47 matching attempts. By median
paired ratio, Decision Browser took **5.8% less time** with MCP startup
included and **0.3% more time** without it. Its only stop was on W3C after
it detected a change in the target selected by Gemini.

### Standalone GPT-6.1 Terra

Terra controlled Playwright directly in a separate Standard-tier run. It
reached the GitHub guide four times but timed out on a second click three
times. On the 21 attempts both finished, Terra took **39% longer** than
Decision Browser with Jev 1.16 by median paired ratio. Across all 24
attempts, Terra cost **25.8×** as much with 85% of its input served from cache.
Both tables use the full Terra rerun after fixing the runner's element ID check.

[Method, timing breakdown and both Terra runs](docs/benchmarks/2026-12-21-navigation/report.md) ·
[Attempt data](docs/benchmarks/2026-12-21-navigation/attempts.csv) ·
[Previous comparison](docs/benchmarks/2026-12-20-navigation/report.md)

### Product checks through MCP

In the [21 browser scenarios](docs/browser-scenarios.md), each Decision
Browser model verified **14/21** first attempts through `start_task` with
`task_scope`. The other seven stopped at an action confirmation. A scripted
client approved those actions in separate runs, and all three models
verified **7/7**, including `below_fold` with Gemini Decision 2.

The Decision Browser rows combine the 14 unassisted completions with the
seven scripted runs. Terra ran each scenario once with direct page access.
The timings include no wait for a human.

| Tool | Model | Verified | Median | Cost (USD) |
| --- | --- | ---: | ---: | ---: |
| Decision Browser | Jev 1.16 | 21/21 | 3.737 s | 0.001691 |
| Decision Browser | GPT-6 Luna | 21/21 | 4.145 s | 0.005427 |
| Decision Browser | Gemini Decision 2 | 21/21 | 3.909 s | 0.005380 |
| Playwright | GPT-6.1 Terra Medium | 21/21 | 8.049 s | 0.207133 |

[Scenario checks and timing limits](docs/benchmarks/2026-12-21-navigation/report.md#scenario-checks) ·
[Development MCP qualification](docs/benchmarks/2026-12-01-development-mcp/report.md) ·
[Published 0.4.0 through MCP](docs/benchmarks/2026-12-01-product-0.4.0/report.md) ·
[Live browser matrix for 0.3.0](docs/benchmarks/2026-11-28-live-0.3.0/report.md)

### UI settlement speed

A separate paired comparison measured the UI-settlement change with real
Chrome on Ubuntu 22.04 and macOS 15. Five controlled fixtures ran ten times
per build on each OS. All 200 samples passed their independent page checks
and exact server-event checks. The table uses browser-only median latency.

| Scenario | Ubuntu 22.04 improvement | macOS 15 improvement |
| --- | ---: | ---: |
| Delayed autocomplete | 21.7% | 21.0% |
| Delayed menu | 27.6% | 30.4% |

[Paired timings, p95 and raw samples](docs/benchmarks/2026-11-28-ui-settlement/report.md) ·
[Earlier browser matrix](docs/benchmarks/2026-11-17-browser-matrix/report.md) ·
[Earlier failure reruns](docs/benchmarks/2026-11-17-browser-remediation/report.md) ·
[Earlier OpenCode Console series](docs/benchmarks/2026-11-17-opencode-console-matrix/report.md)

## Development

Run formatting, Clippy and native tests from the repository root. Chrome tests
need an installed browser and loopback access.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets -- --include-ignored --test-threads=1
sh scripts/check-python-free.sh
```

The deterministic suite uses owned fixtures and makes no paid provider requests.
Run paid provider acceptance separately with its recorded model, environment,
cost allowance and output path. [Verification](docs/verification.md)
· [Contributing](CONTRIBUTING.md)

## License

Decision Browser uses the [MIT license](LICENSE). Distributed upstream excerpts
retain their [third-party notices](THIRD_PARTY_NOTICES.md).
