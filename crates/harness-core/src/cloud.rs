//! Opt-in cloud provider policy (local-only by default across all harnesses).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::paths::HarnessPaths;
use crate::platform::check_secret_permissions;
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloudMode {
    /// Local/configured endpoints only; all cloud provider keys and catalogs stripped.
    #[default]
    None,
    /// Only explicitly listed cloud providers are enabled alongside local endpoints.
    Allowlist,
    /// All native cloud providers and their API key env vars are allowed (telemetry still stripped).
    All,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CloudCredential {
    #[serde(default)]
    pub key_file: Option<String>,
    #[serde(default)]
    pub env_var: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CloudConfig {
    #[serde(default)]
    pub mode: CloudMode,
    #[serde(default)]
    pub providers: Vec<String>,
    #[serde(default)]
    pub credentials: BTreeMap<String, CloudCredential>,
}

#[derive(Debug, Clone, Copy)]
pub struct CloudProviderSpec {
    pub id: &'static str,
    pub aliases: &'static [&'static str],
    pub env_prefixes: &'static [&'static str],
    pub exact_env_vars: &'static [&'static str],
    pub primary_key_env: &'static str,
    pub opencode_ids: &'static [&'static str],
    pub hermes_ids: &'static [&'static str],
    pub pi_ids: &'static [&'static str],
}

