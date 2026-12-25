# llm-harnesses

Standalone, cross-platform Rust launchers, installers, and config adapters for local-first coding harnesses — decoupled from any specific gateway, model family, or host hardware.

Works out of the box on **Linux, macOS, and Windows** (`x86_64` and `arm64`) against **any** OpenAI-compatible or Anthropic-compatible endpoint (Ollama, llama.cpp, vLLM, SGLang, LM Studio, LiteLLM, Bifrost, OpenRouter, or custom gateways).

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

## Using Any Gateway & Any Model

Point any harness at any local or remote server via CLI flags, env vars, or `config.toml`:

```bash
# Keyless local Ollama or llama.cpp server:
openclaude --base-url http://127.0.0.1:11434/v1
opencodex  --base-url http://127.0.0.1:8080/v1 --wire-api chat
opencode   --base-url http://127.0.0.1:8000/v1 --model my-local-model

# Named endpoint profile or environment variables:
LLM_GATEWAY_URL=http://127.0.0.1:4000/v1 LLM_GATEWAY_API_KEY=... openclaude
openclaude --endpoint ollama --pick-model
```

Create a starter config with:

```bash
openclaude config init   # or: llm-harnesses config init
```

See [`examples/config.example.toml`](examples/config.example.toml) for named endpoints, keyless/env/file auth, model capability overrides (glob patterns), and opt-in cloud providers.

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
| `hermes` | `~/.hermes` | Native Hermes dir (with nested isolated `CODEX_HOME`) |
| `vibe` / `vibe-acp` | `~/.vibe` | Native Mistral Vibe dir (`VIBE_HOME`) |

Versioned upstream binaries live under the platform data dir (`~/.local/share/llm-harnesses/installations/<harness>` on Linux, `~/Library/Application Support/llm-harnesses/installations/<harness>` on macOS, `%LOCALAPPDATA%\llm-harnesses\installations\<harness>` on Windows). Set `LLM_HARNESS_HOME=/path` at any time if you want fully portable, self-contained homes for all harnesses.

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

## Orca & Gateway Integration

All harnesses implement Orca's generic external harness contract (`--orca-models-json`, `--acp`, and `vibe-acp`) and honor `LLM_GATEWAY_URL`, `LLM_CATALOG_FILE` / `ORCA_MODEL_CATALOG_FILE` (URL-scoped so stale catalogs from another gateway are never reused), and `LLM_GATEWAY_KEY_FILE`.

## Development & Tests

```bash
make test     # cargo test --workspace
make clippy   # cargo clippy --workspace --all-targets
make build    # cargo build --release --workspace
```
