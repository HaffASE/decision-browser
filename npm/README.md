![Decision Browser](https://raw.githubusercontent.com/HaffASE/decision-browser/5c31d0177ff269046397d53febd88f8a3af416ca/docs/assets/decision-browser.webp)

**Decision Browser connects Codex and Claude Code to Chrome through MCP.**
Give your agent a starting page, a goal and a way to check the result.

- **Read a page.** Extract text, links or tables from a known URL without an extra model call.
- **Test a change.** Click a button in a fresh browser session and check what appeared.
- **Control access.** Ask to approve a task before the first page opens, or cancel it while it runs.

## Quick start

Install Chrome or Chromium and Node.js 20+ on **macOS (Apple silicon)** or **Linux x64**.
Run the setup wizard from your terminal.

```sh
npm exec --yes --package=@haffa/decision-browser@1.0.1 -- decision-browser setup
```

Choose one project or all projects, then select Codex, Claude Code or both.
Keep your current provider settings for the first example. Restart your client
and review its MCP prompts.

**Try this in Codex or Claude Code**

> Use Decision Browser to extract the main text from https://example.com/.
> Check that the page title is “Example Domain”. Show me the text and
> report how many model calls Decision Browser made.

Expect `verified`, the page text and **0 Decision Browser model calls**.
Your coding client still uses its own model.

[Installation guide](https://github.com/HaffASE/decision-browser/blob/v1.0.1/docs/installation.md) ·
[Native archives](https://github.com/HaffASE/decision-browser/releases/tag/v1.0.1) ·
[Installation recovery](https://github.com/HaffASE/decision-browser/blob/v1.0.1/docs/installation.md#inspect-an-interrupted-installation)

## Examples

For clicks and typing, choose a [model provider](https://github.com/HaffASE/decision-browser/blob/v1.0.1/docs/providers.md).
Hosted providers can receive page text. Setup saves any key you enter in
plain text in a private profile shared across projects.

**Find a guide**

> Use Decision Browser to open https://docs.python.org/3/. Follow the link to
> the Python Tutorial and tell me the title and URL of its overview page.

**Test a local app** · [Start the sample counter](https://github.com/HaffASE/decision-browser/blob/v1.0.1/docs/browser-tasks.md#run-the-counter-example)

> Use Decision Browser to test http://127.0.0.1:8765/counter.html.
> Ask for my approval before opening the page. Click **inc** three times
> and verify that the counter shows **3**.

Ordinary tasks start without a confirmation form by default. To review each
task before navigation, add `--admission standard_form` during setup.
For a single task, use `start_task` with `require_confirmation: true`
in the request. Some actions can still require separate approval.

[Seven MCP tools](https://github.com/HaffASE/decision-browser/blob/v1.0.1/docs/browser-tasks.md#tool-reference) ·
[Example requests](https://github.com/HaffASE/decision-browser/blob/v1.0.1/docs/browser-tasks.md#example-requests) ·
[Approvals](https://github.com/HaffASE/decision-browser/blob/v1.0.1/docs/task-scoped-admission.md) ·
[Privacy](https://github.com/HaffASE/decision-browser/blob/v1.0.1/docs/browser-tasks.md#browser-access-and-privacy)

## Navigation benchmarks

Decision Browser finished **72 of 72 runs** for an estimated **$0.0272**
in model calls. On 24 December 2026 we tested development build
[`1c9d064`](https://github.com/HaffASE/decision-browser/commit/1c9d06474c6def205349e5e4fd2995cec9604f73)
on six sites with three models over four rounds per tool.

![Across 216 attempts, Decision Browser finished 72, jev-ultrafast 59 and jev-ra 44. Estimated API costs were $0.0272, $0.0589 and $0.0497. Median times on shared finishes were 4.68, 5.08 and 5.16 seconds.](https://raw.githubusercontent.com/HaffASE/decision-browser/5c31d0177ff269046397d53febd88f8a3af416ca/docs/assets/navigation-comparison.svg)

Estimated API costs include failed attempts. For time we excluded MCP startup
and compared the 43 combinations of task, model and round that all three
tools finished.

### Which tasks were harder?

Opening the Python tutorial took Decision Browser two model calls per run.
Finding a book in the Travel category took three. Opening `Array.map()`
on MDN took four to six.

![Finishes out of 12 for Decision Browser, jev-ultrafast and jev-ra. Python, GitHub, W3C and Books each had 12, 12 and 8 finishes. Rust had 12, 11 and 12. MDN had 12, 0 and 0.](https://raw.githubusercontent.com/HaffASE/decision-browser/5c31d0177ff269046397d53febd88f8a3af416ca/docs/assets/navigation-tasks.svg)

An external observer checked the URL, page title and whether the agent
stopped normally. Of 216 runs, **175 finished**, 25 reached the page
without finishing and 16 missed it.

[Method and results by site](https://github.com/HaffASE/decision-browser/blob/v1.0.1/docs/benchmarks/2026-12-24-repeat216/README.md) ·
[216 attempts](https://github.com/HaffASE/decision-browser/blob/v1.0.1/docs/benchmarks/2026-12-24-repeat216/attempts.csv) ·
[711 model calls](https://github.com/HaffASE/decision-browser/blob/v1.0.1/docs/benchmarks/2026-12-24-repeat216/calls.csv)

### Decision Browser vs. GPT-6.1 Terra Medium

In a [separate test on 22 December 2026](https://github.com/HaffASE/decision-browser/blob/v1.0.1/docs/benchmarks/2026-12-22-navigation/README.md#navigation-results),
Decision Browser (DB) build [`c96c563`](https://github.com/HaffASE/decision-browser/commit/c96c563064b037b96a897b266f9db1ba104b6a4c)
used Jev 1.16, GPT-6 Luna and Gemini Decision 2. Terra ran the same six
tasks later that day, controlling Playwright directly.

![Out of 24 runs each, DB with Jev and Luna finished 23, DB with Gemini 24 and Terra Medium 21. Estimated costs were $0.00302, $0.01051, $0.01424 and $0.07782. Median times were 7.38, 6.26, 5.63 and 8.36 seconds.](https://raw.githubusercontent.com/HaffASE/decision-browser/5c31d0177ff269046397d53febd88f8a3af416ca/docs/assets/terra-navigation.svg)

Terra reached the target on all 24 attempts but timed out three times on
GitHub. Cost and median time include failures. Both timers include startup.
Only DB's timer includes closing Chrome.

### From a click to a rail itinerary

Terra passed **21 of 21 scenarios**. Each DB model passed 14 tasks without
approval and seven in separate runs with scripted approval.

![Median seconds for Decision Browser across three models versus Terra. Basic actions took 2.57 vs 5.54, the public page 4.03 vs 6.19, workflows 3.97 vs 8.03 and long tasks 13.52 vs 26.47.](https://raw.githubusercontent.com/HaffASE/decision-browser/5c31d0177ff269046397d53febd88f8a3af416ca/docs/assets/browser-scenarios.svg)

The chart uses 63 passing DB runs and 21 Terra runs. Both include checks
and cleanup. The [scenario report](https://github.com/HaffASE/decision-browser/blob/v1.0.1/docs/benchmarks/2026-12-22-navigation/README.md#scenarios)
also records the 21 initial DB runs that stopped for approval.

## Upgrade an existing installation

Close the client and keep the same installation scope. For Codex across
all projects, run

```sh
npm exec --yes --package=@haffa/decision-browser@1.0.1 -- decision-browser upgrade codex --global
```

Use `claude` or `both` for other clients. For a single project, replace
`--global` with `--project /absolute/path/project`. Run `doctor` with the
same scope and restart the client.

The package bundles both Rust executables. The launcher checks the selected
executable's SHA-256 before starting it. Setup copies it into a persistent
runtime and registers the MCP server and skill. The package has no install
scripts or npm dependencies. Set `DECISION_BROWSER_CHROME` if automatic
browser discovery fails.

[Offline setup](https://github.com/HaffASE/decision-browser/blob/v1.0.1/docs/installation.md#guided-setup) ·
[Uninstall](https://github.com/HaffASE/decision-browser/blob/v1.0.1/docs/installation.md#update-or-remove) ·
[Source](https://github.com/HaffASE/decision-browser) ·
[MIT license](https://github.com/HaffASE/decision-browser/blob/v1.0.1/LICENSE)