pub const CLOUD_PROVIDERS: &[CloudProviderSpec] = &[
    CloudProviderSpec {
        id: "openai",
        aliases: &["openai-api"],
        env_prefixes: &["OPENAI_"],
        exact_env_vars: &[],
        primary_key_env: "OPENAI_API_KEY",
        opencode_ids: &["openai"],
        hermes_ids: &["openai-api"],
        pi_ids: &["openai"],
    },
    CloudProviderSpec {
        id: "openai-codex",
        aliases: &["codex", "chatgpt", "chatgpt-codex"],
        env_prefixes: &["CODEX_"],
        exact_env_vars: &["CHATGPT_BASE_URL"],
        primary_key_env: "OPENAI_API_KEY",
        opencode_ids: &["openai-codex", "chatgpt"],
        hermes_ids: &["openai-codex"],
        pi_ids: &["openai-codex"],
    },
    CloudProviderSpec {
        id: "anthropic",
        aliases: &["claude"],
        env_prefixes: &["ANTHROPIC_"],
        exact_env_vars: &[],
        primary_key_env: "ANTHROPIC_API_KEY",
        opencode_ids: &["anthropic"],
        hermes_ids: &["anthropic"],
        pi_ids: &["anthropic"],
    },
    CloudProviderSpec {
        id: "gemini",
        aliases: &["google", "google-gemini", "google-ai-studio"],
        env_prefixes: &["GEMINI_", "GOOGLE_", "GCLOUD_"],
        exact_env_vars: &[],
        primary_key_env: "GEMINI_API_KEY",
        opencode_ids: &["google", "gemini", "google-vertex"],
        hermes_ids: &["gemini"],
        pi_ids: &["google", "gemini"],
    },
    CloudProviderSpec {
        id: "xai",
        aliases: &["grok", "x-ai"],
        env_prefixes: &["XAI_"],
        exact_env_vars: &[],
        primary_key_env: "XAI_API_KEY",
        opencode_ids: &["xai"],
        hermes_ids: &["xai"],
        pi_ids: &["xai"],
    },
    CloudProviderSpec {
        id: "xai-oauth",
        aliases: &["grok-oauth", "x-ai-oauth", "xai-grok-oauth"],
        env_prefixes: &["XAI_"],
        exact_env_vars: &[],
        primary_key_env: "XAI_API_KEY",
        opencode_ids: &["xai"],
        hermes_ids: &["xai-oauth"],
        pi_ids: &["xai"],
    },
    CloudProviderSpec {
        id: "openrouter",
        aliases: &[],
        env_prefixes: &["OPENROUTER_"],
        exact_env_vars: &[],
        primary_key_env: "OPENROUTER_API_KEY",
        opencode_ids: &["openrouter"],
        hermes_ids: &["openrouter"],
        pi_ids: &["openrouter"],
    },
    CloudProviderSpec {
        id: "mistral",
        aliases: &[],
        env_prefixes: &["MISTRAL_"],
        exact_env_vars: &[],
        primary_key_env: "MISTRAL_API_KEY",
        opencode_ids: &["mistral"],
        hermes_ids: &["mistral"],
        pi_ids: &["mistral"],
    },
    CloudProviderSpec {
        id: "deepseek",
        aliases: &[],
        env_prefixes: &["DEEPSEEK_"],
        exact_env_vars: &[],
        primary_key_env: "DEEPSEEK_API_KEY",
        opencode_ids: &["deepseek"],
        hermes_ids: &["deepseek"],
        pi_ids: &["deepseek"],
    },
    CloudProviderSpec {
        id: "huggingface",
        aliases: &["hf"],
        env_prefixes: &["HF_", "HUGGINGFACE_"],
        exact_env_vars: &["HF_TOKEN"],
        primary_key_env: "HF_TOKEN",
        opencode_ids: &["huggingface"],
        hermes_ids: &["huggingface"],
        pi_ids: &["huggingface"],
    },
    CloudProviderSpec {
        id: "groq",
        aliases: &[],
        env_prefixes: &["GROQ_"],
        exact_env_vars: &[],
        primary_key_env: "GROQ_API_KEY",
        opencode_ids: &["groq"],
        hermes_ids: &["groq"],
        pi_ids: &["groq"],
    },
    CloudProviderSpec {
        id: "together",
        aliases: &[],
        env_prefixes: &["TOGETHER_"],
        exact_env_vars: &[],
        primary_key_env: "TOGETHER_API_KEY",
        opencode_ids: &["togetherai", "together"],
        hermes_ids: &["together"],
        pi_ids: &["together"],
    },
    CloudProviderSpec {
        id: "fireworks",
        aliases: &[],
        env_prefixes: &["FIREWORKS_"],
        exact_env_vars: &[],
        primary_key_env: "FIREWORKS_API_KEY",
        opencode_ids: &["fireworks"],
        hermes_ids: &["fireworks"],
        pi_ids: &["fireworks"],
    },
    CloudProviderSpec {
        id: "cerebras",
        aliases: &[],
        env_prefixes: &["CEREBRAS_"],
        exact_env_vars: &[],
        primary_key_env: "CEREBRAS_API_KEY",
        opencode_ids: &["cerebras"],
        hermes_ids: &["cerebras"],
        pi_ids: &["cerebras"],
    },
    CloudProviderSpec {
        id: "aws",
        aliases: &["bedrock", "amazon-bedrock"],
        env_prefixes: &["AWS_"],
        exact_env_vars: &[],
        primary_key_env: "AWS_ACCESS_KEY_ID",
        opencode_ids: &["amazon-bedrock", "bedrock"],
        hermes_ids: &["bedrock"],
        pi_ids: &["amazon-bedrock"],
    },
    CloudProviderSpec {
        id: "azure",
        aliases: &["azure-openai"],
        env_prefixes: &["AZURE_"],
        exact_env_vars: &[],
        primary_key_env: "AZURE_OPENAI_API_KEY",
        opencode_ids: &["azure"],
        hermes_ids: &["azure"],
        pi_ids: &["azure-openai"],
    },
    CloudProviderSpec {
        id: "copilot",
        aliases: &["github-copilot", "github"],
        env_prefixes: &["COPILOT_"],
        exact_env_vars: &["COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"],
        primary_key_env: "GITHUB_TOKEN",
        opencode_ids: &["github-copilot"],
        hermes_ids: &["copilot"],
        pi_ids: &["github-copilot"],
    },
    CloudProviderSpec {
        id: "dashscope",
        aliases: &["qwen", "alibaba"],
        env_prefixes: &["DASHSCOPE_", "ALIBABA_", "QWEN_TOKEN_PLAN_"],
        exact_env_vars: &[],
        primary_key_env: "DASHSCOPE_API_KEY",
        opencode_ids: &["dashscope", "alibaba"],
        hermes_ids: &["dashscope"],
        pi_ids: &["dashscope"],
    },
    CloudProviderSpec {
        id: "nvidia",
        aliases: &["nim"],
        env_prefixes: &["NVIDIA_"],
        exact_env_vars: &[],
        primary_key_env: "NVIDIA_API_KEY",
        opencode_ids: &["nvidia"],
        hermes_ids: &["nvidia"],
        pi_ids: &["nvidia"],
    },
    CloudProviderSpec {
        id: "ollama-cloud",
        aliases: &["ollama"],
        env_prefixes: &["OLLAMA_"],
        exact_env_vars: &[],
        primary_key_env: "OLLAMA_API_KEY",
        opencode_ids: &["ollama"],
        hermes_ids: &["ollama"],
        pi_ids: &["ollama"],
    },
    CloudProviderSpec {
        id: "zai",
        aliases: &["glm", "zhipu", "z-ai"],
        env_prefixes: &["ZAI_", "Z_AI_", "GLM_"],
        exact_env_vars: &[],
        primary_key_env: "ZAI_API_KEY",
        opencode_ids: &["zai", "zhipu"],
        hermes_ids: &["zai"],
        pi_ids: &["zai"],
    },
    CloudProviderSpec {
        id: "moonshot",
        aliases: &["kimi"],
        env_prefixes: &["MOONSHOT_", "KIMI_"],
        exact_env_vars: &[],
        primary_key_env: "MOONSHOT_API_KEY",
        opencode_ids: &["moonshot", "kimi"],
        hermes_ids: &["moonshot"],
        pi_ids: &["moonshot"],
    },
    CloudProviderSpec {
        id: "minimax",
        aliases: &[],
        env_prefixes: &["MINIMAX_"],
        exact_env_vars: &[],
        primary_key_env: "MINIMAX_API_KEY",
        opencode_ids: &["minimax"],
        hermes_ids: &["minimax"],
        pi_ids: &["minimax"],
    },
    CloudProviderSpec {
        id: "nous",
        aliases: &[],
        env_prefixes: &["NOUS_"],
        exact_env_vars: &[],
        primary_key_env: "NOUS_API_KEY",
        opencode_ids: &["nous"],
        hermes_ids: &["nous"],
        pi_ids: &["nous"],
    },
];

