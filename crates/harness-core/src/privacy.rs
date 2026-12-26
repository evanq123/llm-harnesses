//! Single canonical telemetry opt-out & CloudPolicy-aware environment isolation.

use std::collections::BTreeMap;

use crate::cloud::CloudPolicy;
use crate::paths::HarnessPaths;
use crate::Result;

/// Always-on telemetry opt-outs across every harness (even when cloud providers are opted in).
pub const COMMON_TELEMETRY_ENV: &[(&str, &str)] = &[
    ("DO_NOT_TRACK", "1"),
    ("OTEL_SDK_DISABLED", "true"),
    ("OTEL_TRACES_EXPORTER", "none"),
    ("OTEL_METRICS_EXPORTER", "none"),
    ("OTEL_LOGS_EXPORTER", "none"),
];

pub const CLAUDE_PRIVACY_ENV: &[(&str, &str)] = &[
    ("DISABLE_TELEMETRY", "1"),
    ("DISABLE_ERROR_REPORTING", "1"),
    ("DISABLE_FEEDBACK_COMMAND", "1"),
    ("DISABLE_AUTOUPDATER", "1"),
    ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
    ("CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY", "1"),
    ("CLAUDE_CODE_DISABLE_OFFICIAL_MARKETPLACE_AUTOINSTALL", "1"),
];

pub const QWEN_PRIVACY_ENV: &[(&str, &str)] = &[
    ("QWEN_USAGE_STATISTICS_ENABLED", "false"),
    ("QWEN_TELEMETRY_ENABLED", "false"),
    ("QWEN_TELEMETRY_LOG_PROMPTS", "false"),
    ("QWEN_TELEMETRY_INCLUDE_SENSITIVE_SPAN_ATTRIBUTES", "false"),
    ("QWEN_CODE_MODELS_DEV", "off"),
];

pub const PI_PRIVACY_ENV: &[(&str, &str)] = &[
    ("PI_TELEMETRY", "0"),
    ("PI_SKIP_VERSION_CHECK", "1"),
];

pub const DSH_PRIVACY_ENV: &[(&str, &str)] = &[
    ("DSH_TELEMETRY_DISABLED", "1"),
    ("DSH_TELEMETRY_MODE", "DISABLED"),
];

pub const OPENCODE_PRIVACY_ENV: &[(&str, &str)] = &[
    ("OPENCODE_DISABLE_AUTOUPDATE", "1"),
    ("OPENCODE_DISABLE_MODELS_FETCH", "1"),
];

pub const VIBE_PRIVACY_ENV: &[(&str, &str)] = &[
    ("VIBE_DISABLE_EXTERNAL_MONITORING", "1"),
];

pub const HERMES_PRIVACY_ENV: &[(&str, &str)] = &[
    ("HERMES_DISABLE_UPDATE_CHECK", "1"),
];

/// Canonical list of external vendor/cloud env prefixes stripped unless permitted by `CloudPolicy`.
pub const VENDOR_ENV_PREFIXES: &[&str] = &[
    "ABLITERATION_",
    "AI_GATEWAY_",
    "ALIBABA_",
    "ANTHROPIC_",
    "ANT_LING_",
    "ARKANECLOUD_",
    "AWS_",
    "AZURE_",
    "BASETEN_",
    "BRAVE_",
    "CEREBRAS_",
    "CHARM_",
    "CLAUDE_",
    "CLINE_",
    "CLOUDFLARE_",
    "CODEX_",
    "COMMAND_CODE_",
    "COPILOT_",
    "CURSOR_",
    "DASHSCOPE_",
    "DEEPSEEK_",
    "EXA_",
    "FIRECRAWL_",
    "FIREWORKS_",
    "FOUNDRY_",
    "GCLOUD_",
    "GEMINI_",
    "GLM_",
    "GMI_",
    "GOOGLE_",
    "GROQ_",
    "HELMCODE_",
    "HF_",
    "HUGGINGFACE_",
    "KEENABLE_",
    "KILO_",
    "KILOCODE_",
    "KIMI_",
    "KIRO_",
    "LM_API_",
    "META_",
    "MINIMAX_",
    "MISTRAL_",
    "MOONSHOT_",
    "NOUS_",
    "NVIDIA_",
    "OLLAMA_",
    "OPENAI_",
    "OPENCODE_GO_",
    "OPENCODE_ZEN_",
    "OPENROUTER_",
    "OTARI_",
    "PERPLEXITY_",
    "QWEN_TOKEN_PLAN_",
    "RADIUS_",
    "SARVAM_",
    "SCW_",
    "SINGULARITYAPI_",
    "SOFYA_",
    "STEPFUN_",
    "TAVILY_",
    "TINYFISH_",
    "TOGETHER_",
    "TOKENHUB_",
    "TYPESAFE_",
    "UMANS_",
    "VERDA_",
    "WAFER_",
    "XAI_",
    "XIAOMI_",
    "YOLO_AUTO_",
    "ZAI_",
    "Z_AI_",
];

