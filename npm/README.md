# Decision Browser native npm launcher

The public `@haffa/decision-browser` package contains the Rust executables for
macOS arm64 and Linux x64. The launcher selects the matching executable and
checks its SHA-256 before running it. Node.js 20 or newer is required.

Install Chrome or Chromium separately, then run the published 0.3.0 package
from your project.

```sh
npm exec --yes --package=@haffa/decision-browser@0.3.0 -- decision-browser setup codex
npm exec --yes --package=@haffa/decision-browser@0.3.0 -- decision-browser configure openai
```

Choose `claude` or `both` for the other client registrations. `setup` copies the
native executable into the project's persistent runtime and writes managed MCP
settings. Restart the coding client, review its trust and MCP prompts, and
supply credentials through the [provider guide](https://github.com/HaffASE/decision-browser/blob/main/docs/providers.md).

The source candidate defaults to `task_scope`, so ordinary tasks start without
a Decision Browser form. Published 0.3.0 packages default to `standard_form`.
When testing a package built from this candidate, add `--admission standard_form`
to `setup`, `install` or `upgrade` to request scope confirmation. The installer
keeps an explicitly selected mode across later installations and upgrades.

The package has no lifecycle hooks or npm dependencies. Installation and launch
use the bundled executable and local files. Set `DECISION_BROWSER_CHROME` to the
browser executable when automatic discovery is insufficient.

For direct native installation, choose a published archive from [GitHub Releases](https://github.com/HaffASE/decision-browser/releases).
Source builds and release packaging use the [release procedure](https://github.com/HaffASE/decision-browser/blob/main/docs/releasing.md).

Maintainers can test a reviewed local tarball in a fresh directory.

```sh
npm exec --offline --yes --package=/absolute/path/haffa-decision-browser-VERSION.tgz -- decision-browser --version
```

A local package built from the current source can guide client and provider
setup for all your projects in a terminal.

```sh
npm exec --offline --yes --package=/absolute/path/haffa-decision-browser-VERSION.tgz -- decision-browser setup --global
```

The wizard starts with the coding client and provider, then offers existing
credentials or hidden key input for hosted providers. Review the choices
before installation. A saved key belongs to the shared
private provider profile, normally in your user configuration directory.
Setup reports its progress and ends with a readable summary. Omit
`--global` to choose the scope interactively. The default scope is one
project and asks for a directory. Supply a client or `--project` to skip
the corresponding question. For unattended user registration and machine
output, use `install codex --global --json`.

For a package built from the current source, `--global` is available with
`setup`, `install`, `upgrade`, `uninstall`, `doctor`, `install-status`
and `recover-install`. It selects user-level MCP settings and personal
skills for all your projects. Choose either `--global` or `--project PATH`.
Continue launching the CLI with `npm exec` or the extracted executable.
See [user installation locations](https://github.com/HaffASE/decision-browser/blob/main/docs/installation.md#install-for-all-your-projects).

The checked-in package template stays private. The release builder creates the
public package after verifying both platform candidates.
