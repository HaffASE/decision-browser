# Installation

Version 1.0.0 provides guided installation for one project or all your projects.
Use a local npm tarball with Node.js 20 or newer, or a macOS arm64 or Linux
x64 archive. See the [preparation notes](release-1.0.0.md) and the
[available releases](https://github.com/HaffASE/decision-browser/releases).
Chrome or Chromium and the coding client are separate prerequisites.

New installations and direct server startup default to `task_scope`, which
starts ordinary browser tasks without a Decision Browser form. Select
`standard_form` to request scope confirmation. Version 0.3.0 defaulted to
`standard_form`; an older managed registration with no recorded choice adopts
`task_scope` on upgrade to 1.0.0. Explicitly selected modes are retained.

## Guided setup

With Node.js 20 or newer and Chrome or Chromium installed, substitute the
local 1.0.0 tarball path and run the command below.

```sh
npm exec --offline --yes --package=/absolute/path/haffa-decision-browser-1.0.0.tgz -- decision-browser setup
```

Or [verify and extract a native archive](native-installation.md#verify-and-install),
then run its executable:

```sh
/absolute/path/to/bundle/bin/decision-browser setup
```

The wizard asks for the installation scope, coding client and provider. To
install for all your projects and skip the scope question, append `--global`
to the setup command.

For the published 0.4.0 line, use the registry command below. Verify the
connected server version and available tools before using a workflow.

```sh
npm exec --yes --package=@haffa/decision-browser@0.4.0 -- decision-browser setup
```

With `--global`, the wizard starts with Codex or Claude Code (or both) and
the provider. Run `setup` without `--global` to choose the scope first.
That menu offers installation in one project (the default) or for all your
projects. Project installation asks for an existing directory.
Choose a hosted provider to use existing credentials
or enter a key through hidden input. Choose a local System One service for a
keyless local route, or keep the current provider settings. Setup displays the
selected scope, client and provider for review before writing files, then
reports progress and the installed paths in a readable summary.

Supply `--project /absolute/path/project` to select project installation and
skip the directory question. Use `--global` to select user installation and
skip the scope question. Use `setup codex`, `setup claude` or `setup both`
to skip the client question. The `--global` and `--project` flags are
mutually exclusive.
Running the executable without arguments, or `install` without a client, opens
the same wizard in a terminal. `install codex` remains available for unattended
registration. Installation and configuration commands accept `--json` for
machine output, which is also the default outside a terminal.

Provider settings are shared across projects. On supported Unix hosts, an
entered key is saved unencrypted in `~/.config/decision-browser/provider.json`
with private file permissions. An absolute `DECISION_BROWSER_CONFIG_FILE`
selects another profile. Existing environment or macOS Keychain credentials
can be used without entering a key. Read the [provider guide](providers.md)
for credential precedence.

Cancelling before confirmation leaves client registrations and the provider
profile untouched. Setup saves the selected provider only after the client
registrations have been verified. A provider-save failure therefore leaves
the installed runtime and client registrations available for retry.
Setup performs no model API call.
Restart the coding client after installation and review its trust and MCP
prompts. API access and a real browser task require their own verification.

### Install for all your projects

`--global` selects user-level MCP registration and a personal skill. It also
selects the same installation for subsequent updates, removal, diagnostics and
recovery.

Use these commands with the same executable when managing that installation.
Select `codex`, `claude` or `both` where a client is required.

| Task | Arguments |
| --- | --- |
| Register without prompts | `install both --global --json` |
| Update registered clients | `upgrade both --global` |
| Check prerequisites | `doctor --global --json` |
| Inspect installation state | `install-status --global --json` |
| Preview recovery | `recover-install --global` |
| Remove registered clients | `uninstall both --global` |

In 1.0.0, `doctor` and `install-status` identify the version and path of the
CLI you invoked, the selected installation scope and its root directory. For each
client they also report whether the registration matches the managed
installation. A matching registration reports its executable path, presence
and verifiable runtime version. If the registration is missing or changed,
`executable_path`, `executable_present` and `runtime_version` are `null` in JSON;
the terminal reports the executable as unavailable. Diagnostics do not expose
the changed registration's command or arguments. A terminal shows a readable
summary. Use `--json` for these fields in machine output.

New installations record the runtime version and executable SHA-256 in their
managed receipt. Diagnostics verify the executable's bytes against that receipt.
An older receipt can also report its version when the executable is identical
to the CLI being invoked. Otherwise its version is unavailable with a reason.
Diagnostics read the matching registered executable without starting it. The
report describes the executable that the client will launch when its
registration matches the managed receipt. Restart the coding client
after an upgrade to use that executable in a new MCP session.

Recovery previews the selected installation. Add `--apply` after inspecting a
recoverable result. Invoke Decision Browser through the extracted executable
or `npm exec` as usual. The `--global` flag controls MCP and skill
destinations.

With the default client configuration directories, Codex uses
`~/.codex/config.toml` for the MCP server and
`~/.agents/skills/decision-browser/SKILL.md` for the personal skill.
[Codex MCP configuration](https://developers.openai.com/codex/mcp) and
[Codex skill locations](https://developers.openai.com/codex/skills)

Claude Code uses the user-level `mcpServers` entry in `~/.claude.json` and
`~/.claude/skills/decision-browser/SKILL.md` for the personal skill.
[Claude Code MCP scopes](https://code.claude.com/docs/en/mcp)
and [Claude Code skill locations](https://code.claude.com/docs/en/skills)

With `CODEX_HOME` set to an absolute directory, the Codex MCP configuration is
`$CODEX_HOME/config.toml`. Its personal skill path is
`~/.agents/skills/decision-browser/SKILL.md`.

With `CLAUDE_CONFIG_DIR` unset, Claude Code uses the two default paths
above. Setting it to an absolute directory selects
`$CLAUDE_CONFIG_DIR/.claude.json` and
`$CLAUDE_CONFIG_DIR/skills/decision-browser/SKILL.md`. This also applies
when it is explicitly set to `$HOME/.claude`, which selects
`$HOME/.claude/.claude.json` for the MCP registration.

The installer keeps its managed runtime and recovery state under
`~/.decision-browser-install`. It reports the selected client destinations
after installation. Restart the selected client in any project to load its
user-level registration and skill.

## Install through npm

The combined npm package contains the macOS arm64 and Linux x64 executables and
checks the selected executable's SHA-256 before launch. Guided setup copies
the Rust executable into a persistent runtime and registers the chosen clients.
It installs the agent skill at the selected project or user location.

To update a registered project, close its coding client and run

```sh
npm exec --offline --yes --package=/absolute/path/haffa-decision-browser-1.0.0.tgz -- decision-browser upgrade codex --project /absolute/path/project
```

Use `--global` instead of `--project PATH` to update a user installation.
Choose `claude` or `both` for the corresponding client registrations.

## Register a project

Select an existing project directory to skip the scope and directory questions.
The setup wizard still asks for the provider; a named client skips the client
question.

```sh
/absolute/path/to/bundle/bin/decision-browser setup codex --project /absolute/path/project
```

For unattended registration, use `install` with an explicit client. Configure
the provider separately if needed.

```sh
/absolute/path/to/bundle/bin/decision-browser install codex --project /absolute/path/project
/absolute/path/to/bundle/bin/decision-browser configure openai
```

The native installer copies its executable into a persistent project runtime,
then writes managed client configuration and the skill. Restart the coding
client and review its project trust and MCP prompts.

The archive can install and run on a prepared machine without Python, uv,
Node.js or package downloads. Model-driven tasks still need network access and
credentials for their selected provider.

## Build from source

Source builds require Rust 1.100.0 or newer and Cargo. The first build may
download dependencies pinned by Cargo.lock.

```sh
cargo build --locked --release --bin decision-browser
./target/release/decision-browser setup
```

## Choose an admission mode

Version 1.0.0 uses `task_scope` for a new installation. To request a
scope form, supply `--admission standard_form` to `setup`, `install` or `upgrade`.

```sh
decision-browser setup codex --project /absolute/path/project --admission standard_form
decision-browser upgrade codex --project /absolute/path/project --admission standard_form
```

The installer saves an explicit admission-mode choice for each selected client.
Later installations and upgrades keep that choice when `--admission` is omitted.
Use `--admission task_scope` to select the mode without a form again. An older
managed registration with no recorded choice adopts `task_scope` on upgrade.
Change the mode through these commands so the managed registration and its
ownership record stay consistent.

For a direct stdio registration, use `args = ["serve"]` for the 1.0.0
default or `args = ["serve", "--admission", "standard_form"]` for scope forms.
An explicit startup argument or matching saved project policy selects its
configured mode. [Admission modes](task-scoped-admission.md)

## Configure a provider

For a user installation, replace `--project PATH` with `--global` in the
installation, diagnostic and recovery commands below.

In these commands, use the extracted executable's absolute path in place
of `decision-browser`, or add its `bin` directory to your executable search path.

```sh
decision-browser configure openai
decision-browser doctor --json --project /absolute/path/project
```

Choose `typesafe`, `gemini`, `openrouter`, `opencode` or `local` for another
preset. `configure PROVIDER` saves the selected preset in the private profile at
`~/.config/decision-browser/provider.json`. Supply credentials through the
selected route's environment or macOS Keychain settings before the client
starts the server. Read `doctor.provider` for actual prerequisites and use a
bounded browser task to test provider access. See [providers](providers.md).

## Update or remove

Use the reviewed replacement executable, and name the installed clients.

```sh
/absolute/path/new/bundle/bin/decision-browser upgrade both --project /absolute/path/project
/absolute/path/bundle/bin/decision-browser uninstall both --project /absolute/path/project
```

The installer verifies managed ownership and stops if client settings or a
managed skill have changed unexpectedly. Other settings are preserved. Runtime
versions may remain retained for active clients and recovery. Close clients
before changing their registrations.

When the Codex registration still matches its installation record, an upgrade
preserves custom tool allowlists, disabled tools and approval settings. The added `browser_run` entry inherits an existing
`start_task` approval setting or disabled status. A custom allowlist stays
unchanged, so it can leave `browser_run` unavailable after an upgrade. Check
the client's current tool discovery before use. If `start_task` remains
available, its polling workflow still applies. Updating an installation does
not grant access to tools excluded by your client configuration.

## Inspect an interrupted installation

```sh
decision-browser install-status --json --project /absolute/path/project
decision-browser recover-install --project /absolute/path/project
```

Read the recovery preview and follow its reported state. Eligible recovery is
explicit.

```sh
decision-browser recover-install --apply --project /absolute/path/project
```

Recovery checks the retained project state before changing owned files. An
active installer, edited registration, uncertain resource ownership or
inconsistent boot evidence keeps the project blocked. The [native recovery
procedure](native-installation.md) documents current preview and apply behavior.

## Existing Chrome

Use `existing_chrome` only when `capabilities` advertises it and a selected
Chrome debugging session is available. Chrome must already have remote debugging
enabled with the selected profile. Set `DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT`
in the MCP server environment to the absolute path of that profile's
`DevToolsActivePort` file. An explicit selection is required with `task_scope`,
which admits ordinary actions without Decision Browser forms. The path and
loopback endpoint are checked before attachment.

Managed Codex registrations forward this variable from the Codex process. An
absolute path supplied during a managed setup or upgrade is saved in that
registration.

The task creates and owns an acknowledged tab in that session. Existing account
cookies are shared. The task's exact-origin scope can prevent cross-origin
navigation, form submissions and externally hosted resources. The server closes
its task tab after execution and leaves existing tabs open. The task tab opens
in the background and keeps the active tab selected.
[Headed Chrome verification](verification.md#headed-chrome-acceptance)

## Historical distributions

For a managed installation from 0.1.3 or earlier, close the coding client and
run the new native executable's `upgrade` command for the installed clients.
The installer checks the previous ownership record before replacing its managed
registration. Resolve a reported configuration conflict or retained recovery
barrier before trying the upgrade again. Custom launch commands need to point
to the native executable. Select the admission mode using the
[current configuration](#choose-an-admission-mode).

Versions 0.1.4 and 0.1.5 introduced the Rust cutover. Version 0.2.0 assigns that
incompatible installation and runtime change a minor-version boundary.
The 0.1.3 Python distributions and their original procedures remain available
in [the v0.1.3 source](https://github.com/HaffASE/decision-browser/tree/v0.1.3).
