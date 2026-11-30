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
quota and billing depend on the provider account.

## Gemini Decision 1

Choose the API provider before getting a key. The same model ID can be served
by different APIs with different billing and credentials:

| API provider | Where to get the key | Decision Browser support |
| --- | --- | --- |
| OpenCode Console | [OpenCode Console](https://opencode.ai/console). Sign in to the pay-as-you-go workspace and copy its API key. | Built-in `gemini` preset with `OPENCODE_API_KEY`; Console endpoint and billing. |
| OpenCode Go | [OpenCode Console](https://opencode.ai/console). Use a key eligible for your [Go subscription](https://opencode.ai/docs/console/go/#decision-models). | Go serves `gemini-decision-1` at `https://opencode.ai/inference/go/systemone/v1/systemone`. The built-in `gemini` preset does not select that endpoint by default. |
| Google Gemini Developer API | [Google AI Studio API keys](https://aistudio.google.com/apikey). Create a Gemini API key for your project. | Google's [Gemini Decisions API](https://codelabs.developers.google.com/getting-started-with-gemini-decisions-api) is a separate integration. A Google key is not accepted by the OpenCode-backed `gemini` preset. |

For the built-in Console route, select `decision-browser configure gemini` and
supply the OpenCode Console key using one of the credential sources below.
Do not enter a Google key for this preset. Google AI Pro/Ultra quotas for the
Gemini app or Google Antigravity are not documented as quotas for direct
Decisions API calls. Google publishes a [separate API no-cost tier and paid
pricing](https://blog.google/innovation-and-ai/technology/developers-tools/gemini-decisions-api/)
for the model.

### Use an existing OpenCode Go subscription

In the Decision Browser MCP server environment, set:

```sh
DECISION_BROWSER_PROVIDER=gemini
DECISION_BROWSER_ENDPOINT=https://opencode.ai/inference/go/systemone/v1/systemone
```

Pass your Go-enabled key to that same server as `OPENCODE_API_KEY` through your
credential configuration; do not commit it. Leave `DECISION_BROWSER_MODEL`
unset to keep the preset's `gemini-decision-1`. Restart the MCP server after
changing its environment. The Go endpoint is a different path on the same
HTTPS origin, so the preset's named key works with this override. No adapter
change is required; without the override the preset still uses Console.

Before attempting inference, check the key against the [Go usage API](https://opencode.ai/docs/console/go/#usage-api):

```sh
curl -sS -w '\nHTTP %{http_code}\n' \
  -H "Authorization: Bearer ${OPENCODE_API_KEY:?Set OPENCODE_API_KEY first}" \
  https://opencode.ai/inference/go/v1/usage
```

A `200` returns Go usage windows; `401` means the key is invalid and `403`
means it is not covered by Go. This does not invoke the model or verify a
Decision request. `doctor` and `capabilities` check local prerequisites only.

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
