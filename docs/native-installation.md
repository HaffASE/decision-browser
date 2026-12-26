# Build and install native Decision Browser

Use a reviewed archive matching your operating system and CPU. The native
archive contains a Rust executable, license notices, a manifest and SHA-256
checksums. The 1.0.2 archives target macOS arm64 and Linux x64. Chrome is a
separate prerequisite. [Download version 1.0.2](https://github.com/HaffASE/decision-browser/releases/tag/v1.0.2) and
[verify the archive](#verify-and-install). See the
[upgrade notes](https://github.com/HaffASE/decision-browser/blob/main/docs/release-1.0.0.md) for existing installations.

## Build a candidate

A source build requires Rust 1.100.0 or newer, Cargo, `tar`, `file`, and either
`sha256sum` or `shasum`. The first build may download the dependencies pinned in
Cargo.lock. A reviewed executable can also be supplied with `--binary`.
Run the following from the repository root with a fresh output directory.

```sh
sh scripts/build-native-release.sh --output /absolute/path/new-native-candidate
```

The default builder uses the root Cargo manifest and builds the
`decision-browser` binary for the Rust host target. `--manifest-path`,
`--target` and `--version` select explicit build inputs. An explicit binary
must already have been built for the supplied target. For host executables,
the builder also checks that `--version` matches the executable version.

```sh
sh scripts/build-native-release.sh \
  --binary /absolute/path/reviewed/decision-browser \
  --target aarch64-apple-darwin --version 1.0.2 \
  --output /absolute/path/new-native-candidate
```

## Verify and install

Obtain the archive and its outer `SHA256SUMS` through a trusted maintainer.
Check the outer archive before extraction, then check the enclosed executable.
For macOS, use `shasum -a 256 -c SHA256SUMS`; systems providing GNU coreutils can
use `sha256sum -c SHA256SUMS`.

```sh
cd /absolute/path/new-native-candidate
shasum -a 256 -c SHA256SUMS
tar -xzf decision-browser-VERSION-TARGET.tar.gz
cd decision-browser-VERSION-TARGET
shasum -a 256 -c SHA256SUMS
./bin/decision-browser --help
./bin/decision-browser setup
```

Guided setup lets you choose one project or all your projects, the coding
client and the provider. Use `--project /absolute/path/project` to select a
project directly.
`./bin/decision-browser setup --global` goes straight to the client and
provider choices. The global installation stores its runtime under
`~/.decision-browser-install` and registers the selected clients at user scope.

Choose `claude` or `both` when the corresponding clients are installed. Use
`serve` for direct stdio MCP registration. Version 1.0.2 defaults to
`task_scope`, which starts ordinary tasks without a Decision Browser form.
To request a scope form, add `--admission standard_form` to `serve`, `setup`, `install` or
`upgrade`. Managed installations retain an explicitly selected mode across
later installations and upgrades. [Admission configuration](https://github.com/HaffASE/decision-browser/blob/main/docs/installation.md#choose-an-admission-mode)

The native installer copies its executable to a persistent runtime before writing
managed client configuration. `doctor` reports local installation state.
For unattended registration, use `install codex` with `--project PATH` or
`--global`. See [guided setup](https://github.com/HaffASE/decision-browser/blob/main/docs/installation.md#guided-setup) for provider
credentials, review and cancellation. Consult the CLI's help for configuration
and recovery commands.

## Recover an interrupted installation

`decision-browser install-status --project /absolute/path/project --json`
inspects the installation and retained barrier without changing either.
`recover-install` uses the same preview unless `--apply` is supplied. Use
`--global` instead of `--project PATH` for a user installation.

For a native interrupted configuration transaction, `recover-install --apply`
restores exact journalled files after checking every target for user edits.
The journal remains available when a target changed or recovery is uncertain.

For a legacy stage-cleanup barrier, recovery first checks the stopped attempt,
retained files, client registrations, filesystem and running processes.
`recover-install --apply` records an authenticated host and boot witness. After
a reboot on the same machine, preview reports `recovery_ready` if the evidence
still matches. A second `recover-install --apply` repeats those checks, archives
the residual record, and clears the original lease inode. Retained runtimes
stay available for inspection. An active installer, referenced runtime, changed
evidence, additional lock or incomplete process inspection preserves the block.

Boot evidence is supported on macOS and host Linux. Linux namespaces and shared
or unrecognized filesystems require an explicit blocked result. Recovery never
reboots the machine automatically. Automated tests use synthetic boot identities
and temporary projects.

The archive can be copied, extracted, and started on a prepared machine without
Python, uv, Node.js, or package downloads. Keep Chrome and the coding client
installed before running a browser task. The live provider still needs network
access and credentials when the task makes an API request.

## Browser and platform prerequisites

The release verification matrix runs native Chrome and installer tests on
macOS arm64 and Linux x64. Live provider measurements were recorded on macOS
arm64. Set `DECISION_BROWSER_CHROME` to the browser executable when
it is outside the discovery paths. For example, Chrome for Testing uses an
executable beneath its `.app/Contents/MacOS` directory. Browser discovery
requires an executable file. Isolated runs start a fresh profile with Chrome's
sandbox. Existing Chrome tasks use the [selected debugging session](https://github.com/HaffASE/decision-browser/blob/main/docs/installation.md#existing-chrome).

Linux needs a compatible Chrome/Chromium build, its system libraries and a
working Chrome sandbox. The builder also recognizes macOS x64, Linux arm64
and Windows x64/arm64 target identifiers for preparing additional candidates.
Those targets need their own native installation and browser verification
before support is published. Shell build commands require a POSIX build
environment, including when packaging a Windows executable.

The macOS live routes load supported named credentials from Keychain. Other
platforms require the production provider configuration supported by the native
CLI. `capabilities` and `doctor` report prerequisites before a task starts.

## Optional npm candidate

Pass `--npm` to assemble a private local npm package with the same executable.
This additional build step requires Node.js 20+ and npm. Its launcher verifies
the included executable against the manifest and forwards the CLI arguments
without shell interpolation. The package declares no npm dependencies or
lifecycle install hooks.

```sh
sh scripts/build-native-release.sh --npm --output /absolute/path/new-candidate
npm exec --offline --yes \
  --package=/absolute/path/new-candidate/haffa-decision-browser-VERSION.tgz \
  -- decision-browser --help
```

Verify the package's outer SHA-256 as well. The local package is specific to its
manifest platform and architecture. The native archive remains available for
direct execution.

## Native release metadata check

The candidate builder runs the Rust `check-native-release` command before
packaging. It checks the native Cargo package version against Cargo.lock and
requires the package and root license to declare MIT. Use `--tag vVERSION`
when preparing a release. That mode also requires exactly one matching dated
CHANGELOG heading with a valid calendar date.

```sh
cargo run --locked --bin check-native-release -- --tag v1.0.2
sh scripts/build-native-release.sh --tag v1.0.2 --output /absolute/path/new-release
```