pub const VENDOR_ENV_EXACT: &[&str] = &[
    "CHATGPT_BASE_URL",
    "COPILOT_GITHUB_TOKEN",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "HF_TOKEN",
    "PI_SMOL_MODEL",
    "PI_SLOW_MODEL",
    "PI_PLAN_MODEL",
];

pub const ALWAYS_STRIP_TELEMETRY_EXACT: &[&str] = &[
    "DSH_TELEMETRY_OTLP_URL",
    "DSH_PRODUCT_ANALYTICS_OTLP_URL",
    "DSH_SESSION_LOG_ALLOW_CUSTOM_ENDPOINTS",
];

/// Installer subprocesses do not go through the agent environment builder.
pub fn installer_ca(cmd: &mut std::process::Command, paths: &HarnessPaths, key: &str) -> Result<()> {
    if std::env::var_os(key).is_none() {
        let file = if key == "NODE_EXTRA_CA_CERTS" { "local-ca.pem" } else { "ca-bundle.pem" };
        let path = paths.config_dir.join(file);
        if path.is_file() {
            cmd.env(key, std::path::absolute(path)?);
        }
    }
    Ok(())
}

/// Build a privacy-hardened environment for `harness` honoring `cloud_policy`.
///
/// - Telemetry exporters (`OTEL_*`, vendor analytics) are ALWAYS stripped and disabled.
/// - Cloud vendor credentials are stripped by default (`CloudMode::None`), or selectively
///   preserved/injected according to `CloudPolicy` (`Allowlist` / `All`).
pub fn build_private_env(
    harness: &str,
    inherited: &BTreeMap<String, String>,
    cloud_policy: &CloudPolicy,
    paths: &HarnessPaths,
    extra_strip_prefixes: &[&str],
) -> Result<BTreeMap<String, String>> {
    let mut env = BTreeMap::new();

    for (key, value) in inherited {
        // Always strip OTel & telemetry destination overrides.
        if key.starts_with("OTEL_") || ALWAYS_STRIP_TELEMETRY_EXACT.contains(&key.as_str()) {
            continue;
        }
        // Harness-specific forced strips (e.g. inherited VIBE_*, HERMES_* overrides).
        if extra_strip_prefixes.iter().any(|p| key.starts_with(p)) {
            continue;
        }
        let is_vendor = VENDOR_ENV_EXACT.contains(&key.as_str())
            || VENDOR_ENV_PREFIXES.iter().any(|p| key.starts_with(p));
        if is_vendor && !cloud_policy.preserves_env_var(key) {
            continue;
        }
        env.insert(key.clone(), value.clone());
    }

    // Inject explicitly configured cloud provider credentials (e.g. from key files).
    for (k, v) in cloud_policy.resolve_injected_credentials(paths, inherited)? {
        env.insert(k, v);
    }

    // Only restore the Codex certificate setting across the CODEX_ isolation boundary.
    for (key, file) in [
        ("NODE_EXTRA_CA_CERTS", "local-ca.pem"),
        ("SSL_CERT_FILE", "ca-bundle.pem"),
        ("REQUESTS_CA_BUNDLE", "ca-bundle.pem"),
        ("CODEX_CA_CERTIFICATE", "ca-bundle.pem"),
    ] {
        if key == "CODEX_CA_CERTIFICATE" && harness != "opencodex" {
            continue;
        }
        if let Some(value) = inherited.get(key) {
            env.insert(key.to_owned(), value.clone());
        } else {
            let path = paths.config_dir.join(file);
            if path.is_file() {
                env.insert(key.to_owned(), std::path::absolute(path)?.display().to_string());
            }
        }
    }

    // Always apply telemetry opt-outs.
    for (k, v) in COMMON_TELEMETRY_ENV {
        env.insert((*k).to_string(), (*v).to_string());
    }

    let specific: &[(&str, &str)] = match harness {
        "openclaude" => CLAUDE_PRIVACY_ENV,
        "qwencode" => QWEN_PRIVACY_ENV,
        "pi" | "omp" => PI_PRIVACY_ENV,
        "dsh" => DSH_PRIVACY_ENV,
        "opencode" => OPENCODE_PRIVACY_ENV,
        "vibe" => VIBE_PRIVACY_ENV,
        "hermes" => HERMES_PRIVACY_ENV,
        _ => &[],
    };
    for (k, v) in specific {
        env.insert((*k).to_string(), (*v).to_string());
    }

    // Only force PI_OFFLINE=1 when local-only; cloud opt-in allows Pi/OMP cloud calls.
    if matches!(harness, "pi" | "omp") && cloud_policy.is_local_only() {
        env.insert("PI_OFFLINE".to_string(), "1".to_string());
    }

    Ok(env)
}
