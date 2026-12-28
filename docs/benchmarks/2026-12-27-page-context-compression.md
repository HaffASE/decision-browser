# Repeated navigation labels in Luna requests

**Decision, 2026-12-27.** Keep the standard page context (A) and stop before a paid pilot. The candidate (B1) reduced total request bytes by **0.80%** and affected **6 of 50 tasks**. We had required both a 5% reduction and at least 10 affected tasks. The [experiment PR](https://github.com/HaffASE/decision-browser/pull/57) was closed without merging.

## What we tested

Each decision must make sense on its own. B1 replaced a repeated block at the start of the visible text with a marker pointing to the same ordered link labels in the current action list. The remaining text stayed intact. A Chrome regression reconstructed the original text from the current request and followed a link in the replaced block. A control with completion checks retained the full text.

The first request always used A. Two consecutive complete observations had to agree on 5–32 unique leading link labels and their destinations. Labels had to total 250–4,096 UTF-8 bytes. The original request had to fit the budget, and the replacement had to save at least 128 bytes and 3% of that request.

## Offline measurements

A scripted controller followed fixed paths in Chrome on local synthetic pages. The harness intercepted the complete serialized Luna body before HTTP. It compared A with the B1 candidate on the same inputs, including instructions, escaped text, history and choices. Totals include first decisions and unchanged requests. Each group contained ten tasks.

| Group | Decisions | Tasks affected | A bytes | B1 bytes | Bytes saved |
| --- | ---: | ---: | ---: | ---: | ---: |
| Documentation | 20 | 2 | 36,901 | 36,398 | 503 |
| Catalog | 20 | 2 | 38,577 | 38,074 | 503 |
| Article | 20 | 2 | 39,997 | 39,494 | 503 |
| Scrolling | 30 | 0 | 44,415 | 44,415 | 0 |
| Route change | 20 | 0 | 28,024 | 28,024 | 0 |
| **Total** | **110** | **6** | **187,914** | **186,405** | **1,509** |

Local macOS and [Linux CI](https://github.com/HaffASE/decision-browser/actions/runs/52176273754/job/161343053356) matched in all five groups. Both complete runs had zero Chrome setup retries. Earlier interrupted development runs were excluded.

Only six requests qualified. Another 12 lacked a matching previous block. Counting their potential 3,018 bytes would bring the reduction to 2.41% on these same paths, still below 5%. This calculation was excluded from the B1 result. Relaxing the previous-match rule alone looks unlikely to justify a pilot on this workload.

## Limits and next decision

No paid requests were made. Scripted paths cannot establish model accuracy, task success, token savings or cost. The related fixtures also cannot estimate how often real pages qualify.

Revisit this approach if a different workload or compression rule shows substantially more removable text. Before rollout, compare choices on identical inputs and independently verified outcomes on free-running tasks. Count every attempt, including failures and retries, in cost per verified success. Extra decisions can erase a per-request saving. See the [paired evaluation protocol](https://github.com/HaffASE/decision-browser/blob/aee3b453db0a269b7d688e8b46cc6a57ce901f02/docs/page-context-evaluation.md).

## Reproduce the screen

Use a separate checkout of the [archived experiment](https://github.com/HaffASE/decision-browser/tree/aee3b453db0a269b7d688e8b46cc6a57ce901f02) with Chrome installed and loopback access. The test exists only at the experimental revision.

```sh
git fetch origin codex/page-context-ab
git worktree add --detach ../page-context-screen aee3b453db0a269b7d688e8b46cc6a57ce901f02
cd ../page-context-screen
cargo test --locked --lib --features page-context-lab page_context_chrome::shadow_screen -- --ignored --nocapture --test-threads=1
```

Read the `all` row. A passing test confirms completion of the [fixture assertions](https://github.com/HaffASE/decision-browser/blob/aee3b453db0a269b7d688e8b46cc6a57ce901f02/src/task_runner/page_context_chrome.rs). The adoption flag for this run was `meets_screen_thresholds: false`.
