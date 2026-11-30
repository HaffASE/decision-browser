# Installation

Version 0.2 starts the native Rust compatibility line. Choose a macOS arm64 or
Linux x64 archive from the
[v0.3.0 release](https://github.com/HaffASE/decision-browser/releases/tag/v0.3.0).
The npm commands below install the same version.

Install a reviewed native archive matching the operating system and CPU. Chrome
or Chromium and the coding client are separate prerequisites. The archive
contains a Rust executable, license notices, manifest and SHA-256 checksums.
See [native build and archive verification](native-installation.md).

## Guided setup from the current source

The current source adds a terminal wizard. Build it locally or use a reviewed
local package built from this source.

```sh
cargo build --locked --release --bin decision-browser
./target/release/decision-browser setup
```

The wizard asks for an existing project directory, Codex or Claude Code (or
both), and the provider. Choose a hosted provider to use existing credentials
or enter a key through hidden input. Choose a local System One service for a
keyless local route, or keep the current provider settings. Setup displays the
selected project, client and provider for review before writing files, then
reports progress and the installed paths in a readable summary.

Supply `--project /absolute/path/project` to skip the directory question, and
`setup codex`, `setup claude` or `setup both` to skip the client question.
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

Cancelling before confirmation leaves the project and provider profile
untouched. Setup saves the selected provider only after the project
registrations have been verified. A provider-save failure therefore leaves
the installed project available for retry. Setup performs no model API call.
Restart the coding client after installation and review its trust and MCP
prompts. API access and a real browser task require their own verification.

The published 0.3.0 commands below use that release's separate registration
and provider-selection steps.

## Install through npm

Install Node.js 20 or newer and Chrome or Chromium, then run from your project.

```sh
npm exec --yes --package=@haffa/decision-browser@0.3.0 -- decision-browser setup codex
npm exec --yes --package=@haffa/decision-browser@0.3.0 -- decision-browser configure openai
```

Choose `claude` or `both` for the client. The public package contains both
supported native executables and checks the selected executable's SHA-256
before launch. `setup` copies the Rust executable into the persistent project
runtime and registers the client. Restart the client and review its trust and
MCP prompts. Supply provider credentials using the [provider guide](providers.md).

To update a registered project, close its coding client and run the new package.

```sh
npm exec --yes --package=@haffa/decision-browser@0.3.0 -- decision-browser upgrade codex
```

## Register a project

For the published 0.3.0 archive, check its outer hash, then check the enclosed
`SHA256SUMS`. Run its executable with the selected project.

```sh
/absolute/path/to/bundle/bin/decision-browser setup codex --project /absolute/path/project
```

Choose `claude` or `both` for the client. Bare `setup` asks for the client in a
terminal. `setup codex` and `install codex` register that client directly.
Configure the provider in a separate command after installation.
The native installer copies its executable into a persistent project runtime,
then writes managed client configuration and the skill. Restart the coding
client and review its project trust and MCP prompts.

The archive can install and run on a prepared machine without Python, uv,
Node.js or package downloads. Model-driven tasks still need network access and
credentials for their selected provider. Source builds require Rust and Cargo.

```sh
cargo build --locked --release --bin decision-browser
./target/release/decision-browser install both --project /absolute/path/project
```

## Configure a provider

In the commands below, use the extracted executable's absolute path in place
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
its task tab after execution and leaves existing tabs open. Version 0.3.0 opens
the task tab in the background and keeps the active tab selected.
[Headed Chrome verification](verification.md#headed-chrome-acceptance)

## Historical distributions

For a managed installation from 0.1.3 or earlier, close the coding client and
run the new native executable's `upgrade` command for the installed clients.
The installer checks the previous ownership record before replacing its managed
registration. Resolve a reported configuration conflict or retained recovery
barrier before trying the upgrade again. Custom launch commands need to point
to the native executable with `args = ["serve", "--admission", "standard_form"]`.

Versions 0.1.4 and 0.1.5 introduced the Rust cutover. Version 0.2.0 assigns that
incompatible installation and runtime change a minor-version boundary.
The 0.1.3 Python distributions and their original procedures remain available
in [the v0.1.3 source](https://github.com/HaffASE/decision-browser/tree/v0.1.3).