/// Canonicalize a provider name or alias. Unknown names pass through lowercased so
/// users can allowlist custom/new provider IDs without updating the binary.
pub fn canonical_provider(raw: &str) -> String {
    let lowered = raw.trim().to_ascii_lowercase();
    for spec in CLOUD_PROVIDERS {
        if spec.id == lowered || spec.aliases.contains(&lowered.as_str()) {
            return spec.id.to_string();
        }
    }
    lowered
}

pub fn find_spec(provider: &str) -> Option<&'static CloudProviderSpec> {
    let canonical = canonical_provider(provider);
    CLOUD_PROVIDERS.iter().find(|s| s.id == canonical)
}

#[derive(Debug, Clone)]
pub struct CloudPolicy {
    pub mode: CloudMode,
    pub allowed: BTreeSet<String>,
    pub credentials: BTreeMap<String, CloudCredential>,
}

impl Default for CloudPolicy {
    fn default() -> Self {
        Self {
            mode: CloudMode::None,
            allowed: BTreeSet::new(),
            credentials: BTreeMap::new(),
        }
    }
}

impl CloudPolicy {
    pub fn resolve(
        global: &CloudConfig,
        per_harness: Option<&CloudConfig>,
        cli_allow: &[String],
    ) -> Self {
        let base = per_harness.unwrap_or(global);
        let mut mode = base.mode;
        let mut allowed: BTreeSet<String> = base
            .providers
            .iter()
            .map(|p| canonical_provider(p))
            .filter(|p| !p.is_empty())
            .collect();

        // Merge credentials (per-harness overrides global).
        let mut credentials = BTreeMap::new();
        for (k, v) in &global.credentials {
            credentials.insert(canonical_provider(k), v.clone());
        }
        if let Some(h) = per_harness {
            for (k, v) in &h.credentials {
                credentials.insert(canonical_provider(k), v.clone());
            }
        }

        // Apply CLI `--allow-cloud` overrides (session-level opt-in).
        for entry in cli_allow {
            for token in entry.split(',') {
                let t = token.trim().to_ascii_lowercase();
                if t.is_empty() {
                    continue;
                }
                if t == "all" || t == "*" {
                    mode = CloudMode::All;
                } else if t == "none" {
                    mode = CloudMode::None;
                    allowed.clear();
                } else {
                    if mode == CloudMode::None {
                        mode = CloudMode::Allowlist;
                    }
                    allowed.insert(canonical_provider(&t));
                }
            }
        }

        Self {
            mode,
            allowed,
            credentials,
        }
    }

