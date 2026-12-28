# Offscreen link word boundaries

The [previous Linux failure](../2026-12-27-input-observation/README.md#test-results)
reproduced on the archived B6 binary. Chromium 151 offered a scroll
for `𐐀Widget.map()` although the goal contained no separate mention of
`Widget.map()`. The same letter on the right correctly blocked the offer.
Chrome 159 on macOS rejected both. The label, URL and viewport were the
same in the two directions.

## Diagnosis and fix

After lowercasing, the Deseret letter is `𐐨` (U+10428). On the affected
engine the original Unicode character class with the end anchor returned
false for that letter. The slice already contained both UTF-16 code units.
Testing the entire character returned true. The following two expressions
reproduce the difference on the tested Linux browser.

```js
/[\p{L}\p{N}\p{M}\p{Pc}]$/u.test('𐐨')   // false
/^[\p{L}\p{N}\p{M}\p{Pc}]$/u.test('𐐨')  // true
```

The [observer](../../../assets/matrix_observation.js) locates the start of
the preceding code point, then uses the same whole-character check on both
sides. An unpaired surrogate in a DOM label cannot match part of a valid
character. A failed occurrence still allows a later standalone mention.
The same visibility, origin, URL and target checks apply before scrolling.
Clicking still requires a fresh visible target and a separate decision.

The new [browser regression](../../../src/matrix_browser.rs) failed on
the old script with just `𐐀Widget.map()`. It checks letters, numbers,
combining marks and connector punctuation on each side, emoji separators,
a malformed label and a valid non-BMP label. The original stale-link and
click test is unchanged. An isolated diagnostic also placed each of the
1,112,064 Unicode scalar values before and after the name. On each browser
the matcher agreed with separate Unicode category tests for every value.
The diagnostic ran the matching function in an isolated browser context.

## Request accounting

The [paired MCP control](../../../scripts/action-readiness-safety.test.mjs)
used `Open 📘Widget.map()📘` and a three-call limit. On both systems, both
builds offered scrolling before a click, made exactly one destination visit
and finished in two steps. Each run recorded three local decisions,
three reported calls and zero text requests. Hidden content stayed out of
the provider payload and protocol replies.

The separate [Linux](linux/summary.json) and [macOS](macos/summary.json)
smoke runs used one pair for each of the 17 readiness scenarios. All
34 attempts per OS succeeded. Each build produced 17 useful first results,
34 decisions, one text request and 35 reported calls on each OS. No
individual case increased any call counter. These are functional checks
with a loopback provider. They provide no new latency estimates or live
model results.

The previous executable was built from
`1235dbf79610e39a2bafd5b1d4bf0d972efbd8ad`. The tested candidate is
`9fa9742757c1b52edf4ef8911f3468313d3dc81a`. The smoke driver used a copy
with only the baseline revision constant changed to the previous revision.
The fixtures, verifier and limits stayed fixed. Both browsers ran with
their sandboxes enabled. Linux used the non-root Playwright container
with external networking disabled.

Recheck the two smoke journals from the repository root with

```sh
node scripts/verify-action-readiness.mjs docs/benchmarks/2026-12-28-widget-link/linux
node scripts/verify-action-readiness.mjs docs/benchmarks/2026-12-28-widget-link/macos
```

## Regression results

| Check | Linux arm64 | macOS arm64 |
| --- | ---: | ---: |
| Browser | Chromium 151.0.7922.34 | Chrome 159.0.8154.113 |
| Rust 1.100.0, format, check and Clippy with warnings denied | Pass | Pass |
| Full Rust suite including ignored tests, final run | 670/670 | 670/670 |
| MCP tests included above | 83/83 | 83/83 |
| P1 Node tests including seven paired controls | 17/17 | 17/17 |
| Standard Node CI | 262 passed, 3 platform skips | 265/265 |
| Additional timing checks | 3/3 | 3/3 |
| Headed browser tests under Xvfb | 2/2 | — |

The original Linux regression passed three consecutive targeted runs
and the full suite. All three full Mac runs passed both Unicode tests.
The first two Mac runs each finished with 669/670. One test timed out
waiting for Chrome's CDP endpoint in each run, first the approved route
check and then the extraction redirect check. Both failed at startup
before page observation. Each passed in isolation and in the last full
run with unchanged deadlines. The cause of the intermittent startup
timeouts remains unconfirmed. The Mac release build completed with
the previously observed LLVM debug symbol stripping warning.

Independent review approved the implementation and checked the Linux
test inventory and the request counts against the raw journals on both
systems. The prior timing and safety reports describe their original
builds and remain unchanged.
