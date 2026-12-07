# Jev rail form preparation

Jev completed all four scheduled rail attempts on development candidate
`d5f5338f84e47ad8793e59759d206f0903cbb872`, with ten provider calls and ten
browser steps per attempt. The two macOS and two Linux attempts each passed
all five exact fixture events and the product's completion checks.

## Reproduced failure

An instrumented copy of `5a2d1c677ecaeeb277fa1d7ebbff47b771a8b51a`
recorded these five Jev decisions on the initial rail page.

1. Click Find trains.
2. Wait.
3. Wait.
4. Click Find trains.
5. UNABLE.

Both required station fields remained empty in all five observations. Native
validation prevented the first search from reaching the fixture server. The
run used five provider calls and four browser steps, with zero recorded
workflow events. The trace establishes the observed failure sequence.
The model's internal reason for choosing those actions remains unknown.

The diagnostic build wrote traces only for the owned loopback rail fixture.
The fixture goal, expected fields and event sequence are recorded in the
[corpus](../../../fixtures/cases.json). The earlier full targeted comparison
remains in the [task progress report](../2026-12-01-task-progress/report.md).

## Experiments

Each row is one additional macOS Jev attempt on an isolated experimental
binary. The final candidate runs are recorded separately below.

| Variation | Calls | Steps | Correct events | Outcome |
| --- | ---: | ---: | ---: | --- |
| Original action menu with diagnostic trace | 5 | 4 | 0/5 | Two invalid submits, two waits, then UNABLE |
| Fill captions include the goal's station values | 5 | 4 | 0/5 | Same decisions |
| Submit caption names the empty required fields | 5 | 4 | 0/5 | Same decisions |
| Defer the invalid submit and keep direct fills | 1 | 0 | 0/5 | UNABLE |
| Deferral plus goal-oriented direct-fill captions | 1 | 0 | 0/5 | UNABLE |
| Offer one explicit preparatory fill at the submit's menu position | 10 | 10 | 5/5 | Verified |

The successful experiment filled York, filled Durham, then made a separate
search submission. The fixture recorded Express 09:20, Window with Quiet coach
enabled, Platform 4 and Save itinerary. Its artifact and exact event oracle
both passed.

