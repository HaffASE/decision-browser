One case per fresh hosted macOS15 arm64 Python3.13.5 invocation:

```sh
python -B jev_run.py --chrome /absolute/owned/CfT160/executable --case wall75 --evidence /absolute/fresh/cases/jev-ra-wall75
python -B jev_run.py --chrome /absolute/owned/CfT160/executable --case attempts --evidence /absolute/fresh/cases/jev-ra-attempts
python -B jev_run.py --chrome /absolute/owned/CfT160/executable --case bytes --evidence /absolute/fresh/cases/jev-ra-bytes
```

The wrapper creates a fresh private pinned venv and independent case runtime, verifies the same public wheels/installed sources used by the proven Mac v2 arm, and invokes the stock MCP once. Chrome has an explicit fresh profile and ordinary sandbox; only Chrome omits HOME. Daemon/MCP keep private roots, TZUTC, machine-native locale and supported MCP viewport900×557. No language flag or retry/prefetch policy override is applied.

The native Jev run and observation semantics copy the successful Ubuntu wall75 and numbered wire-v3 controls. The original monotonic clock starts immediately before `browser_open`; it covers open, passive realm observation, and actual `browser_run`. `wall75` is late=true with the original75s observer and exact shared late-response gate. Wire modes retain stock retry/prefetch behavior, raw native error envelopes and exact admitted/denied HTTP bodies. Cleanup outputs remain separately labelled and are never promoted to task success.

Files are emitted directly in the supplied case directory: `native-case.json`, `independent-case.json`, the exact finalized `deadline-case.json` or `wire-cap-case.json`, provider bodies/responses, MCP messages and original errors. Independent-case bytes copy the finalized common helper file. `browser-observation.json` records actual version/process/profile/renderer before native run; any missing measurement is retained as renderer_limit without replacing original execution. The validator determines completion from actual native and wire evidence.

Dependency logs and `dependency-verification.json` are under `dependencies/`. `case-provenance.json` binds their SHA to the original native-case SHA and probe bytes. `runtime-cleanup.json` covers both case and venv roots. The wrapper expects ref `refs/heads/codex/t19-macos-limits-aa87ece-keyless-20261210`, job `t19-shared-macos-arm64`, first run attempt, and standard nonsecret hosted-runner identity variables.

Offline regression command, with the four exact shared case/meter helpers alongside this payload:

```sh
python -B jev_test.py -v
```

These controls are unscored, keyless local transport/deadline observations. They do not establish paid-provider reliability, equal physical dispatch/step semantics, or a cause of earlier local failures.
