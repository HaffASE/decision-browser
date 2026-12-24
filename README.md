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

In the [latest full set of 216 attempts](docs/benchmarks/2026-12-24-final216/README.md)
on 24 December, Decision Browser finished **71/72** tasks. It reached the
target on all 72, but one MDN attempt hit the six-call limit.

| Compared with | Peer finished | Shared finishes | DB finished sooner | DB time excluding MCP startup |
| --- | ---: | ---: | ---: | ---: |
| jev-ultrafast | 60/72 | 60 | 51/60 | **14.0% less** |
| jev-ra | 40/72 | 40 | 34/40 | **15.1% less** |

We subtract each tool's own startup and take the median time ratio
across matching site, model and round combinations that both finished.
Neither peer finished MDN. No Luna attempts qualified against jev-ra.
On Books, Decision Browser took 4.8% less time than jev-ultrafast across
12 pairs and 8.1% less than jev-ra across eight.

In a [separate MDN repeat](docs/benchmarks/2026-12-24-mdn/README.md),
the original Gemini case finished within six calls. Decision Browser
finished 11/12 again. A different Gemini attempt hit a network timeout
after two calls. Neither peer finished any of the 12 MDN attempts.

After the [network settlement fix](docs/benchmarks/2026-12-24-mdn-network/README.md),
Gemini finished 4/4 on MDN with the same timeouts and six-call limit.
Decision Browser stayed at 11/12 overall. One Luna attempt left the
target for `join()` and timed out. Neither peer finished any attempts.

In the [MDN section-link repeat](docs/benchmarks/2026-12-24-mdn-luna/README.md),
Decision Browser ended on the target in 12/12 attempts with no network
settlement timeouts. Completion fell to 10/12. Two Luna clicks required
confirmation and were blocked before dispatch. Neither peer finished.

In the [latest MDN repeat](docs/benchmarks/2026-12-24-mdn-grant/README.md),
Decision Browser finished **12/12**, including **4/4 with Luna**. For
simple isolated tasks without a confirmation channel, the menu now
omits controls whose effects require a separate grant. Admission checks
and timeouts are unchanged. Neither peer finished an attempt.

The [earlier 216 attempts](docs/benchmarks/2026-12-24-latency/README.md)
and two Books studies of [link navigation](docs/benchmarks/2026-12-24-books/README.md)
and [Chrome shutdown](docs/benchmarks/2026-12-24-books-cleanup/README.md)
remain available separately.

### Previous comparison

On 23 December 2026, the local 1.0.0 build of Decision Browser finished
**70 of 72** navigation attempts, [jev-ultrafast](https://github.com/browser-use/jev-ultrafast/tree/86e0096bf086cc327dccfc365e6cf06af38ac7e6)
finished **58**, and jev-ra finished **48**. Most of the gap with
jev-ultrafast came from MDN. Decision Browser finished 11 of 12 attempts
there and jev-ultrafast finished none. On the other five sites the score
was 59 to 58.

Each row covers six sites and four rounds. **Reached** means the observed
URL and page title matched the target. **Finished** also requires a normal
stop. Median time includes startup and failed attempts. Costs are
API-equivalent estimates for all 24 attempts in the row.

| Tool and model | Reached | Finished | Median time | Cost for 24 runs |
| --- | ---: | ---: | ---: | ---: |
| Decision Browser · Jev 1.16 | 23 | 23/24 | 6.18 s | $0.003191 |
| jev-ra · Jev 1.16 | 21 | 20/24 | 6.75 s | $0.006096 |
| jev-ultrafast · Jev 1.16 | 23 | 20/24 | 6.17 s | $0.008401 |
| Decision Browser · GPT-6 Luna | 23 | 23/24 | 6.79 s | $0.010242 |
| jev-ra · GPT-6 Luna | 24 | 8/24 | 8.25 s | $0.026789 |
| jev-ultrafast · GPT-6 Luna | 19 | 19/24 | 6.84 s | $0.017023 |
| Decision Browser · Gemini Decision 2 | 24 | 24/24 | 6.89 s | $0.015011 |
| jev-ra · Gemini Decision 2 | 20 | 20/24 | 7.33 s | $0.020303 |
| jev-ultrafast · Gemini Decision 2 | 23 | 19/24 | 7.59 s | $0.028431 |

Decision Browser and jev-ultrafast were close on speed. Across their **58
shared finishes**, Decision Browser took 2.1% less time by median paired
ratio. It took 3.8% more time after subtracting tool startup. Excluding
one round with heavy host load put Decision Browser 0.9% behind with
startup included. Across all 72 attempts, Decision Browser cost **47.2%
less** than jev-ultrafast and **46.5% less** than jev-ra.

[Results by site, paired times and method](docs/benchmarks/2026-12-23-ultrafast/README.md) ·
[216 attempts](docs/benchmarks/2026-12-23-ultrafast/attempts.csv) ·
[681 model calls](docs/benchmarks/2026-12-23-ultrafast/calls.csv)

**Earlier comparisons.** In the [22 December benchmark](docs/benchmarks/2026-12-22-navigation/README.md),
standalone GPT-6.1 Terra Medium using Playwright reached 24 pages and finished
21 attempts (8.36 s median, $0.077821 total). In [21 browser scenarios](docs/browser-scenarios.md),
each Decision Browser model verified 14 tasks unaided and seven more with
a client answering confirmation forms. Terra passed all 21 directly.
That run used an earlier Decision Browser build.

[All 366 earlier attempts](docs/benchmarks/2026-12-22-navigation/attempts.csv) ·
[Benchmark archive](docs/browser-tasks.md#earlier-measurements)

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
