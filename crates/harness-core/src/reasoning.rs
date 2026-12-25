//! Generic reasoning effort normalization across all coding harnesses.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Error, Result};

pub const STANDARD_EFFORTS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReasoningOption {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_template_kwargs: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReasoningProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    #[serde(default)]
    pub options: BTreeMap<String, ReasoningOption>,
}

impl ReasoningProfile {
    pub fn is_empty(&self) -> bool {
        self.options.is_empty()
    }

    pub fn effort_tiers(&self) -> Vec<String> {
        let mut out = Vec::new();
        for tier in ["minimal", "low", "medium", "high", "xhigh", "max"] {
            if self.options.contains_key(tier) {
                out.push(tier.to_string());
            }
        }
        out
    }

    pub fn has_disable(&self) -> bool {
        self.options.contains_key("none") || self.options.contains_key("off")
    }
}

/// Normalize effort aliases (`off` / `fast` -> `none`).
pub fn normalize_effort(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "off" | "fast" => "none".to_string(),
        other => other.to_string(),
    }
}

/// Validate a requested effort against an optional model reasoning profile.
/// When a model has no advertised profile (standard OpenAI `/v1/models`), standard
/// OpenAI effort levels are accepted cleanly via passthrough.
pub fn resolve_effort(
    requested: Option<&str>,
    profile: Option<&ReasoningProfile>,
    model_id: &str,
) -> Result<Option<String>> {
    let Some(raw) = requested else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.eq_ignore_ascii_case("default") {
        return Ok(profile.and_then(|p| p.default.clone()));
    }
    let normalized = normalize_effort(trimmed);
    if let Some(prof) = profile.filter(|p| !p.options.is_empty()) {
        if prof.options.contains_key(&normalized) {
            return Ok(Some(normalized));
        }
        if prof.options.contains_key(trimmed) {
            return Ok(Some(trimmed.to_string()));
        }
        let valid: Vec<&str> = prof.options.keys().map(|s| s.as_str()).collect();
        return Err(Error::msg(format!(
            "Unsupported reasoning effort '{raw}' for {model_id}. Supported: {}",
            valid.join(", ")
        )));
    }
    if STANDARD_EFFORTS.contains(&normalized.as_str()) || normalized == "thinking" {
        return Ok(Some(normalized));
    }
    Err(Error::msg(format!(
        "Unsupported reasoning effort '{raw}' for {model_id}. Use one of: {}",
        STANDARD_EFFORTS.join(", ")
    )))
}

/// Map a generic effort tier into Claude Code's accepted CLI effort flag value.
pub fn to_claude_cli_effort(level: &str) -> Option<&'static str> {
    match level {
        "none" | "off" => None,
        "minimal" | "low" => Some("low"),
        "medium" => Some("medium"),
        "thinking" | "high" => Some("high"),
        "xhigh" => Some("xhigh"),
        "max" => Some("max"),
        _ => Some("high"),
    }
}

/// Map a generic effort tier into OMP/DSH/Vibe thinking level (`none` -> `off`, `thinking` -> `high`).
pub fn to_thinking_tier(level: &str) -> String {
    match level {
        "none" => "off".to_string(),
        "thinking" => "high".to_string(),
        other => other.to_string(),
    }
}
