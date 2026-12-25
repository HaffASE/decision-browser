# Decision Browser native npm launcher

The `@haffa/decision-browser` package contains the Rust executables for macOS
arm64 and Linux x64. The launcher selects the matching executable and checks
its SHA-256 before running it. Node.js 20 or newer is required.

Install Chrome or Chromium separately. To install from a local 1.0.0 tarball,
substitute its path and run the command below.

```sh
npm exec --offline --yes --package=/absolute/path/haffa-decision-browser-1.0.0.tgz -- decision-browser setup
```

The wizard asks where to install, which coding client to use (Codex, Claude
Code or both), and which provider to configure. One project is the default;
choose an existing directory, or select installation for all your projects.
To install for all your projects and skip the scope question, append
`--global` to the setup command.

For the published 0.4.0 line, use the registry command below. Verify the
connected server version and available tools before using a workflow.

```sh
npm exec --yes --package=@haffa/decision-browser@0.4.0 -- decision-browser setup
```

Supply `--project /absolute/path/project` to skip the scope and directory
questions. A client such as `setup codex` skips the client question. For
unattended registration and machine output, use
`install codex --global --json` or select a project with `--project PATH`.

For hosted providers, the wizard offers existing credentials or hidden API-key
input. A saved key belongs to the shared private provider profile, normally
in your user configuration directory. You can keep the current settings or
choose a local System One service without a key. Review the choices before
installation. Setup reports its progress and ends with a readable summary;
it performs no model API call.

Setup copies the native executable into a persistent runtime and writes
managed MCP settings and the agent skill at the selected scope. Restart the
coding client, review its trust and MCP prompts, then call `capabilities`.
See the [installation guide](https://github.com/HaffASE/decision-browser/blob/main/docs/installation.md)
and [provider guide](https://github.com/HaffASE/decision-browser/blob/main/docs/providers.md)
for credential storage and verification.

Version 1.0.0 defaults to `task_scope`, so ordinary tasks start without a
Decision Browser form. Add `--admission standard_form` to `setup`, `install`
or `upgrade` to request scope confirmation. The installer keeps an explicitly
selected mode across later installations and upgrades. Version 0.3.0 defaulted
to `standard_form`. Older managed registrations with no recorded choice adopt
`task_scope` on upgrade to 1.0.0.

Version 1.0.0 adds `browser_run` for a goal call that returns on completion,
human handoff or 60 seconds of waiting. It also accepts
`start_task.request.require_confirmation: true` to require a scope form for one
task. Read live discovery and `capabilities.workflows` before using either.
See [the workflow contract](https://github.com/HaffASE/decision-browser/blob/main/docs/mcp-tool-metadata.md#two-workflows)
for arguments, checks and recovery.

Use the same scope for `setup`, `install`, `upgrade`, `uninstall`, `doctor`,
`install-status` and `recover-install`. Choose either `--global` for user-level
MCP settings and personal skills or `--project PATH` for one project. See
[user installation locations](https://github.com/HaffASE/decision-browser/blob/main/docs/installation.md#install-for-all-your-projects).

Close the coding client before upgrading. For a user installation, run

```sh
npm exec --offline --yes --package=/absolute/path/haffa-decision-browser-1.0.0.tgz -- decision-browser upgrade codex --global
```

For one project, replace `--global` with `--project PATH`. Run `doctor` with
the same scope and restart the client.

The package has no lifecycle hooks or npm dependencies. Installation and launch
use the bundled executable and local files. Set `DECISION_BROWSER_CHROME` to the
browser executable when automatic discovery is insufficient.

For direct native installation, use the matching 1.0.0 archive. The
previous [published 0.4.0 archives](https://github.com/HaffASE/decision-browser/releases/tag/v0.4.0)
remain available.
Source builds and release packaging use the
[release procedure](https://github.com/HaffASE/decision-browser/blob/main/docs/releasing.md).
The checked-in package template stays private. The release builder creates the
public package after verifying both platform candidates.
