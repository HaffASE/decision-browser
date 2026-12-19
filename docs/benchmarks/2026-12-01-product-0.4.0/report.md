# Decision Browser 0.4.0 product and standalone qualification

On 1 December 2026 the published `0.4.0` executable confirmed **8/63** first attempts through its public MCP interface with `task_scope`. The standalone runner built from the `v0.4.0` source confirmed **63/63** first attempts. Each path attempted the same 21-case corpus once with each of three live provider routes.

| Route | Product MCP confirmed | Product provider calls | Standalone confirmed | Standalone provider calls |
| --- | ---: | ---: | ---: | ---: |
| TypeSafe Jev | 2/21 | 140 | 21/21 | 113 |
| OpenAI Decision Luna | 3/21 | 110 | 21/21 | 113 |
| Gemini Decision | 3/21 | 150 | 21/21 | 116 |

All three product matrix commands completed with exit code 1 after recording
every attempt. All three standalone commands completed with exit code 0.

The runs overlapped in time. These data do not support a latency comparison. The product interface reports the configured provider but does not expose the model returned by each provider response. The standalone rows retain that response model in the accompanying JSON.

## Product outcomes

| Terminal reason for an unconfirmed attempt | Jev | Luna | Gemini |
| --- | ---: | ---: | ---: |
| `action_outcome_unknown` | 2 | 2 | 4 |
| `budget_limit` | 5 | 0 | 3 |
| `execution_failed` | 0 | 1 | 0 |
| `task_scope_expansion_required` | 10 | 11 | 7 |
| `verification_failed` | 2 | 4 | 4 |

`task_scope_expansion_required` means the product stopped an action outside the admitted ordinary operation scope. Other attempts exhausted budgets, failed independent checks or returned an unknown action outcome. The separate standalone runner has its own action-selection loop and does not exercise the product admission path. The earlier standalone success rate therefore cannot establish success through the public MCP interface.

The corpus counter uses an onclick handler and a JavaScript POST. The separate native counter acceptance uses a form submit button. The product classifies these controls differently. The successful native counter run and the blocked corpus counter exercise different actions.

Each product result also records the fixture oracle, functional state, artifact hash verification, and server exit status. A clean process exit alone does not establish browser cleanup or completion of an uncertain action. Original unsuccessful attempts remain in the totals; no automatic reruns were used.

## Binary and method

- Release source is `v0.4.0`, commit `e943cfc0eb3135a68f627f3dcd51641bab675182`.
- Published macOS arm64 executable SHA-256 is `f3282683483d16b9d6db028a17f92bae3fa4a456d76ba0ba3058c34fe475c114`.
- Product MCP harness SHA-256 is `aee741414e6686a1cc32870dbd02dcda69ef0c44b63ccaa4296bb910e4b4a383`. This recorded executable predates the later bounded stderr reporting enhancement in the development source.
- Standalone executable SHA-256 is `8efda51fe81c7e7602da89f937f26f7bb57e2143214d88c89b22aca918b61172`.
- Corpus SHA-256 is `15d593fb5d0789bb9b69cf0fdfeae02b47a13b67b66b6f335b911f6238223b8e`.
- Both paths used macOS arm64, Chrome `158.0.8127.89`, isolated browser tasks and the per-case checked-in limits. The ceiling was 312 provider calls per route and path.
- Twenty cases use controlled HTTP fixtures with independent server-side oracles. The public case starts at `https://about.google/` and checks navigation to `https://about.google/products/`.
- The product harness starts a fresh stdio server per case, verifies the supplied binary SHA-256, translates the corpus checks to public MCP checks, and verifies returned artifacts.

The accompanying [results.json](results.json) contains all projected attempt outcomes, per-route aggregates, source-file SHA-256 values and hashes of the original JSONL rows. Raw requests, page context and local transcripts remain in the local evidence directory. These results describe published `0.4.0`. The accumulating development changes require their own qualification.

## Public page extraction

The same published binary also attempted four model-free page extractions with document-title and literal-content checks. Successful runs returned complete artifacts with verified chunk and whole-artifact SHA-256 values.

| Page | Outcome | Model calls | Artifact bytes |
| --- | --- | ---: | ---: |
| [example.com](https://example.com/) | verified | 0 | 1481 |
| [IANA example domains](https://www.iana.org/help/example-domains) | verified | 0 | 985 |
| [W3C historical project page](https://www.w3.org/History/19921103-hypertext/hypertext/WWW/TheProject.html) | verified | 0 | 1248 |
| [CERN historical project page](https://info.cern.ch/hypertext/WWW/TheProject.html) | `document_changed` | 0 | — |

A separate curl HEAD request to the CERN URL returned exit code 60 and an expired-certificate error. The evidence does not establish a causal connection between that TLS result and the product’s `document_changed` outcome.

## Supplementary client checks

The same published executable was also exercised against owned loopback counters with local deterministic provider and host-model adapters. These checks made zero external model requests.

| Client or mode | Observed result |
| --- | --- |
| Codex App Server, task_scope | Three effects, zero forms, verified artifact |
| Codex App Server, standard_form, scripted acceptance | Three effects, one form, verified artifact |
| Codex App Server, standard_form, scripted decline | blocked/admission_declined, zero effects and provider calls |
| Codex App Server, standard_form, scripted `reviewed: false` | One form, blocked/admission_declined, zero effects and provider calls |
| Codex CLI 0.172.0, `codex exec` | Three effects, three provider calls, verified artifact, exit code 0 |
| Codex TUI, standard_form, acceptance | Form response observed, three effects, three provider calls, verified artifact |
| Codex TUI 0.172.0, standard_form, manual `False` | Codex sent `reviewed: false` after 41.352 seconds. The task stopped with `blocked / admission_declined`, zero browser steps and zero provider calls |
| Existing headed Chrome | Two original tabs preserved, selected tab unchanged across 37 observations, task tab closed |
| Claude Code 2.1.314 with local Anthropic protocol adapter | Full MCP task and artifact cycle, three effects, three provider calls, verified artifact |

The native Codex TUI supervisor terminated the CLI with SIGTERM after capturing the completed task and removed its temporary directory. Native Claude form interaction has no completed result. The completed Claude CLI check used a local endpoint and establishes that client protocol path.

In the first three native Codex TUI attempts intended to exercise refusal, one ended without a resolved form outcome and two completed with three counter increments each. The third attempt's stdio transcript records the client sending `{"action":"accept","content":{"reviewed":true}}`. The terminal recording shows the initial selection at `True`. It does not identify which input submitted the form.

In the fourth native attempt the server reported `blocked / admission_expired` 118.979 seconds after emitting the form. Codex sent `cancel` 20 milliseconds later. The fixture recorded zero requests to increment the counter and zero provider calls.

In the fifth attempt, Codex ran directly in Terminal and the operator selected `False` in the native form. The test harness supplied no form input. The stdio recording shows one form and one reply with its matching request ID, `{"action":"accept","content":{"reviewed":false}}`, 41.352 seconds later. The published binary returned `blocked / admission_declined` with zero steps and zero calls. The independent fixture recorded a counter of zero and no events.

The live matrices above cover the recorded macOS environment. The same live matrix on Linux needs separate evidence. [Reproduction instructions](../../verification.md#published-product-mcp-matrix)
