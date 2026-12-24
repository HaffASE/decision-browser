# Task isolation and evidence for a saved change

A user asks the agent to mark exactly one task Done, leave every other task
alone and save once. Two failures can look indistinguishable from success on
screen. The application can change another record outside its journal, or the
agent can save the correct value twice. The first requires a direct read of
stored records. The second requires the full operation history.

This work adds an opt-in MCP result for applications with a trusted host and a
separate set of disposable six-row boards. The existing 21-case product matrix
keeps its definitions, scoring, budgets and entry points.

## What the evidence supports

| Question | Evidence | Limit |
| --- | --- | --- |
| Does the comparison detect wrong records, rollbacks and duplicate submissions? | [16 deterministic Chrome cases](../../tests/task_isolation.rs) cover seven clean outcomes and nine controlled violations. | The driver deliberately chooses the actions. |
| Can a model stop too early? | [Historical trials](../benchmarks/business-verification/report.md) include the model selecting Done in S7 without saving. | This was a separate experimental agent. |
| Can a confirmed action still produce a false success? | With the original MCP, the page passed all 29 checks on S3-db and S5-wrong. Both runs returned `verified` with the external effect unknown. | The page verifier ended those runs. There was no recorded model DONE in either run. |
| Does the guarded host catch these problems? | The historical human-confirmed v2 series verified seven clean tasks and rejected all four application faults. S3-ui fell from three saves to one. | The host constrains which input is offered next. The result does not measure unrestricted target selection. |

The [exported results](../benchmarks/business-verification/results.json) distinguish
driver actions, explicit model claims, admission failures, MCP completion and
server effects. They describe earlier builds. Rerunning the tests below checks
the local checkout. It does not reproduce historical model decisions or human
approvals.

## How the implementation works

1. The [board host](../../examples/business_boards.rs) recognizes the exact
   request, verifies the initial state and binds a fresh board to one run.
   Each task has its own fixture. The model cannot supply a verifier or a
   verdict. A host dedicated to these requests rejects a legacy fallback.
2. The [runner](../../src/task_runner.rs) enforces the host's plan, rechecks the
   target and draft around admission, and consumes the final write permit
   before browser input. Only observation follows a possible save. A second
   response to the same approval cannot issue another input.
3. After browser cleanup the host drains the fixture and reads its rows and
   operation history. The [verification module](../../src/verification.rs)
   compares the complete maps and journal independently. It preserves extra
   operations and no-ops, including changes undone before the final snapshot.
4. The [MCP server](../../src/product_mcp.rs) checks publication of the page
   artifact and combines the three findings. A business result needs all three.
   Technical outcomes such as cancellation or uncertain delivery take priority.
   See the [versioned contract](../mcp-compatibility.md#version-2-business-verification)
   for missing evidence, consent requirements and compatibility.

The initial adapter trusts an isolated host with exclusive ownership of a
status record set. Its ordered actions and journal format are application
specific. A new service needs an independent read channel, trustworthy
operation attribution and a bound on observation time. A browser permit
limits dispatch within a run. An application must provide idempotency across
restarts or network redelivery. A single request can still cause multiple
effects inside an application.

## Run locally

From the repository root with the usual [development prerequisites](../../CONTRIBUTING.md),
run the following checks. The browser tests use fresh loopback boards. The
business suite uses a local provider and synthetic responses on the test
connection. No live API key or human approval is needed for these commands.

```sh
node docs/benchmarks/business-verification/verify.mjs
cargo test --locked --lib verification
cargo test --locked --example business_boards
cargo test --locked --test task_isolation -- --include-ignored --test-threads=1
cargo test --locked --test business_verification -- --include-ignored --test-threads=1
```

For a separate live trial, follow the [stdio host instructions](../mcp-compatibility.md#reproduce-the-isolated-board-checks).
Use a form-capable client and an approved provider budget. A missing form
channel stops the action. Never retry blindly. Preserve the original run,
check whether a write occurred and distinguish timeouts or declined approvals
from detected defects. Keep raw sessions, proposal identifiers, config,
credentials and local paths private.

## Design record and decision

These documents preserve the original Russian analysis. Source links point
to the integrated code. Historical baseline labels identify the experiments.
The comparison commands use the PR base, which carries the same matrix.

- [Isolation design and alternatives](prd-task-isolation-7.md)
- [All 16 expected UI, data and operation histories](test-spec-task-isolation-7.md)
- [Business verification design, rollout and acceptance criteria](decision-browser-business-verification.md)
- [Independent selection experiment, deferred](decision-browser-independent-choice-11.md)

**Decision to defer.** The current evidence is sufficient to demonstrate that
a correct screen can coexist with an incorrect write. Expanding to 33 model
trials now would still cover a single family of boards. Prioritize preventing
duplicate dispatches without a prescribed route and clearly reporting the
limits of page-only evidence. The proposed follow-up would expose all eligible
actions to the model, check its original choice before input and score the
outcome separately on the server. That experiment has not been implemented or
run.
