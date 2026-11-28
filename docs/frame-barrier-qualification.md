# Frame barrier qualification

The 3C0 experiment leaves D0 incomplete. The production browser policy keeps
`frame-src 'none'` while child execution and request ownership need further
qualification. The experiment is available as the Rust example
`examples/frame_barrier_probe.rs`.

## Reproduce the experiment

Set an absolute path to the installed Chrome or Chromium executable and choose
a new absolute output directory. The example creates disposable browser
contexts, two IPv4 loopback servers and its own headless Chrome profile.

```bash
export DECISION_BROWSER_CHROME='/absolute/path/to/chrome'
cargo run --locked --release --example frame_barrier_probe -- \
  /absolute/new/frame-barrier-evidence
```

The example runs eight cases under each of three policies and writes
`report.json`, `inspection-report.json`, `strict-report.json`, their traces and
`summary.json`. Its final checks reproduce the recorded negative signatures.
A successful exit confirms those assertions. Enabling frames remains gated on
separate D0 and D3 acceptance for each supported browser environment.

Each root session acknowledges its request-stage Fetch guard before navigation.
Owned child targets are automatically attached with `waitForDebuggerOnStart`.
The inspection policy asks the paused child for its effective origin before
resuming. The strict policy also rejects requests whose correlated frame lacks
a committed HTTP(S) document on the allowed origin. This deliberately tests
both request and script barriers without a response CSP masking their effects.

The run uses eight fixed cases, a 900 ms observation window per case, five-second
CDP response limits, a ten-second WebSocket upgrade limit, 32 KiB HTTP headers,
at most 32 active fixture connections and at most 20,000 trace rows per policy.
Trace entries contain local fixture data and temporary identifiers. All
decisions use the local deterministic policy.

## Recorded result

On macOS with Chrome `158.0.8127.89`, the independent fixture server observed
the following effects on 28 November 2026. Every case recorded zero requests
at the forbidden server.

| Case | Origin guard with child resume | Strict known-document guard |
| --- | ---: | ---: |
| Same-origin child document | 1 | 0 |
| Same-origin redirect | 1 | 0 |
| Redirect to forbidden origin | 0 | 0 |
| Forbidden child document | 0 | 0 |
| Opaque sandbox child | 1 | 0 |
| `srcdoc` bootstrap | 1 | 0 |
| Initial `about:blank` bootstrap | 1 | 0 |
| Same-origin child replaced by opaque sandbox | 2 | 0 |

The first child HTTP request and redirect appeared in the parent's Fetch
session before the allowed server received them. The opaque child's effect
reported `self.origin === 'null'` after its guarded session was resumed.

The `srcdoc` and initial `about:blank` scripts ran without a separate child
`Target.attachedToTarget` event. The strict run blocked their effect requests,
but the `srcdoc` console marker had already demonstrated script execution.

In the `about:blank` case, the effect's `Fetch.requestPaused.frameId` identified
the parent. Matching `Fetch.networkId` to `Network.requestWillBeSent` identified
the actual child frame, loader and `documentURL`. The strict policy needed this
correlation to reject that effect request.

Reading `self.origin` through Runtime on the paused opaque child produced no
answer before the observation window ended, including when the evaluation
specified a 100 ms timeout. That child remained paused. Separately, denying
unknown committed frames also denied every legitimate initial child document.

## Remaining gates

D0 still requires a workable initial-document authorization path, a barrier
before unsupported bootstrap scripts execute, and lifecycle evidence covering
supported same-origin process replacement. The experiment's process transition
uses an opaque sandbox. Accessible frame replacement requires its own proof.
Equivalent Linux evidence and the later D3 input, geometry and
stale-target checks are also required before enabling frames.

These findings apply to the tested policies and browser version. The next
implementation work must address the recorded gaps. The ARIA and open-shadow
work can be qualified independently.
