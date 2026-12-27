# ![Decision Browser](docs/assets/decision-browser.webp)

<p align="center">
  <a href="#quick-start">Start</a> ·
  <a href="#examples">Examples</a> ·
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="#guides">Guides</a>
</p>

**Decision Browser connects Codex and Claude Code to Chrome through MCP.**
Give your agent a starting page, a goal and a way to check the result.

- **Read a page.** Extract text, links or tables from a known URL without an extra model call.
- **Test a change.** Click a button in a fresh browser session and check what appeared.
- **Control access.** Ask to approve a task before the first page opens, or cancel it while it runs.

## Quick start

Install Chrome or Chromium on **macOS (Apple silicon)** or **Linux x64**.
With Node.js 20+, run the setup wizard for [version 1.0.2](https://github.com/HaffASE/decision-browser/releases/tag/v1.0.2).

```sh
npm exec --yes --package=@haffa/decision-browser@1.0.2 -- decision-browser setup
```

Choose one project or all projects, then select your coding client. Keep your
current provider settings for the first example and restart the client.

**Try this in Codex or Claude Code**

> Use Decision Browser to extract the main text from https://example.com/.
> Check that the page title is “Example Domain”. Show me the text and
> report how many model calls Decision Browser made.

Expect `verified`, the page text and **0 Decision Browser model calls**.
Your coding client still uses its own model.

[Install without Node.js](docs/native-installation.md#verify-and-install) ·
[Build from source](docs/installation.md#build-from-source) ·
[Upgrade from 0.4.0](docs/release-1.0.0.md) ·
[Troubleshoot setup](docs/installation.md)

## Examples

For clicks and typing, choose a [model provider](docs/providers.md).
Hosted providers can receive page text. Setup saves any key you enter in
plain text in a private profile shared across projects.

**Find a guide**

> Use Decision Browser to open https://docs.python.org/3/. Follow the link to
> the Python Tutorial and tell me the title and URL of its overview page.

**Test a local app** · [Start the sample counter](docs/browser-tasks.md#run-the-counter-example)

> Use Decision Browser to test http://127.0.0.1:8765/counter.html.
> Ask for my approval before opening the page. Click **inc** three times
> and verify that the counter shows **3**.

[See the MCP requests](docs/browser-tasks.md#example-requests) ·
[Understand approvals](docs/task-scoped-admission.md) ·
[Review safety limits](docs/browser-tasks.md#browser-access-and-privacy)

## Benchmarks

**Decision Browser finished 72 of 72 runs** at an estimated API cost of
**$0.0272**. On 24 December 2026 we tested development build
[`1c9d064`](https://github.com/HaffASE/decision-browser/commit/1c9d06474c6def205349e5e4fd2995cec9604f73)
against two other tools. Each ran the same [six navigation tasks](docs/benchmarks/2026-12-20-navigation/tasks.json)
with three models over four rounds.

![Of 216 attempts, 175 finished. Decision Browser finished 72 with 208 calls, jev-ultrafast 59 with 267 calls and jev-ra 44 with 236 calls. Their estimated totals were $0.0272, $0.0589 and $0.0497. Median times on shared finishes were 4.68, 5.08 and 5.16 seconds.](docs/assets/navigation-comparison.svg)

Across all attempts, including failures, Decision Browser cost an estimated
**53.8% less** than jev-ultrafast and **45.3% less** than jev-ra.
For timing, we excluded MCP startup and compared the
[43 combinations of task, model and round](docs/benchmarks/2026-12-24-repeat216/README.md#reading-the-readme-charts)
that all three tools finished.

### Which tasks were harder?

Decision Browser needed two model calls per run to open the Python
tutorial and three to find a book in the Travel category. Finding
`Array.map()` on MDN took **four to six calls**. Neither competing tool
finished that task within the limits.

![Each grid shows 12 attempts. Decision Browser, jev-ultrafast and jev-ra finished 12, 12 and 8 runs respectively on each of Python, GitHub, W3C and Books. Rust had 12, 11 and 12 finishes. MDN had 12, 0 and 0. In total, 25 runs reached the right page without finishing and 16 missed it.](docs/assets/navigation-tasks.svg)

Each number counts finishes out of 12 attempts. An external observer
checked the URL, page title and whether the agent stopped normally.
On MDN, jev-ultrafast reached the right page eight times but hit the
six-call limit in all 12 runs.

[Method and results by site](docs/benchmarks/2026-12-24-repeat216/README.md) ·
[216 attempts](docs/benchmarks/2026-12-24-repeat216/attempts.csv) ·
[711 model calls](docs/benchmarks/2026-12-24-repeat216/calls.csv)

### Decision Browser vs. GPT-6.1 Terra Medium

On [22 December 2026](docs/benchmarks/2026-12-22-navigation/README.md#navigation-results)
we tested Decision Browser (DB) build [`c96c563`](https://github.com/HaffASE/decision-browser/commit/c96c563064b037b96a897b266f9db1ba104b6a4c)
with Jev 1.16, GPT-6 Luna and Gemini Decision 2. Terra ran the same six
tasks later that day, controlling Playwright directly.

![Navigation over 24 attempts per setup. Decision Browser with Jev finished 23 at $0.00302 and a median of 7.38 seconds, Luna 23 at $0.01051 and 6.26 seconds, Gemini 24 at $0.01424 and 5.63 seconds. Terra Medium finished 21 at $0.07782 and 8.36 seconds.](docs/assets/terra-navigation.svg)

Terra reached the target on **all 24 attempts** but timed out three times
on GitHub. Estimated API cost and median time include failed attempts.
Both timers include startup. Only DB's timer includes closing Chrome.

<details>
<summary><strong>Decision Browser and Terra on 21 more scenarios</strong></summary>

Terra passed **21 of 21** [scenarios](fixtures/cases.json). Each DB model
also passed all 21 with scripted approval on seven tasks. The longest
workflows included planning a rail trip and researching a book.

![Median seconds for Decision Browser across three models versus Terra. Basic actions took 2.57 vs 5.54, the public page 4.03 vs 6.19, workflows 3.97 vs 8.03 and long tasks 13.52 vs 26.47.](docs/assets/browser-scenarios.svg)

Of 63 initial DB runs, 42 passed and 21 stopped for approval. The chart
combines those 42 passes with 21 separate runs using scripted approval.
Terra ran each case once. Both timings include validation and cleanup.
The [scenario report](docs/benchmarks/2026-12-22-navigation/README.md#scenarios)
explains the different procedures.

</details>

[Terra comparison method](docs/benchmarks/2026-12-22-navigation/README.md#method) ·
[All runs from 22 December](docs/benchmarks/2026-12-22-navigation/attempts.csv) ·
[Earlier comparisons](docs/browser-tasks.md#earlier-measurements)

## Guides

- **Set up** · [Installation](docs/installation.md) · [Providers](docs/providers.md) · [Glama](docs/glama.md)
- **Use the browser** · [Seven MCP tools](docs/browser-tasks.md#tool-reference) · [Read results](docs/browser-tasks.md#read-the-result) · [Recover a run](docs/browser-tasks.md#recover-a-run)
- **Manage access** · [Signed-in Chrome](docs/browser-control-stage-one.md#existing-chrome) · [Privacy](docs/context-evidence-privacy.md) · [Action limits](docs/action-classification.md)
- **Integrate** · [Client compatibility](docs/mcp-compatibility.md) · [Guarded action batches](docs/action-batches.md) · [Tool schemas](docs/mcp-tool-metadata.md) · [Agent instructions](skills/decision-browser/SKILL.md)
- **Contribute** · [Development](CONTRIBUTING.md) · [Verification](docs/verification.md) · [Releases](docs/releasing.md)

[MIT license](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.md) · [Security](SECURITY.md)