    pub fn is_local_only(&self) -> bool {
        self.mode == CloudMode::None
            || (self.mode == CloudMode::Allowlist && self.allowed.is_empty())
    }

    pub fn is_all_allowed(&self) -> bool {
        self.mode == CloudMode::All
    }

    pub fn allows(&self, provider: &str) -> bool {
        match self.mode {
            CloudMode::None => false,
            CloudMode::All => true,
            CloudMode::Allowlist => self.allowed.contains(&canonical_provider(provider)),
        }
    }

    /// Return whether an inherited vendor env var should be preserved under this policy.
    pub fn preserves_env_var(&self, key: &str) -> bool {
        match self.mode {
            CloudMode::None => false,
            CloudMode::All => true,
            CloudMode::Allowlist => {
                for id in &self.allowed {
                    if let Some(spec) = find_spec(id) {
                        if spec.exact_env_vars.contains(&key)
                            || spec.env_prefixes.iter().any(|p| key.starts_with(p))
                        {
                            return true;
                        }
                    } else {
                        let prefix = format!("{}_", id.to_ascii_uppercase().replace('-', "_"));
                        if key.starts_with(&prefix) {
                            return true;
                        }
                    }
                }
                false
            }
        }
    }

    /// Return native provider IDs allowed for a specific harness (`opencode`, `hermes`, `pi`).
    pub fn allowed_native_ids(&self, harness: &str) -> Vec<String> {
        if self.mode != CloudMode::Allowlist {
            return Vec::new();
        }
        let mut out = BTreeSet::new();
        for id in &self.allowed {
            if let Some(spec) = find_spec(id) {
                let list = match harness {
                    "opencode" => spec.opencode_ids,
                    "hermes" => spec.hermes_ids,
                    "pi" | "omp" => spec.pi_ids,
                    _ => &[],
                };
                for item in list {
                    out.insert((*item).to_string());
                }
            }
            out.insert(id.clone());
        }
        out.into_iter().collect()
    }

    /// Resolve configured key files for allowed cloud providers to inject into child env.
    pub fn resolve_injected_credentials(
        &self,
        paths: &HarnessPaths,
        inherited: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>> {
        let mut injected = BTreeMap::new();
        if self.is_local_only() {
            return Ok(injected);
        }
        for (provider, cred) in &self.credentials {
            if !self.allows(provider) {
                continue;
            }
            let target_env = cred
                .env_var
                .clone()
                .or_else(|| find_spec(provider).map(|s| s.primary_key_env.to_string()))
                .unwrap_or_else(|| {
                    format!("{}_API_KEY", provider.to_ascii_uppercase().replace('-', "_"))
                });
            if let Some(ref key_file) = cred.key_file {
                let resolved = paths.resolve_path(key_file);
                if resolved.is_file() {
                    check_secret_permissions(&resolved)?;
                    let val = std::fs::read_to_string(&resolved)?.trim().to_string();
                    if val.is_empty() || val.contains('\n') || val.contains('\r') {
                        return Err(Error::msg(format!(
                            "Invalid credential file for {provider}: {}",
                            resolved.display()
                        )));
                    }
                    injected.insert(target_env, val);
                }
            } else if let Some(ref var) = cred.env_var
                && let Some(val) = inherited.get(var)
                    && !val.trim().is_empty() {
                        injected.insert(target_env, val.clone());
                    }
        }
        Ok(injected)
    }
}