The implementation offers preparation only for an ordinary validating native
submit whose form has a visible empty required field with a concrete supplied
value. A preparatory choice is a real `fill` with the field's target, value,
semantic fingerprint and admission. Another observation and decision are
required before submission. Direct fills and validation-bypass buttons remain
available. The caption contains the button and field names, while the value
stays out of the caption. Expanded captions use the existing privacy and byte
limits. [Behavior](../../mcp-compatibility.md#completion-and-budget-evidence-in-development-builds)

## Executable provenance

| Build | SHA-256 |
| --- | --- |
| Instrumented baseline | `bf0d522d745fcfaa3afe774ca767eeef3075ed9cd64a31daa78ceec59f4f7fb0` |
| Explicit-value caption | `84809755f95867bb4c1fd6962997a5963b040cc1cbfe9cd01e8421066267bda4` |
| Required-field caption | `5ae594b0e074120fd4d3bc257d3c3332850d7bae179a71bf6f8375eb66f6cfce` |
| Deferred submit | `293d85c924d54dcfc12e1803cd6464d9f07f46768101651fa8752a82b2bddf02` |
| Goal-oriented fill caption | `7b1526be7c1816ea302bbfdd1a40b74403f7fffdb64b3e37257d2fffed02f248` |
| Preparatory-fill experiment | `75b921437d4b87c6c72876054b0a7b559c6f0b07efcdc2aa3bcaa416cad5584a` |
| Final macOS arm64 | `c04658da60912a5c6b2865a6005d3ed18c7d85353cb85f1f7dbc21254e63b3a4` |
| Final Linux amd64 | `1fdee4899a400db90ca85076f278dd0f979ab456a7dfc09d9a1f135eb1c8e0cc` |

The final macOS harness SHA-256 is
`d26fc5a3137c711358697462df4acba2b7ff35aec5dc3409be4e36806148786a`.
The final Linux harness SHA-256 is
`2d3d9a088d3377cad43c4f58d64314ac4f8f4350847de548b28ee610a8978572`.
The source archive SHA-256 is
`e438c4307372d4986f473ba4f42903def4d8718b114e59ef57133ed5a2a6212a`.

## Final candidate verification

Two fresh Jev attempts ran on each platform. Each used the same
rail fixture, a new product server and a new fixture server, `task_scope`
admission, an isolated browser, a 24-step and 24-call ceiling, and a 180-second
deadline. The product's MCP result identifies the configured route. The
per-response model version remains unavailable. These four attempts cover
one workflow. macOS used Google Chrome 158.0.8127.89 on arm64. Linux used
Debian Chromium 156.0.8078.114 on amd64 under Rosetta, with an unprivileged
browser and seccomp enabled.

| Platform | Attempt | Result | Calls | Steps | Exact events |
| --- | ---: | --- | ---: | ---: | ---: |
| macOS arm64 | 1 | verified | 10 | 10 | 5/5 |
| macOS arm64 | 2 | verified | 10 | 10 | 5/5 |
| Linux amd64 under Rosetta | 1 | verified | 10 | 10 | 5/5 |
| Linux amd64 under Rosetta | 2 | verified | 10 | 10 | 5/5 |

Every attempt returned the expected stored verification artifact and a clean
server exit. The artifact SHA-256 is
`8cd756fc8359fb9bf875c8a687a6bef825573a8afe3e5a12ae1d5f8bad7371e1`.
The raw JSONL hashes identify every attempt.

| Attempt | SHA-256 |
| --- | --- |
| macOS 1 | `eff2c8ca4d97dfb423989bf9f3a2ac096edb8eace0e3cae45821b7e8e9a603d7` |
| macOS 2 | `2b02663c87a9acdfe31b6dc00849643ce43a95e330609bcb0a63acb3f72a4a0f` |
| Linux 1 | `84d1d6a5cfb5bc96af669d6e9936a654b3808dfbd5ddc49f6ba83dbd67bd2098` |
| Linux 2 | `98dbc70c2e765f07fb32b5df07efaa28f857e4058cf9791260f1de283c5562a2` |

All exploratory attempts and final attempts remain in the local evidence
directory. Four passing repetitions establish the observed outcome for this
fixture. Broader model and workflow qualification remains in the earlier
matrix reports.

## Local MCP checks

Five expected outcomes passed on the final macOS executable through Codex
App Server, MCP and Chrome, using 18 loopback provider calls and zero external
provider calls. The rail fixture completed all five events after two explicit
preparatory choices. On a second form with different field and button names,
both preparation choices and ordinary direct fills produced exactly one
correct POST. Caller-supplied values absent from the goal and page text stayed
out of every captured provider request. The validation-bypass Preview button
and a Help button belonging to another form remained offered.

A one-step budget allowed exactly one trusted field input and zero form
POSTs. Declining the initial standard form produced zero provider calls,
browser steps and fixture GETs or POSTs. The ordinary task grant covered
accepted field edits. This check exercised the initial grant and execution
boundaries. The wire summary SHA-256 is
`4df0e5cf81475fc355e5d3022790451d8f210b73515bbab206f52ed94276d9ea`.

The Linux runner removed its test containers, image tags and Cargo volumes
and returned Docker Desktop to its original stopped state. The cleanup record
confirmed an absent Docker socket and no remaining containers before shutdown.

The exact source passed 286 Rust tests across 13 executables, including the
Chrome tests, with zero failures or skips. The command was
`cargo test --locked --all-targets --no-fail-fast -- --include-ignored --test-threads=1`.
All 14 Node tests passed. Formatting, all-target Clippy with warnings denied,
JavaScript syntax, Python-free packaging and native version checks passed.

| Verification log | SHA-256 |
| --- | --- |
| Rust suite | `df8774c5539786e47adac4e49b086a811a119e93470b734b43a5115c48fc6aea` |
| Node tests | `53ef1a81b479e8556815481c47cf62b349554e33e2154eba9f72e9b3e78b85c4` |
| Linux cleanup | `498a00b83a481f2796aacc1e2964462e156f3f5d4e59fa8ca0b7dcc9353ed05d` |
