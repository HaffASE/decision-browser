<h1 align="center">Decision Browser</h1>

Decision Browser is a Rust stdio MCP server for Codex and Claude Code. Give your
agent a URL, a goal, field values and final checks. The server observes browser
controls, selects bounded actions through the configured model, rechecks each
target through CDP and returns a verifiable result. Scoped page extraction can
return text, links or tables without a model provider.

[Download v0.3.0](https://github.com/HaffASE/decision-browser/releases/tag/v0.3.0) ·
[Installation](docs/installation.md) · [MCP tools](#mcp-tools) ·
[Providers](docs/providers.md) · [Benchmarks](#benchmarks) ·
[Verification](docs/verification.md) ·
[Release procedure](docs/releasing.md)

## Quick start

The source candidate starts ordinary tasks in `task_scope` without a Decision
Browser form. Published 0.3.0 installations use `standard_form` by default.
Build this checkout to use the new default before its release.

### Guided setup from the current source

Build the current source with Rust 1.100.0 or newer and Cargo, then choose
your coding client and provider for all your projects.

```sh
cargo build --locked --release --bin decision-browser
./target/release/decision-browser setup --global
```

The `--global` option starts with the coding client and provider questions.
For a hosted provider, choose existing credentials or enter an API key through
hidden input. A local System One service can run without a key.
Review the selected settings before installation. Setup shows its progress and
ends with a readable summary of the installed files and next steps.

Run `setup` without `--global` to choose the installation scope in the
wizard. Its default is one project, followed by a project-directory question.
Use `--project /absolute/path/project` to select that project directly.
A client such as `setup codex` skips the client question. Running the
executable without arguments, or using `install` without a client, also
opens the wizard in a terminal. For unattended registration, use
`install codex --global --json` or select a project with `--project PATH`.

The `--global` flag registers MCP and the skill in your user configuration.
Use it with `setup`, `install`, `upgrade`, `uninstall`, `doctor`,
`install-status` or `recover-install`. Choose either `--global` or
`--project PATH` for a command. Launch the CLI through the executable path or
`npm exec` as usual. See [user installation locations](docs/installation.md#install-for-all-your-projects).

The provider profile is shared across projects. A key entered in the wizard is
saved in a private local file in your user configuration directory by default.
You can also keep the current provider settings. See the [installation guide](docs/installation.md#guided-setup-from-the-current-source)
for credential storage and cancellation details.

To request scope confirmation, add `--admission standard_form` to `setup`,
`install` or `upgrade`. The installer records an explicit choice for later
installations and upgrades. An older registration with no recorded choice
adopts `task_scope` when upgraded by this candidate. For direct server startup,
use `serve --admission standard_form`. [Admission modes](docs/task-scoped-admission.md)

### Published 0.3.0 release

Release archives are available for macOS arm64 and Linux x86-64. Check the
archive against the release's `SHA256SUMS`, then extract it. Keep Chrome or
Chromium installed with its sandbox enabled. Run the executable from your project.

```sh
/absolute/path/to/decision-browser/bin/decision-browser setup codex
/absolute/path/to/decision-browser/bin/decision-browser configure openai
```

Choose `claude` or `both` for the other client registrations. `setup` installs
project-local MCP settings and a skill. `configure` selects the provider preset.
Supply credentials separately using the [provider guide](docs/providers.md).
Use `install codex --project /absolute/path/project` for unattended registration.

Restart the coding client, review its trust and MCP prompts, and ask it to call
`capabilities`. Installation, API access, client approval and verified browser
execution each have their own checks. Use the executable's `doctor --json`
command to inspect local installation prerequisites.

The native archive runs without Python, uv or Node.js. A source build downloads
the dependencies pinned by Cargo.lock when they are absent from the local cache.
Chrome and the coding client are separate prerequisites. See the
[installation guide](docs/installation.md) for configuration, upgrades and recovery.

### Install through npm

With Node.js 20 or newer, run the published npm version 0.3.0 from your project.

```sh
npm exec --yes --package=@haffa/decision-browser@0.3.0 -- decision-browser setup codex
npm exec --yes --package=@haffa/decision-browser@0.3.0 -- decision-browser configure openai
```

The package includes the Rust executables for macOS arm64 and Linux x64 and
verifies the matching executable before launch. `setup` copies it into the
project's persistent runtime. Install Chrome or Chromium separately and supply
provider credentials as described above.

### Upgrade an existing project

Close the coding client and run `upgrade` using the executable from the new
archive. Select the same client or clients as the old registration.

```sh
/absolute/path/to/decision-browser/bin/decision-browser upgrade codex --project /absolute/path/project
/absolute/path/to/decision-browser/bin/decision-browser doctor --json --project /absolute/path/project
```

Version 0.2 marks the compatibility break from the Python distribution. The
native installer can migrate recognized, unchanged project registrations.
For custom MCP registrations, use the native executable with `serve` and follow
the [installation guide](docs/installation.md).

## Browser tasks

Supply a URL you are authorized to use, an exact goal and independent checks.
For example, ask the agent to choose Zurich Airport from an autocomplete and
verify the selected field value. Provide known form text in `values`.

`isolated` mode creates a fresh browser context. `existing_chrome` uses an
acknowledged task tab in a selected Chrome debugging session and shares that
session's account access. To admit ordinary actions without a Decision Browser
form, start the server in `task_scope` and set
`DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT` to the chosen Chrome session's
`DevToolsActivePort` file. In 0.3.0 the tab opens in the background, the active
tab stays selected, and cleanup closes the task tab.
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

## MCP tools

| Tool | Arguments | Result |
| --- | --- | --- |
| `capabilities` | None | Browser modes, actions, admission, provider prerequisites and extraction limits |
| `start_task` | `request`, including optional `request.extract` | Starts one retained browser task and returns its run ID |
| `get_task` | `run_id?` | Polls a run or recovers the single retained run after a lost start response |
| `present_admission` | `run_id`, `proposal_id`, `digest` | Asks the client to show the pending scope form |
| `cancel_task` | `run_id` | Revokes admission and requests cancellation |
| `read_artifact` | `run_id`, `artifact_id`, optional `channel`, `offset` and `limit` | Reads bounded task evidence or page extraction by server ID |

Start once and poll `queued`, `awaiting_human_admission` and `running` results.
Under `task_scope`, ordinary tasks start without a Decision Browser form.
When a pending proposal exists under `standard_form`, pass its exact identifiers
to `present_admission` and let the user answer the client form. One confirmation
covers ordinary actions for an isolated task within the displayed origin,
operations and limits. Ambiguous effects and actions in existing Chrome receive
individual review in that mode. Read a terminal result's reason and recovery fields.
An `outcome_unknown` result requires inspecting the outcome before deciding
whether another run is safe.

The server retains its run in memory. Recover a lost start reply with `get_task`
without a run ID. Restarting the server loses that state. A missing retained run
provides insufficient evidence to repeat a potentially completed action.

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

This table describes the current source. Installation and configuration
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

Codex App Server exercised a local counter in visible Chrome with focus
emulation unavailable. All three clicks completed in 3.735 s with zero
Decision Browser forms. The originally selected tab stayed active and only
the task tab closed. A separate Codex App Server run read the expected page
content, verified the artifact SHA-256 and made zero model calls.
[Background-tab verification](docs/verification.md#headed-chrome-acceptance) ·
[Extraction verification](docs/verification.md#page-extraction-fixtures) ·
[Codex acceptance results](docs/benchmarks/2026-11-28-live-0.3.0/codex-acceptance.json) ·
[Original Rust cutover evidence](fixtures/native-codex-cutover-2026-11-28.json)

## Benchmarks

### Live browser matrix for 0.3.0

**63/63 first attempts passed** across three live APIs. Each model ran all
21 scenarios in sandboxed Chrome 158 on macOS arm64. Twenty used local
fixtures. The public scenario verified the About page URL on Python.org.

| Route | Model | First attempt | Best verified | Median elapsed | p95 elapsed |
| --- | --- | ---: | ---: | ---: | ---: |
| TypeSafe Jev | `jev-1.14.0` | 21/21 | 21/21 | 2.670 s | 5.711 s |
| OpenAI Decision Luna | `gpt-6-luna` | 21/21 | 21/21 | 2.724 s | 6.270 s |
| Gemini Decision | `gemini-decision-1` | 21/21 | 21/21 | 3.609 s | 8.905 s |

A pass requires the independent page checks, the fixture event checks where
applicable, and confirmed browser cleanup. Elapsed time includes the browser
lifecycle and provider calls. The final build needed zero targeted reruns.
The report preserves the earlier failed attempts and explains the fixes.
[Live qualification report and results](docs/benchmarks/2026-11-28-live-0.3.0/report.md)

![All 16 short scenarios passed on the first attempt for each model.](docs/benchmarks/2026-11-28-live-0.3.0/short.svg)

![All five long workflows passed on the first attempt for each model.](docs/benchmarks/2026-11-28-live-0.3.0/long.svg)

### Standalone GPT-6.1 Terra

The standalone Playwright runner used `gpt-6.1-terra` at medium reasoning
through the Responses API in sandboxed Chrome 158 on macOS arm64. Each tier
ran 21 scenarios three times. The matrix combines 120 recorded local attempts
with six Google Products attempts. [Browser scenarios](docs/browser-scenarios.md)

| Tier | First attempts confirmed | Including rerun | Median elapsed | p95 elapsed |
| --- | ---: | ---: | ---: | ---: |
| Standard | 63/63 | 63/63 | 8.157 s | 29.731 s |
| Fast | 62/63 | 63/63 | 6.641 s | 25.848 s |

Both tiers passed the Google Products scenario 3/3. Its median elapsed time
was 11.483 s in Standard and 7.753 s in Fast. One Fast `support_handoff`
attempt timed out waiting for an API response and passed on a targeted rerun.
Timing percentiles cover the first attempt for each scenario and repetition,
including browser startup, API calls, checks and cleanup.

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
