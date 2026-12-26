//! Endpoint profiles, model capability overrides, and workspace configuration.

use std::collections::BTreeMap;
use std::fs;

use serde::{Deserialize, Serialize};

use crate::cloud::{CloudConfig, CloudPolicy};
use crate::paths::HarnessPaths;
use crate::reasoning::ReasoningProfile;
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WireApi {
    #[default]
    Responses,
    Chat,
}

impl WireApi {
    pub fn as_codex_str(self) -> &'static str {
        match self {
            WireApi::Responses => "responses",
            WireApi::Chat => "chat",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "responses" => Ok(WireApi::Responses),
            "chat" | "chat-completions" | "completions" => Ok(WireApi::Chat),
            other => Err(Error::msg(format!(
                "Unsupported wire_api '{other}'. Expected 'chat' or 'responses'"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReasoningTransport {
    #[default]
    Auto,
    OpenaiEffort,
    ChatTemplateKwargs,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum AuthConfig {
    /// Automatic: env var -> configured key file -> keyless local server.
    #[default]
    Auto,
    /// Explicitly keyless endpoint (e.g. local Ollama / llama.cpp / vLLM).
    None,
    /// Read bearer token from an environment variable.
    Env { var: String },
    /// Read bearer token from an owner-only (0600 on Unix) file.
    File { path: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointCompat {
    /// Optional model ID globs for endpoints that omit model type metadata.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_models: Vec<String>,
    #[serde(default)]
    pub prompt_caching: bool,
    #[serde(default)]
    pub tool_search: bool,
    #[serde(default)]
    pub auto_mode_server: bool,
    #[serde(default)]
    pub developer_role: bool,
    #[serde(default)]
    pub reasoning_transport: ReasoningTransport,
}

impl Default for EndpointCompat {
    fn default() -> Self {
        Self {
            exclude_models: Vec::new(),
            prompt_caching: false,
            tool_search: false,
            auto_mode_server: false,
            developer_role: false,
            reasoning_transport: ReasoningTransport::Auto,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointConfig {
    #[serde(default = "default_endpoint_name")]
    pub name: String,
    #[serde(default = "default_base_url")]
    pub base_url: String,
    #[serde(default)]
    pub anthropic_base_url: Option<String>,
    #[serde(default)]
    pub wire_api: WireApi,
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub catalog_file: Option<String>,
    #[serde(default = "default_discovery_timeout")]
    pub discovery_timeout_secs: u64,
    #[serde(default = "default_generation_timeout")]
    pub generation_timeout_secs: u64,
    #[serde(default = "default_true")]
    pub disable_client_timeouts: bool,
    #[serde(default)]
    pub compat: EndpointCompat,
}

fn default_endpoint_name() -> String {
    "local".to_string()
}

fn default_base_url() -> String {
    "http://127.0.0.1:4000/v1".to_string()
}

fn default_discovery_timeout() -> u64 {
    5
}

fn default_generation_timeout() -> u64 {
    10800
}

fn default_true() -> bool {
    true
}

impl Default for EndpointConfig {
    fn default() -> Self {
        Self {
            name: default_endpoint_name(),
            base_url: default_base_url(),
            anthropic_base_url: None,
            wire_api: WireApi::Responses,
            auth: AuthConfig::Auto,
            catalog_file: None,
            discovery_timeout_secs: default_discovery_timeout(),
            generation_timeout_secs: default_generation_timeout(),
            disable_client_timeouts: true,
            compat: EndpointCompat::default(),
        }
    }
}

impl EndpointConfig {
    pub fn normalized_base_url(&self) -> String {
        self.base_url.trim().trim_end_matches('/').to_string()
    }

    pub fn effective_anthropic_base_url(&self) -> String {
        if let Some(ref custom) = self.anthropic_base_url {
            let trimmed = custom.trim().trim_end_matches('/');
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        let base = self.normalized_base_url();
        base.strip_suffix("/v1").unwrap_or(&base).to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelDefaults {
    #[serde(default = "default_context_window")]
    pub context_window: u64,
    #[serde(default = "default_max_output_tokens")]
    pub max_output_tokens: u64,
    #[serde(default = "default_known_max_output_tokens")]
    pub known_max_output_tokens: u64,
}

fn default_context_window() -> u64 {
    131_072
}

fn default_max_output_tokens() -> u64 {
    16_384
}

fn default_known_max_output_tokens() -> u64 {
    65_536
}

impl Default for ModelDefaults {
    fn default() -> Self {
        Self {
            context_window: default_context_window(),
            max_output_tokens: default_max_output_tokens(),
            known_max_output_tokens: default_known_max_output_tokens(),
        }
    }
}

/// Optional user-defined per-model capability rule (glob pattern matching).
/// Replaces hardcoded model/hardware checks in code.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelOverrideRule {
    pub pattern: String,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub max_output_tokens: Option<u64>,
    #[serde(default)]
    pub input_modalities: Option<Vec<String>>,
    #[serde(default)]
    pub claude_profile: Option<String>,
    #[serde(default)]
    pub auto_compact_threshold: Option<u64>,
    #[serde(default)]
    pub reasoning: Option<ReasoningProfile>,
    #[serde(default)]
    pub sampling_defaults: Option<BTreeMap<String, f64>>,
}

impl ModelOverrideRule {
    pub fn matches(&self, model_id: &str) -> bool {
        glob_match(&self.pattern, model_id)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HarnessOverrideConfig {
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub cloud: Option<CloudConfig>,
    #[serde(default)]
    pub python_version: Option<String>,
    #[serde(default)]
    pub node_bin: Option<String>,
    /// Whether to auto-sync bundled harness starter configs (e.g. Pi's permission config). Defaults to `true`.
    #[serde(default)]
    pub sync_extensions: Option<bool>,
    #[serde(default)]
    pub extra_env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceConfig {
    #[serde(default = "default_endpoint_name")]
    pub default_endpoint: String,
    #[serde(default)]
    pub endpoints: BTreeMap<String, EndpointConfig>,
    #[serde(default)]
    pub defaults: ModelDefaults,
    #[serde(default)]
    pub cloud: CloudConfig,
    #[serde(default)]
    pub harnesses: BTreeMap<String, HarnessOverrideConfig>,
    #[serde(default)]
    pub model_overrides: Vec<ModelOverrideRule>,
}

impl Default for WorkspaceConfig {
    fn default() -> Self {
        let mut endpoints = BTreeMap::new();
        endpoints.insert("local".to_string(), EndpointConfig::default());
        Self {
            default_endpoint: "local".to_string(),
            endpoints,
            defaults: ModelDefaults::default(),
            cloud: CloudConfig::default(),
            harnesses: BTreeMap::new(),
            model_overrides: Vec::new(),
        }
    }
}

/// Legacy `config/gateway.local.json` reader for seamless migration.
#[derive(Debug, Deserialize)]
struct LegacyGatewayJson {
    gateway_url: Option<String>,
    catalog_file: Option<String>,
    client_key_file: Option<String>,
    discovery_timeout: Option<u64>,
    generation_timeout_seconds: Option<u64>,
}

impl WorkspaceConfig {
    pub fn load(paths: &HarnessPaths) -> Result<Self> {
        let mut cfg = if paths.config_file().is_file() {
            let text = fs::read_to_string(paths.config_file())?;
            toml::from_str::<WorkspaceConfig>(&text)?
        } else {
            let mut default_cfg = Self::default();
            // Seamless backward compatibility with legacy gateway.local.json if present.
            if let Some(ref legacy_root) = paths.legacy_root {
                let legacy_file = legacy_root.join("config/gateway.local.json");
                if legacy_file.is_file()
                    && let Ok(text) = fs::read_to_string(&legacy_file)
                        && let Ok(legacy) = serde_json::from_str::<LegacyGatewayJson>(&text) {
                            let ep = default_cfg
                                .endpoints
                                .entry("local".to_string())
                                .or_default();
                            if let Some(url) = legacy.gateway_url {
                                ep.base_url = url;
                            }
                            if let Some(cat) = legacy.catalog_file.filter(|s| !s.trim().is_empty()) {
                                ep.catalog_file = Some(cat);
                            }
                            if let Some(key) = legacy.client_key_file.filter(|s| !s.trim().is_empty()) {
                                ep.auth = AuthConfig::File { path: key };
                            }
                            if let Some(t) = legacy.discovery_timeout {
                                ep.discovery_timeout_secs = t;
                            }
                            if let Some(t) = legacy.generation_timeout_seconds {
                                ep.generation_timeout_secs = t;
                            }
                        }
            }
            default_cfg
        };

        if paths.model_overrides_file().is_file() {
            #[derive(Deserialize)]
            struct OverridesFile {
                #[serde(default)]
                model_overrides: Vec<ModelOverrideRule>,
            }
            let text = fs::read_to_string(paths.model_overrides_file())?;
            let extra: OverridesFile = toml::from_str(&text)?;
            cfg.model_overrides.extend(extra.model_overrides);
        }

        if cfg.endpoints.is_empty() {
            cfg.endpoints
                .insert("local".to_string(), EndpointConfig::default());
        }
        for (name, ep) in &mut cfg.endpoints {
            if ep.name.is_empty() || ep.name == "local" {
                ep.name = name.clone();
            }
        }
        Ok(cfg)
    }

    pub fn resolve_endpoint(
        &self,
        harness: &str,
        cli_endpoint: Option<&str>,
        cli_base_url: Option<&str>,
        cli_api_key_env: Option<&str>,
        cli_wire_api: Option<WireApi>,
    ) -> Result<EndpointConfig> {
        let env_endpoint = std::env::var("LLM_ENDPOINT")
            .ok()
            .filter(|v| !v.trim().is_empty());
        let harness_endpoint = self
            .harnesses
            .get(harness)
            .and_then(|h| h.endpoint.as_deref());

        let selected_name = cli_endpoint
            .or(env_endpoint.as_deref())
            .or(harness_endpoint)
            .unwrap_or(&self.default_endpoint);

        let mut ep = if let Some(found) = self.endpoints.get(selected_name) {
            found.clone()
        } else if cli_endpoint.is_some() || env_endpoint.is_some() {
            return Err(Error::msg(format!(
                "Unknown endpoint profile '{selected_name}'. Available: {}",
                self.endpoints
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        } else {
            EndpointConfig::default()
        };

        let mut explicit_url_override = false;
        if let Some(url) = cli_base_url.filter(|u| !u.trim().is_empty()) {
            ep.base_url = validate_url(url)?;
            ep.catalog_file = None;
            explicit_url_override = true;
        } else if let Ok(url) = std::env::var("LLM_GATEWAY_URL")
            .or_else(|_| std::env::var("LLM_BASE_URL"))
        {
            let trimmed = url.trim();
            if !trimmed.is_empty() {
                let validated = validate_url(trimmed)?;
                if validated != ep.normalized_base_url() {
                    ep.base_url = validated;
                    explicit_url_override = true;
                }
            }
        }

        if let Some(var) = cli_api_key_env.filter(|v| !v.trim().is_empty()) {
            ep.auth = AuthConfig::Env {
                var: var.trim().to_string(),
            };
        } else if let Ok(key_file) = std::env::var("LLM_GATEWAY_KEY_FILE") {
            let trimmed = key_file.trim();
            if !trimmed.is_empty() {
                ep.auth = AuthConfig::File {
                    path: trimmed.to_string(),
                };
            }
        }

        if let Some(wire) = cli_wire_api {
            ep.wire_api = wire;
        }

        if !explicit_url_override
            && let Ok(cat) = std::env::var("LLM_CATALOG_FILE")
                .or_else(|_| std::env::var("ORCA_MODEL_CATALOG_FILE"))
            {
                let trimmed = cat.trim();
                if !trimmed.is_empty() {
                    ep.catalog_file = Some(trimmed.to_string());
                }
            }

        ep.base_url = validate_url(&ep.base_url)?;
        Ok(ep)
    }

    pub fn resolve_cloud_policy(&self, harness: &str, cli_allow: &[String]) -> CloudPolicy {
        let per_harness = self.harnesses.get(harness).and_then(|h| h.cloud.as_ref());
        CloudPolicy::resolve(&self.cloud, per_harness, cli_allow)
    }

    pub fn sample_toml() -> &'static str {
        r#"# llm-harnesses configuration
# Default behavior: local-only endpoints, telemetry disabled, all cloud providers off.

default_endpoint = "local"

[defaults]
context_window = 131072
max_output_tokens = 16384
known_max_output_tokens = 65536

[endpoints.local]
base_url = "http://127.0.0.1:4000/v1"
wire_api = "responses"  # current Codex requires Responses
# If the gateway serves Messages under a separate prefix, set its root here:
# anthropic_base_url = "http://127.0.0.1:4000/anthropic"
# compat.exclude_models = ["*embed*", "*rerank*"]  # optional model ID globs
# auth = { mode = "auto" }  # auto checks LLM_GATEWAY_API_KEY, key file, then keyless
# auth = { mode = "none" }
# auth = { mode = "env", var = "LLM_GATEWAY_API_KEY" }
# auth = { mode = "file", path = "~/.config/llm-harnesses/gateway-key" }

[endpoints.ollama]
base_url = "http://127.0.0.1:11434/v1"
auth = { mode = "none" }

[endpoints.llamacpp]
base_url = "http://127.0.0.1:8080/v1"
auth = { mode = "none" }

# Cloud providers are OFF by default everywhere.
# Opt in globally or per harness below:
[cloud]
mode = "none"          # "none" | "allowlist" | "all"
providers = []         # e.g. ["openai", "anthropic", "gemini", "openrouter"]

# Example per-harness cloud opt-in:
# [harnesses.opencode.cloud]
# mode = "allowlist"
# providers = ["anthropic", "openrouter"]
#
# [harnesses.hermes.cloud]
# mode = "allowlist"
# providers = ["openai", "gemini"]
#
# [harnesses.pi.cloud]
# mode = "all"

# Optional model capability overrides (glob pattern matching):
# [[model_overrides]]
# pattern = "*qwen3*"
# context_window = 262144
# max_output_tokens = 32768
"#
    }
}

pub fn validate_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let Some(rest) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
    else {
        return Err(Error::msg(
            "Endpoint URL must use http:// or https:// without credentials, query, or fragment",
        ));
    };
    if rest.is_empty()
        || rest.contains('?')
        || rest.contains('#')
        || rest.split('/').next().unwrap_or("").contains('@')
    {
        return Err(Error::msg(
            "Endpoint URL must not contain credentials, query string, or fragment",
        ));
    }
    Ok(trimmed.to_string())
}

/// Simple case-insensitive glob matcher supporting `*` and `?`.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let t: Vec<char> = text.to_ascii_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_idx, mut match_idx) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(s) = star_idx {
            pi = s + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}
