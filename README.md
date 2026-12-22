# Decision Browser

Decision Browser is an MCP server for Codex and Claude Code. Give your agent
a URL and a goal. The server opens Chrome,
finds the controls on the page and checks each target before acting. You can
also ask it to verify a result, wait for your approval, or read a page
without calling a model.

[Quick start](#quick-start) · [Examples](#examples) · [Results](#read-the-result) ·
[Benchmarks](#benchmarks) · [MCP tools](#mcp-tools) · [Guides](#guides)

> **Which version do I need?** Build from this checkout for `browser_run` and
> per-task confirmation. The [published 0.4.0 release](https://github.com/HaffASE/decision-browser/releases/tag/v0.4.0)
> uses `start_task` and `get_task`. Both can read pages and check results.

## Quick start

Install Chrome or Chromium. Choose **one** setup path for your Mac with Apple
silicon or your Linux x64 machine.

**From source** · For the two workflows below, use Rust 1.100.0 or newer
and Cargo. From the repository root, run

```sh
cargo build --locked --release --bin decision-browser
./target/release/decision-browser setup
```

**Published package** · With Node.js 20 or newer, run

```sh
npm exec --yes --package=@haffa/decision-browser@0.4.0 -- decision-browser setup
```

Prefer a [native archive](docs/native-installation.md#verify-and-install)?
It includes the same setup wizard and runs without Node.js.

1. Choose a project or all projects, then select Codex, Claude Code or both.
2. Pick a [provider](docs/providers.md) for tasks that need clicks or typing.
   You can keep the current settings for the reading example. A key entered
   in setup is stored unencrypted in a private profile shared across projects.
3. Restart the client. Ask it to list the available Decision Browser tools
   and call `capabilities`. This checks local setup without spending model tokens.

Try this prompt in your coding client on either version.

> Use Decision Browser to read https://example.com/ with `start_task`.
> Extract the main text, verify that the title is “Example Domain” and show
> me the text from the `page_extract` artifact. Report the provider call count.

A successful run reports `verified` and zero Decision Browser model calls.
To call `start_task` directly, use [this JSON](examples/live-readonly-task.json)
as the value of its `request` argument.

## Examples

These are MCP tool arguments for the source build. Check `tools/list` in
your client before choosing a tool.

| What you need | Tool | What to expect |
| --- | --- | --- |
| [Open a page](#open-a-page) | `browser_run` | Give the agent a goal and a starting URL. |
| [Read and verify](#read-and-verify) | `browser_run` with `extract` and `checks` | Get a page artifact and a separate check result. |
| [Confirm a test](#confirm-a-test) | `start_task` with `require_confirmation` | Review the scope before navigation, then check the page state. |

### Open a page

Ask your agent to open the Python tutorial from the documentation home page.
This is one of the [benchmark tasks](docs/benchmarks/2026-12-20-navigation/tasks.json).

```json
{
  "start_url": "https://docs.python.org/3/",
  "goal": "Open the Python Tutorial and stop on its overview page."
}
```

The configured model chooses the actions. With no check specified, a normal
finish is `completed_unverified`. Add a check when you need a pass or fail result.

### Read and verify

If you already know the URL, `extract` reads the page without asking a model
to choose actions. This `browser_run` call checks the title and saves the text.

```json
{
  "start_url": "https://example.com/",
  "goal": "Read the main text and verify the page title.",
  "extract": { "mode": "main" },
  "checks": [{ "kind": "text", "target": "title", "expected": "Example Domain" }]
}
```

Use `read_artifact` with the returned run and artifact IDs. You can also
extract [links, tables or all visible text](docs/mcp-tool-metadata.md#optional-page-extraction).

### Confirm a test

[Start the local counter](docs/browser-tasks.md#run-the-counter-example).
Then call `start_task` from a client that supports forms. In our test the
client asked for approval four times, once before opening the page and once
for each click. The test passes when the page shows `3` in `#count`.

```json
{
  "request": {
    "start_url": "http://127.0.0.1:8765/counter.html",
    "goal": "Click inc three times. Stop when the count is 3.",
    "require_confirmation": true,
    "values": {},
    "checks": [{ "kind": "text", "target": "#count", "expected": "3" }],
    "limits": { "max_steps": 4, "max_provider_calls": 4, "max_seconds": 120 },
    "privacy": {}
  }
}
```

Confirmation controls **when work may begin**. A check defines **what counts
as success**. Either workflow can use checks. Both respect the server's
[approval policy](docs/task-scoped-admission.md), so some actions can still
require a separate decision.

## Read the result

Keep `result.run_id`. Start a task once and follow the same run to completion.

| If you see | What to do |
| --- | --- |
| `queued` or `running` | Poll `get_task` with the run ID. `browser_run` can return after 60 seconds while work continues. |
| `pending_proposal` | Pass its exact identifiers to `present_admission`. Let the user answer the form, then poll again. |
| `verified` | Inspect the page checks. They establish what appeared on the page. An external effect needs separate evidence. |
| `completed_unverified` | The agent finished without an independent check. |
| `outcome_unknown` or a lost reply | [Recover the run and inspect the outcome](docs/browser-tasks.md#recover-a-run) before considering another attempt. |

By default each task gets a fresh browser context. Use sites and accounts
you are authorized to access. A hosted provider can receive page text.
Ordinary controls can autosave. [Review the safety limits](docs/browser-tasks.md#browser-access-and-privacy)
before connecting a signed-in browser.

## Benchmarks

On 22 December 2026, Decision Browser completed **70 of 72** public navigation
attempts and jev-ra 0.2.8 completed **47 of 72**. We tested
[commit `c96c563`](https://github.com/HaffASE/decision-browser/commit/c96c563064b037b96a897b266f9db1ba104b6a4c)
before review fixes. Each row covers six sites and four rounds per site.

| Tool and model | Reached | Finished | Median time | Cost for 24 runs |
| --- | ---: | ---: | ---: | ---: |
| Decision Browser · Jev 1.16 | 23 | 23 | 7.38 s | $0.003025 |
| jev-ra · Jev 1.16 | 21 | 20 | 9.57 s | $0.006006 |
| Decision Browser · GPT-6 Luna | 23 | 23 | 6.26 s | $0.010511 |
| jev-ra · GPT-6 Luna | 24 | 7 | 8.39 s | $0.025789 |
| Decision Browser · Gemini Decision 2 | 24 | 24 | 5.63 s | $0.014241 |
| jev-ra · Gemini Decision 2 | 20 | 20 | 6.20 s | $0.019899 |
| Standalone GPT-6.1 Terra Medium · Playwright | 24 | 21 | 8.36 s | $0.077821 |

**Reached** means the final URL and title matched. **Finished** also requires
normal completion. The medians include startup and failures. Costs are
API-equivalent estimates for all attempts. Terra ran separately.

On the 46 attempts both MCP tools finished, Decision Browser took **15.8% less
time** by median paired ratio, or **6.5% less** after subtracting MCP startup.
It made 112 model calls to jev-ra's 132. On the 27 pairs with equal call
counts it took **1.4% more time** without startup. Host load varied, and only
six Luna pairs qualified for the timing comparison.

In [21 browser scenarios](docs/browser-scenarios.md), each model verified
14 tasks unaided and seven more with a scripted client answering confirmation
forms. Standalone Terra passed all 21 directly through Playwright.

[Method and all 366 attempts](docs/benchmarks/2026-12-22-navigation/README.md) ·
[Raw CSV](docs/benchmarks/2026-12-22-navigation/attempts.csv) ·
[Earlier measurements](docs/browser-tasks.md#earlier-measurements)

## MCP tools

Use `capabilities` for discovery, `browser_run` or `start_task` to begin,
`get_task` to follow progress, `present_admission` for forms, `cancel_task`
to stop and `read_artifact` for evidence.

[Tool arguments and recovery](docs/browser-tasks.md) ·
[Wire contract](docs/mcp-tool-metadata.md) · [Agent instructions](skills/decision-browser/SKILL.md)

## Guides

| I want to… | Start here |
| --- | --- |
| Install, upgrade or troubleshoot | [Installation](docs/installation.md) · [Native archives](docs/native-installation.md) · [Glama](docs/glama.md) |
| Choose a model or manage credentials | [Providers](docs/providers.md) · [Privacy](docs/context-evidence-privacy.md) |
| Use a signed-in Chrome session | [Existing Chrome](docs/browser-control-stage-one.md#existing-chrome) · [Action policy](docs/action-classification.md) |
| Integrate an MCP client | [Compatibility](docs/mcp-compatibility.md) · [Confirmation rules](docs/task-scoped-admission.md) |
| Test or contribute | [Verification](docs/verification.md) · [Contributing](CONTRIBUTING.md) · [Release process](docs/releasing.md) |

[MIT license](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.md) · [Security](SECURITY.md)
