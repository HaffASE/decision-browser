# Providers

Choose the route with `decision-browser configure PROVIDER`, or set its explicit
environment configuration in the MCP registration. Provider settings are
operator configuration. The six MCP tools accept browser task arguments.

| Provider | Preset endpoint | Preset model | Key variable |
| --- | --- | --- | --- |
| `openai` / `luna` | `https://api.openai.com/v1/decisions` | `gpt-6-luna` | `OPENAI_API_KEY` |
| `typesafe` / `jev` | `https://api.typesafe.ai/v1/systemone` | `jev-latest` | `TYPESAFE_API_KEY` |
| `openrouter` | `https://openrouter.ai/api/alpha/decisions` | `typesafe/jev-1.13` | `OPENROUTER_API_KEY` |
| `opencode` | `https://opencode.ai/inference/systemone/v1/systemone` | `jev-1.13` | `OPENCODE_API_KEY` |
| `gemini` | `https://opencode.ai/inference/systemone/v1/systemone` | `gemini-decision-1` | `OPENCODE_API_KEY` |
| `local` / `nimble` | `http://127.0.0.1:8000/v1/systemone` | `nimble-latest` | Optional |

A preset identifies the configured route and request contract. Model access,
quota and billing depend on the provider account. OpenCode Console and an
OpenCode Go subscription have separate entitlements. Gemini Decision uses the
configured OpenCode Console credential.

## Credentials

The current source's `decision-browser setup` wizard combines project
registration with provider selection. For a hosted provider, it offers existing
credentials or hidden API-key input. The entered key is saved unencrypted in
the shared private profile, normally in your user configuration directory, with private file permissions
on supported Unix hosts. You can also keep the current provider settings.
The local System One route can be used without a key. Setup saves the selected
profile after verifying the project registrations and performs no model API
call. See [guided setup](installation.md#guided-setup-from-the-current-source).

`configure openai` selects the OpenAI preset. Use `typesafe`, `gemini`,
`openrouter`, `opencode` or `local` for the other presets. On supported Unix
hosts, the command saves that selection in a private profile outside projects
at `~/.config/decision-browser/provider.json`. An existing same-route credential
can remain in that profile. Changing presets clears the previous route's key,
endpoint, model and choice limit. Supply a new credential through the selected
environment variable or macOS Keychain service. Project uninstall preserves
the profile.
Use an absolute `DECISION_BROWSER_CONFIG_FILE` to select another profile.

Explicit provider or endpoint selection prevents credentials from an unrelated
saved route from being reused. An explicit environment key takes precedence
according to its selected route. A malformed profile stops configuration with a
fixed diagnostic. Inspect `capabilities` for provider prerequisites and avoid
printing credentials.

The macOS native route can read a matching named Keychain item. The supported
services are `TYPESAFE_API_KEY`, `OPENAI_API_KEY`, `OPENROUTER_API_KEY` and
`codex-opencode-console`. `capabilities` checks matching item metadata, and a
live request reads the selected credential when needed.

Provider selection output confirms the saved preset. Inspect
`doctor.provider.provider_ready` or `capabilities.provider_ready` to check the
selected route's credential prerequisites.

## Direct stdio launch

Export the chosen key before starting the server.

```sh
DECISION_BROWSER_PROVIDER=typesafe /absolute/path/decision-browser serve
DECISION_BROWSER_PROVIDER=gemini /absolute/path/decision-browser serve
DECISION_BROWSER_PROVIDER=local /absolute/path/decision-browser serve
```

[Codex examples](../examples/codex.providers.toml) contain disabled registration
blocks with credential variable names and absolute executable placeholders.
Set the selected block's path and enable that block in the project configuration.

## Endpoint and model configuration

Advanced environment settings include `DECISION_BROWSER_ENDPOINT`,
`DECISION_BROWSER_MODEL` and `DECISION_BROWSER_MAX_CHOICES`. Use the selected
provider's actual supported endpoint and model. Remote endpoints require HTTPS,
and local System One endpoints are restricted to loopback. Credentials remain
bound to the selected configuration. Unsupported or invalid settings produce a
configuration error before a browser task can use them.

The OpenAI Decision preset pins its endpoint, model and choice limit. Other
routes accept validated custom settings. A custom origin requires an explicitly
bound `DECISION_BROWSER_API_KEY`; preset-named credentials remain bound to their
preset origin.

System One services implement finite choice questions. A chat-completions
endpoint alone does not supply that contract. For a local service, start the
server separately and ensure its endpoint and choice limits match the model.

```sh
export DECISION_BROWSER_PROVIDER=local
export DECISION_BROWSER_ENDPOINT=http://127.0.0.1:11434/v1/systemone
export DECISION_BROWSER_MODEL=nimble:latest
export DECISION_BROWSER_MAX_CHOICES=26
```

## Field text and visual results

Provide known field values in `TaskRequest.values`. OpenAI Decision advertises
native field text generation. Alternative decision routes use an independent
helper configured with `DECISION_BROWSER_TEXT_ENDPOINT`,
`DECISION_BROWSER_TEXT_MODEL` and, for a remote helper,
`DECISION_BROWSER_TEXT_API_KEY`. Its requests consume the same task time, call
and byte budgets. Read `capabilities.text_generation` before an unbound-field task.

`visual` and `visual_diagnostic` describe their own capability and result.
Geometry can be retained locally while pixel capture is unsafe. An incomplete
visual result provides insufficient evidence of visual correctness.

## Validation

`doctor` and `capabilities` report prerequisites without a paid request. Test
provider access with the bounded native counter acceptance, then the full
[verification matrix](verification.md). Preserve the response model, usage,
elapsed time and all failed attempts when reporting results.
