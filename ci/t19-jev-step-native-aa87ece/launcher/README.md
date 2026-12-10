Portable hosted entry with Python3.13.5 and a preverified official CfT160 executable:

```sh
python -B launcher/run_native.py --case stock_below --evidence /absolute/fresh/cases/stock_below --chrome /absolute/owned/chrome
python -B launcher/run_native.py --case metered_below --evidence /absolute/fresh/cases/metered_below --chrome /absolute/owned/chrome
python -B launcher/run_native.py --case metered_boundary --evidence /absolute/fresh/cases/metered_boundary --chrome /absolute/owned/chrome
```

Each call creates a fresh hash-locked stock Jev-ra0.2.8/browser-harness0.1.13 venv, private runtime/profile, ordinary sandboxed Chrome and its own daemon/listener. The native process invokes the sealed cases module with the exact stock Session factory. Cases call public native MCP handlers in-process, retain the original terminal or ToolError, and use scripted in-process replies with no HTTP/model inference. Chrome uses the known standard headless900×700 arguments; Mac Chrome alone omits HOME. All other processes retain private HOME/config/temp/state. Supported target viewport900×557, native locale and process TZUTC are measured independently before the actual native close.

The fixture uses only numbered documents and ordinary Continue anchors. The below pair shares identical neutral pages and Ready complete at2. Boundary returns a short benign503 document on each first visit and neutral200 on reload, with enough ordinary reference text for unchanged stock thin-page/site-error guards. Case-owned explicitly labelled stale exceptions happen after successful native reloads. No product, SDK, policy, trust or security settings are changed.

Outputs are top-level `native-case.json`, original `case.json` (byte-identical retained `case/case.json`), `fixture-events.json`, `browser-observation.json`, `native-host.json`, `native-probe-command.json`, `launcher-result.json`, `runtime-cleanup.json`; pinned wheel/source evidence is in `dependencies/`. Raw Chrome `ps` strings are bound to the same PID/executable/profile and complete argv, preserving executable paths containing spaces. No shell splitting is used to manufacture the executable name.

Independent standard-library verification after cleanup:

```sh
python -B launcher/verify_native.py --evidence /absolute/cases/stock_below --case stock_below --platform linux
python -B launcher/verify_native.py --suite /absolute/cases --platform linux
```

Use `macos` for the other hosted job. Single proof status is `PASS_NATIVE_JEV_STEP_CASE`; suite status is `PASS_NATIVE_JEV_STEP_SUITE`. The suite verifies all original cases, same hosted identity, distinct profiles/runtimes, and exact pure below-limit comparison criteria copied from the frozen cases module. Existing verification files are compared rather than overwritten. Missing or contradictory facts produce INCOMPLETE and nonzero exit. This remains an unscored native diagnostic with a started-Session-operation convention; it does not establish full T19 or shared DB/Jev counter parity.

Offline-only tests:

```sh
python -B launcher/test_launcher.py -v
```
