# llm-harnesses

Standalone, cross-platform Rust launchers, installers, and config adapters for local-first coding harnesses — decoupled from any specific gateway, model family, or host hardware.

Use your own gateway or inference server on **Linux, macOS, and Windows**. Choose a harness that matches the [APIs your endpoint serves](#gateway-compatibility).

## Supported Harnesses

Each crate in [`harnesses/`](harnesses/) builds into its own **standalone native binary** — install only the harness(es) you want, or all of them:

| Harness Crate | Binary(s) | Upstream Source (`<harness> update`) | Upstream Runtime |
|---|---|---|---|
| [`harnesses/openclaude`](harnesses/openclaude) | `openclaude` | Official Anthropic Claude Code binary | None *(Node >=22 only for `--acp`)* |
| [`harnesses/opencodex`](harnesses/opencodex) | `opencodex` | Official OpenAI Codex GitHub release | None *(Node >=22 only for `--acp`)* |
| [`harnesses/opencode`](harnesses/opencode) | `opencode`, `opencode2` | Official `@opencode/cli` **v2** native binary | **None** *(direct tarball download)* |
| [`harnesses/omp`](harnesses/omp) | `omp` | Official `can1357/oh-my-pi` GitHub binary | None |
| [`harnesses/qwencode`](harnesses/qwencode) | `qwencode`, `qwen` | Official `@qwen-code/qwen-code` (npm) | Node.js + npm |
| [`harnesses/pi`](harnesses/pi) | `pi` | Official `@earendil-works/pi-coding-agent` (npm) | Node.js + npm |
| [`harnesses/dsh`](harnesses/dsh) | `dsh`, `dsh-web` | Official `@deepseek-ai/dsh` (npm) | Node.js + npm |
| [`harnesses/vibe`](harnesses/vibe) | `vibe`, `vibe-acp` | Official `mistral-vibe` (PyPI) | `uv` |
| [`harnesses/hermes`](harnesses/hermes) | `hermes` | Official `NousResearch/hermes-agent` (GitHub) | `uv` + `git` |
| [`cli`](cli) | `llm-harnesses` | Optional umbrella CLI for all 9 harnesses | None |

All 9 harnesses run **unmodified upstream releases** (no forks to maintain). Every `<harness> update` verifies checksums/integrity, validates against a built-in loopback HTTP fixture, and atomically activates the new release while retaining the previous version for instant `<harness> rollback`.

## Updating the wrappers

```sh
llm-harnesses self-update --check
llm-harnesses self-update
llm-harnesses self-update --version 0.3.0
llm-harnesses self-rollback
```

Each standalone wrapper also accepts these commands. `self-update` checks GitHub's latest stable release and updates recognized wrapper binaries beside the running executable, including installed aliases and a matching OpenCode mirror. It skips symlinks and unrelated programs. Downloads resume in `.llm-harnesses-updates` beside the executable. The updater checks GitHub's asset size and SHA-256, archive membership and wrapper versions before replacement. Keep this directory for rollback. Close running wrappers on Windows before updating. Use `llm-harnesses update all` to upgrade the underlying agents separately.

An interactive CLI prints a short notice on stderr once per newer stable release, after a command or just before handing off an interactive session. The check runs at most once per day per cache, fails silently offline and skips redirected streams, CI, machine output and ACP. Set `LLM_HARNESSES_NO_UPDATE_CHECK=1` to disable it. Explicit checks always contact GitHub.

**Upgrading from pre-0.3 versions** — Download the matching `llm-harnesses-<target>` archive and `SHA256SUMS` from [GitHub Releases](https://github.com/evanq123/llm-harnesses/releases/latest). Compare its SHA-256 with the entry in the checksum file. Extract to a temporary directory, back up your existing umbrella binary, then place the new one alongside your wrappers and run `llm-harnesses self-update`. For a single standalone installation, bootstrap the matching standalone binary instead. Supported builds cover Linux (glibc) and macOS on x86-64 and ARM64, and Windows on x86-64.

## Installing a Single Harness

Install just the harness you want via Cargo (or download a single prebuilt binary from GitHub Releases):

```bash
# Install ONLY openclaude:
cargo install --git https://github.com/evanq123/llm-harnesses openclaude-harness

# Install ONLY opencodex:
cargo install --git https://github.com/evanq123/llm-harnesses opencodex-harness

# Install ONLY opencode (v2):
cargo install --git https://github.com/evanq123/llm-harnesses opencode-harness

# Or build & install everything from a local checkout:
make install-bins CLIENT=openclaude   # or CLIENT=all
```

Then install/update the upstream coding tool itself:

```bash
openclaude install    # downloads, SHA-256 checks, fixture-validates, activates
openclaude update     # updates to latest upstream release safely
openclaude rollback   # restores previous working release immediately
```

## Gateway compatibility

Set `base_url` to the OpenAI-compatible API prefix, usually ending in `/v1`. The harnesses use `GET /v1/models` for discovery unless a matching catalog is available. Generation requires the corresponding route below.

| Harness | Gateway API for generation |
|---|---|
| OpenClaude | Anthropic Messages (`/v1/messages`) |
| OpenCodex | OpenAI Responses (`/v1/responses`) |
| OpenCode, Qwen Code, Pi, OMP, DSH, Hermes, Vibe | OpenAI Chat Completions (`/v1/chat/completions`) |

For a shared gateway, OpenClaude derives its root by removing the final `/v1`. For a separate Messages prefix, set `anthropic_base_url` on the endpoint to the trusted root before `/v1/messages`. Both URLs use the same endpoint credential.

A Chat Completions-only server needs gateway-side translation for OpenClaude and current OpenCodex. The wrappers pass through legacy `wire_api = "chat"` for older clients. [Current Codex](https://developers.openai.com/codex/config-reference/) accepts only `responses`. No specific gateway distribution or local translation service is required.

```bash
# Examples for servers exposing the relevant APIs
openclaude --base-url http://127.0.0.1:11434/v1
opencodex  --base-url http://127.0.0.1:8080/v1
opencode   --base-url http://127.0.0.1:8000/v1 --model my-local-model

# Named endpoint profile or environment variables:
LLM_GATEWAY_URL=http://127.0.0.1:4000/v1 openclaude
openclaude --endpoint ollama --pick-model
```

Create a starter config with:

```bash
openclaude config init   # or: llm-harnesses config init
```

See [`examples/config.example.toml`](examples/config.example.toml) for named endpoints, keyless/env/file auth, model capability overrides (glob patterns), and opt-in cloud providers.

### Private certificate authorities

In isolated mode put these public certificate files beside `$LLM_HARNESS_HOME/config/config.toml`. Native installs use the platform config directory. Keep signing keys separate. Use an absolute home so GUI and terminal launches resolve the same files.

| File | Trust behavior | Consumers |
| --- | --- | --- |
| `local-ca.pem` | Adds private CA certificates to Node’s built-in roots | Node ACP, npm and Node agents via `NODE_EXTRA_CA_CERTS` |
| `ca-bundle.pem` | Complete PEM bundle including trusted public **and** private roots | Rust API discovery and downloads, Python and uv via `SSL_CERT_FILE`, Requests via `REQUESTS_CA_BUNDLE`, Hermes Git clone via `GIT_SSL_CAINFO`, OpenCodex via `CODEX_CA_CERTIFICATE` |

By default Rust uses native roots on macOS and Windows and bundled public roots on Linux. With a full bundle configured it verifies against that bundle. Each explicit variable takes precedence over its corresponding file. Invalid bundles produce an error during HTTPS setup. Discovery can still return cached models if a refresh fails.

With both files populated you can remove the three launcher exports `NODE_EXTRA_CA_CERTS`, `SSL_CERT_FILE`, and `REQUESTS_CA_BUNDLE` for these wrappers. First check an uncached gateway request, public downloads and a turn from each client. Keep the bundle current when public or private roots change. See the [disposable smoke checks](docs/portable-home.md#smoke-checks).

## Home Directories (Native Defaults + Isolated OpenClaude & OpenCodex)

Each harness uses its standard home directory so your existing configs, extensions, and sessions work seamlessly — **except `openclaude` and `opencodex`**, which use dedicated directories so they never conflict with official `~/.claude` or `~/.codex` installations:

| Harness | Default Home / Config Path | Notes |
|---|---|---|
| `openclaude` | `~/.openclaude` | Dedicated `CLAUDE_CONFIG_DIR` (never touches `~/.claude`) |
| `opencodex` | `~/.opencodex` | Dedicated `CODEX_HOME` (never touches `~/.codex`) |
| `opencode` / `opencode2` | `~/.config/opencode` | Native OpenCode 2 config (`$XDG_CONFIG_HOME/opencode`) |
| `pi` | `~/.pi/agent` | Native Pi dir (respects `$PI_CODING_AGENT_DIR`) |
| `omp` | `~/.omp/agent` | Native Oh My Pi dir (separate from `~/.pi/agent`) |
| `qwencode` / `qwen` | `~/.qwen` | Native Qwen Code dir (`QWEN_HOME`) |
| `dsh` / `dsh-web` | `~/.dsh` | Native DeepSeek Harness dir (`DSH_HOME`) |
| `hermes` | `~/.hermes` | Native Hermes dir (`HERMES_HOME`) |
| `vibe` / `vibe-acp` | `~/.vibe` | Native Mistral Vibe dir (`VIBE_HOME`) |

Versioned upstream binaries live under the platform data dir (`~/.local/share/llm-harnesses/installations/<harness>` on Linux, `~/Library/Application Support/llm-harnesses/installations/<harness>` on macOS, `%LOCALAPPDATA%\llm-harnesses\installations\<harness>` on Windows). Set `LLM_HARNESS_HOME=/path` at any time if you want fully portable, self-contained homes for all harnesses.

For a portable macOS install, keep `LLM_HARNESS_HOME` at `$HOME/Library/Application Support/llm-harnesses/isolated` across releases. See [manual migration, rollback and disposable verification](docs/portable-home.md).

### Node for Finder and terminal launches

A GUI launcher can omit versioned NVM directories from PATH. Each Node-backed invocation checks the installed package's `engines.node` range (Node 22+ for the OpenClaude and OpenCodex adapters). Installations check registry metadata before npm runs. The wrapper tries compatible absolute PATH entries in order, then on macOS the standard Apple silicon and Intel Homebrew bin directories, then installed versions under `~/.nvm/versions/node` newest first. Setting `NVM_DIR` selects another NVM root and checks it before Homebrew. No shell startup files run. The chosen bin directory leads the child PATH, including for cached ACP launchers.

For an explicit choice set `LLM_HARNESS_NODE` to a stable path ending in `node` (`node.exe` on Windows) and optionally `LLM_HARNESS_NPM` to npm. An invalid override stops that operation. npm is needed for installation, with the matching sibling preferred by default. Native commands, `list` and model discovery work without Node. If startup reports an incompatible engine range, install a Node version satisfying that range or clear a stale override.

## Opt-In Cloud Providers (Local-Only by Default)

By default (`[cloud] mode = "none"`), all harnesses strip cloud vendor API keys and disable built-in cloud catalogs so only your configured local endpoint is reachable. **Vendor telemetry (`OTEL_*`, analytics, auto-updaters) is always disabled**, even when cloud providers are opted in.

Opt in globally, per harness, or per session:

```toml
# Global default stays local-only:
[cloud]
mode = "none"

# Opt in specific providers for OpenCode 2 and Hermes:
[harnesses.opencode.cloud]
mode = "allowlist"
providers = ["anthropic", "openrouter"]

[harnesses.hermes.cloud]
mode = "allowlist"
providers = ["openai", "gemini"]

# Or allow all native cloud providers for Pi:
[harnesses.pi.cloud]
mode = "all"
```

Or per invocation:

```bash
opencode --allow-cloud anthropic,openrouter
pi --allow-cloud all
```

## Per-Harness Details & Differences from Upstream

All 9 harnesses launch **unmodified upstream releases** (zero source forks, zero binary patches). Each wrapper adds endpoint wiring, telemetry opt-outs, safe checksum/fixture-gated updates, and a few harness-specific integrations where upstream tools need help with local models:

- **`openclaude` (Claude Code)**
  - Uses dedicated `~/.openclaude` (`CLAUDE_CONFIG_DIR`) so it never touches official `~/.claude`.
  - Routes Anthropic `/v1/messages` to your configured endpoint (`ANTHROPIC_BASE_URL` = `anthropic_base_url` or `base_url` without `/v1`).
  - **Embedded router plugin (`--plugin-dir`):** Materializes and loads a lightweight native Claude Code plugin (`router/hooks/register.js`) that adds:
    - `/router` slash command (`/router`, `/router refresh`, `/router <MODEL> [EFFORT]`, `/router effort <EFFORT>`) calling `openclaude catalog --refresh` directly.
    - Subagent alias remapping (`haiku` / `sonnet` / `opus` → your active local model) so subagent calls don't fail on non-Anthropic gateways.
    - A live status line showing active model, reasoning effort, context window usage (`%`), generation tok/s, prefill tok/s, and total input/output tokens.
  - Populates Claude Code's native `modelPicker` (`settings.json`) with discovered models and configurable `behavesAs` profiles (via `[[model_overrides]] claude_profile = "..."`).
  - Configurable endpoint compatibility flags (`[endpoints.<name>.compat]`): `prompt_caching`, `tool_search`, `auto_mode_server`, and `disable_client_timeouts`.
  - Optional `--acp` mode installs `@agentclientprotocol/claude-agent-acp` (`openclaude acp-install`) with small JS patches to disable extra title-generation calls, report true local context windows and effort tiers, and preserve streamed-block tracking across split consolidated `assistant` frames (preventing duplicate assistant text in ACP chat UIs such as Orca when messages include tool calls).

- **`opencodex` (OpenAI Codex CLI)**
  - Uses dedicated `~/.opencodex` (`CODEX_HOME`) so it never touches official `~/.codex`.
  - Downloads official prebuilt GitHub release tarballs/zips across Linux, macOS, and Windows (no Rust compilation required).
  - Edits `config.toml` in place (preserving comments and user tables) to configure `[model_providers.llm]` with Responses by default, generates `models.json`, and disables analytics, feedback, OTel, and plugin marketplace sync.
  - **Embedded native Rust stdio MCP router (`opencodex mcp-router`):** Automatically registered under `[mcp_servers.opencodex_model_router]` exposing `list_models`, `refresh_models`, and `select_model` directly over stdio (no Python or external plugin marketplace).
  - Optional `--acp` mode installs `@agentclientprotocol/codex-acp` (`opencodex acp-install`) with a 1-line patch disabling extra title-generation calls.

- **`opencode` / `opencode2` (OpenCode 2 — `@opencode/cli` v2.x)**
  - Targets **OpenCode 2** exclusively (no legacy v1 support) and downloads the platform's native prebuilt tarball straight from the npm registry with SRI SHA-512 verification — **no Node.js or `npm` required**.
  - **Embedded v2 provider plugin (`router-v2/index.mjs`):** Uses OpenCode 2's native `context.provider.transform` API to register your local endpoint (`llm`) and filter out built-in cloud providers unless opted in via `CloudPolicy`.
  - Preserves your existing `~/.config/opencode/opencode.json` while disabling share/auto-update telemetry and enabling auto-compaction.

- **`pi` (`@earendil-works/pi-coding-agent`)**
  - Uses native `~/.pi/agent` (`PI_CODING_AGENT_DIR`), configures the `llm-local` OpenAI-compatible provider in `models.json`, and sets `PI_OFFLINE=1` when local-only.
  - **Bundled Pi permission-system starter config (enabled by default, opt-out via config):** Auto-syncs `pi-permission-system/config.json` into `~/.pi/agent/extensions/` without overwriting user edits. Set `[harnesses.pi] sync_extensions = false` to disable auto-sync, or run `pi sync-extensions` manually. The wrapper no longer installs `approve-for-me`. Existing copies can still load until you disable or remove them from your Pi extensions directory.

- **`omp` (`can1357/oh-my-pi`)**
  - Cross-platform native release binary (`linux`, `darwin`, `windows`; `x64`/`arm64`) with SHA-256 and executable-header verification.
  - Pure native `models.yml` + `config.yml` in `~/.omp/agent` (separate from `~/.pi/agent`); passes `--offline` when local-only and unlocks cloud roles when `CloudPolicy` opts in.

- **`qwencode` / `qwen` (`@qwen-code/qwen-code`)**
  - Pure native `~/.qwen/settings.json` provider/capability generation with configurable zero-timeout support (`disable_client_timeouts`) for slow/cold-starting local models and standard OpenAI effort mapping.

- **`dsh` / `dsh-web` (`@deepseek-ai/dsh`)**
  - Uses DSH's native `cordis.patch.yml` configuration layer inside `~/.dsh` via delimited managed blocks (preserving any external hooks). Disables DeepSeek telemetry, session-log uploads, and registry probes; gates DeepSeek cloud routes on `CloudPolicy`.
  - Bare `dsh` retains DSH's native CLI behavior; `dsh-web` launches the local Web UI (`dsh web`).

- **`hermes` (`NousResearch/hermes-agent`)**
  - Installs via `uv sync --frozen` (respecting upstream's lockfile Python version automatically) and writes pure native `~/.hermes/config.yaml` (`custom:llm` local provider + opt-in cloud providers via `CloudPolicy`).

- **`vibe` / `vibe-acp` (`mistral-vibe`)**
  - Installs cross-platform via `uv tool install` with zero source patches, shipping both `vibe` and `vibe-acp`.
  - Edits `~/.vibe/config.toml` in place so user settings (`enable_mcp`, approval modes, custom keys) are preserved, while wiring local models, setting `utility_models = active` in local-only mode (so titles/suggestions use your local model instead of Mistral cloud), and enforcing `VIBE_DISABLE_EXTERNAL_MONITORING=1`.

## Gateway Integration

### Discovery & Auth

- **Model discovery:** Harnesses query standard `GET /v1/models` and optionally enrich metadata from `/v1/model/info` (falling back to `/model/info`) and `/props`. Set `compat.exclude_models` in an endpoint profile to hide model IDs using case-insensitive `*` and `?` patterns. This applies to live and cached results and published catalogs. Removing a pattern restores cached entries without a refresh. If an endpoint doesn't advertise context windows, modalities, or reasoning tiers, fallbacks from `[defaults]` and optional glob rules in `[[model_overrides]]` apply cleanly (see [`examples/config.example.toml`](examples/config.example.toml)).
- **Authentication (`auth.mode`):**
  - `auto` *(default)*: checks `LLM_GATEWAY_API_KEY` / `LLM_API_KEY` → `LLM_GATEWAY_KEY_FILE` → `~/.config/llm-harnesses/gateway-key` → falls back to keyless mode for local servers like Ollama or llama.cpp.
  - `none` (keyless), `env` (`var = "..."`), or `file` (`path = "..."`, owner-only `0600` on Unix).
- **Environment overrides:**
  - `LLM_ENDPOINT` — select a named `[endpoints.<name>]` profile from `config.toml`
  - `LLM_GATEWAY_URL` / `LLM_BASE_URL` — override the active endpoint base URL
  - `LLM_GATEWAY_API_KEY` / `LLM_API_KEY` / `LLM_GATEWAY_KEY_FILE` — override bearer authentication
  - `LLM_CATALOG_FILE` / `ORCA_MODEL_CATALOG_FILE` — optional pre-published `catalog.json` fast-path cache (see schema below)

### Optional `catalog.json` Format

You **do not need** a `catalog.json` file — by default every harness discovers models directly over HTTP via `GET /v1/models`.

However, standard OpenAI `/v1/models` payloads rarely include context windows, output caps, multimodal capabilities, or model-specific reasoning options. If you run a gateway or script that aggregates multiple inference backends (or want instant offline model discovery without hitting `/v1/models` on every picker open), you can publish a `catalog.json` file and point `catalog_file` (in `config.toml`) or `LLM_CATALOG_FILE` / `ORCA_MODEL_CATALOG_FILE` at it.

> **URL scoping:** A `catalog.json` file is only used when its `gateway_url` matches the active endpoint's `base_url`. If you point a harness at a different `--base-url` or `--endpoint`, the mismatched catalog file is automatically ignored and live `/v1/models` discovery runs instead.

Example `catalog.json`:

```json
{
  "updated_at": 1766640000.0,
  "gateway_url": "http://127.0.0.1:4000/v1",
  "gateway_status": "ready",
  "models": [
    {
      "id": "qwen3-coder-32b",
      "name": "Qwen3 Coder 32B",
      "available": true,
      "kind": "generation",
      "context_window": 262144,
      "max_output_tokens": 32768,
      "input_modalities": ["text", "image"],
      "reasoning": {
        "default": "high",
        "options": {
          "none": {
            "description": "Disable thinking",
            "chat_template_kwargs": { "enable_thinking": false }
          },
          "low": {
            "description": "Brief thinking",
            "chat_template_kwargs": { "enable_thinking": true, "reasoning_effort": "low" }
          },
          "high": {
            "description": "Full thinking",
            "chat_template_kwargs": { "enable_thinking": true, "reasoning_effort": "high" }
          }
        }
      },
      "sampling_defaults": {
        "temperature": 0.6,
        "top_p": 0.95
      },
      "auto_compact_threshold": 220000,
      "claude_profile": "claude-opus-4-7"
    },
    {
      "id": "nomic-embed-text",
      "name": "Nomic Embed",
      "available": true,
      "kind": "embedding",
      "context_window": 8192
    }
  ]
}
```

Field reference:
- `id` *(required)*: exact model ID sent in API requests.
- `name`, `available` *(default `true`)*, `kind` (`"generation"` | `"embedding"` | `"rerank"`, default `"generation"` — coding harnesses automatically filter to available `"generation"` models).
- `context_window` *(default `131072`)*, `max_output_tokens` *(default `16384`)*, `input_modalities` *(default `["text"]`)*.
- `reasoning` *(optional)*: `{ "default": "<tier>", "options": { "<tier>": { "description": "...", "chat_template_kwargs": { ... } } } }`. Omit for non-reasoning models or standard OpenAI `reasoning_effort` passthrough.
- `sampling_defaults`, `auto_compact_threshold`, `claude_profile` *(all optional)*: per-model hints (can also be supplied locally via `[[model_overrides]]` in `config.toml`).

## Orca IDE Integration (Forked Orca Only)

> **Important:** Native Orca Chat integration and external harness model discovery (`openclaude`, `opencodex`, `--orca-models-json`, `ORCA_MODEL_CATALOG_FILE`, `OPENCLAUDE_PLUGINS`) **do not work with official upstream Orca (`stablyai/orca`)**. They require our forked Orca build: **[`evanq123/orca`](https://github.com/evanq123/orca)** (`llm-workspace-fork` branch).
>
> All 9 harnesses still work completely standalone in any terminal without Orca.

### How `evanq123/orca` Integrates with `llm-harnesses`

1. **Place harness binaries on `PATH`** (e.g. `~/.local/bin/`, plus `~/.opencode/bin/opencode` for OpenCode 2; `make install-bins` handles both). For Qwen and DeepSeek alongside system CLIs, give the wrappers dedicated names and set **Chat executable** in [Orca Settings → Agents](https://github.com/evanq123/orca/blob/llm-workspace-fork/LOCAL_BUILD.md#separate-qwen-and-deepseek-chat-from-terminal-commands). Leave the terminal Command unchanged.
2. **Install the optional ACP adapters** if you use Orca native Chat with OpenClaude or OpenCodex:
   ```bash
   openclaude acp-install   # installs @agentclientprotocol/claude-agent-acp (requires Node >= 22)
   opencodex acp-install    # installs @agentclientprotocol/codex-acp (requires Node >= 22)
   ```
   Mistral Vibe ships its own `vibe-acp` binary automatically when you run `vibe install`.
3. **External harness contracts implemented by these binaries:**
   - **Model picker discovery:** `openclaude`, `opencodex`, `opencode`, `qwencode`, `pi`, `omp`, `dsh`, `hermes`, `vibe`, and `vibe-acp` implement `--orca-models-json` (emitting `{"selected", "models"}` in each client's native wire-ID format). Orca can also use the native `omp models --json` command.
   - **Native Chat (ACP):** `openclaude --acp`, `opencodex --acp`, and `vibe-acp` speak Agent Client Protocol JSON-RPC over stdio directly to Orca Chat.
   - **Environment hooks recognized by `evanq123/orca`:**
     - `ORCA_MODEL_CATALOG_FILE` — optional gateway catalog JSON shared with Orca's model picker
     - `OPENCLAUDE_HOME` (default `~/.openclaude`), `OPENCODEX_HOME` (default `~/.opencodex`), `VIBE_HOME` (default `~/.vibe`)
     - `OPENCLAUDE_PLUGINS` — set to `<DATA_DIR>/assets/openclaude/router` (e.g. `~/.local/share/llm-harnesses/assets/openclaude/router`) so OpenClaude Chat sessions load the embedded router plugin

## Development & Tests

```bash
make test     # cargo test --workspace
make clippy   # cargo clippy --workspace --all-targets
make build    # cargo build --release --workspace
```
