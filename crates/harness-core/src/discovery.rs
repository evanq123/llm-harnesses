//! Universal model discovery: OpenAI /v1/models + optional enrichers + URL-scoped cache + overrides.

use std::collections::BTreeMap;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::auth::ResolvedAuth;
use crate::config::{EndpointConfig, ModelDefaults, ModelOverrideRule};
use crate::http_client::get_json;
use crate::paths::HarnessPaths;
use crate::platform::write_json_pretty;
use crate::reasoning::ReasoningProfile;
use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelKind {
    #[default]
    Generation,
    Embedding,
    Rerank,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub available: bool,
    #[serde(default)]
    pub kind: ModelKind,
    #[serde(default = "default_ctx")]
    pub context_window: u64,
    #[serde(default = "default_out")]
    pub max_output_tokens: u64,
    #[serde(default = "default_modalities")]
    pub input_modalities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampling_defaults: Option<BTreeMap<String, f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_compact_threshold: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_id: Option<String>,
}

fn default_true() -> bool {
    true
}
fn default_ctx() -> u64 {
    131_072
}
fn default_out() -> u64 {
    16_384
}
fn default_modalities() -> Vec<String> {
    vec!["text".to_string()]
}

impl ModelInfo {
    pub fn is_available_generation(&self) -> bool {
        self.available && self.kind == ModelKind::Generation
    }

    pub fn synthetic(id: &str, defaults: &ModelDefaults, overrides: &[ModelOverrideRule]) -> Self {
        let mut model = Self {
            id: id.to_string(),
            name: id.to_string(),
            available: true,
            kind: ModelKind::Generation,
            context_window: defaults.context_window,
            max_output_tokens: defaults.max_output_tokens,
            input_modalities: vec!["text".to_string()],
            reasoning: None,
            sampling_defaults: None,
            auto_compact_threshold: None,
            claude_profile: None,
            upstream_id: None,
        };
        apply_overrides(&mut model, overrides);
        model
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Catalog {
    #[serde(default)]
    pub updated_at: f64,
    #[serde(default)]
    pub gateway_url: String,
    #[serde(default = "default_ready")]
    pub gateway_status: String,
    #[serde(default)]
    pub models: Vec<ModelInfo>,
}

fn default_ready() -> String {
    "ready".to_string()
}

impl Catalog {
    pub fn generation_models(&self) -> Vec<ModelInfo> {
        self.models
            .iter()
            .filter(|m| m.is_available_generation())
            .cloned()
            .collect()
    }
}

fn now_epoch() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn normalize_url_key(url: &str) -> String {
    url.trim().trim_end_matches('/').to_ascii_lowercase()
}

/// Only reuse a published `catalog.json` if its `gateway_url` matches the active endpoint
/// (preventing stale models from another gateway leaking across URL changes).
fn read_matching_catalog_file(
    endpoint: &EndpointConfig,
    paths: &HarnessPaths,
    overrides: &[ModelOverrideRule],
) -> Option<Catalog> {
    let raw_path = endpoint.catalog_file.as_deref()?;
    if raw_path.trim().is_empty() {
        return None;
    }
    let resolved = paths.resolve_path(raw_path);
    if !resolved.is_file() {
        return None;
    }
    let text = fs::read_to_string(&resolved).ok()?;
    let mut catalog: Catalog = serde_json::from_str(&text).ok()?;
    let active_url = endpoint.normalized_base_url();
    if !catalog.gateway_url.trim().is_empty()
        && normalize_url_key(&catalog.gateway_url) != normalize_url_key(&active_url)
    {
        return None;
    }
    if catalog.gateway_url.trim().is_empty() {
        catalog.gateway_url = active_url;
    }
    for m in &mut catalog.models {
        if m.name.is_empty() {
            m.name = m.id.clone();
        }
        apply_overrides(m, overrides);
    }
    Some(catalog)
}

fn read_endpoint_cache(
    endpoint: &EndpointConfig,
    paths: &HarnessPaths,
    overrides: &[ModelOverrideRule],
) -> Option<Catalog> {
    let cache_path = paths.catalog_cache_file(&endpoint_cache_key(endpoint));
    if !cache_path.is_file() {
        return None;
    }
    let text = fs::read_to_string(&cache_path).ok()?;
    let mut catalog: Catalog = serde_json::from_str(&text).ok()?;
    if normalize_url_key(&catalog.gateway_url) != normalize_url_key(&endpoint.normalized_base_url())
    {
        return None;
    }
    for m in &mut catalog.models {
        apply_overrides(m, overrides);
    }
    Some(catalog)
}

fn endpoint_cache_key(endpoint: &EndpointConfig) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(normalize_url_key(&endpoint.normalized_base_url()).as_bytes());
    let hex = format!("{:x}", hasher.finalize());
    format!("{}-{}", endpoint.name, &hex[..12])
}

pub fn discover_catalog(
    endpoint: &EndpointConfig,
    auth: &ResolvedAuth,
    defaults: &ModelDefaults,
    overrides: &[ModelOverrideRule],
    paths: &HarnessPaths,
    force_refresh: bool,
) -> Result<Catalog> {
    let url = endpoint.normalized_base_url();
    let cached = read_matching_catalog_file(endpoint, paths, overrides)
        .or_else(|| read_endpoint_cache(endpoint, paths, overrides));

    // Keep the cache complete so changing filters also works offline.
    let filtered = |mut catalog: Catalog| {
        catalog.models.retain(|model| {
            !endpoint.compat.exclude_models.iter().any(|pattern| {
                crate::config::glob_match(pattern, &model.id)
            })
        });
        catalog
    };
    if !force_refresh && let Some(catalog) = cached {
        return Ok(filtered(catalog));
    }

    let cached_by_id: BTreeMap<String, ModelInfo> = cached
        .as_ref()
        .map(|c| {
            c.models
                .iter()
                .map(|m| (m.id.clone(), m.clone()))
                .collect()
        })
        .unwrap_or_default();

    let bearer = auth.bearer_token.as_deref();
    let timeout = endpoint.discovery_timeout_secs;

    let live_result = (|| -> Result<Catalog> {
        let listing = get_json(&format!("{url}/models"), bearer, timeout)?;
        let rows = listing
            .get("data")
            .and_then(|v| v.as_array())
            .ok_or_else(|| Error::msg("Endpoint /models returned an invalid payload (expected data array)"))?;

        let root_base = url.strip_suffix("/v1").unwrap_or(&url);

        // Best-effort optional enrichers (LiteLLM /model/info, llama.cpp /props).
        let mut litellm_info: BTreeMap<String, Value> = BTreeMap::new();
        let legacy_base = (root_base != url).then_some(root_base);
        for base in std::iter::once(url.as_str()).chain(legacy_base) {
            let Ok(resp) = get_json(&format!("{base}/model/info"), bearer, timeout.min(2)) else {
                continue;
            };
            let Some(info) = resp.get("data").and_then(Value::as_array) else {
                continue;
            };
            for row in info {
                if let Some(name) = row.get("model_name").and_then(Value::as_str)
                    && row.get("model_info").is_some_and(Value::is_object)
                {
                    litellm_info.insert(name.to_string(), row.clone());
                }
            }
            if !litellm_info.is_empty() {
                break;
            }
        }

        let llamacpp_ctx: Option<u64> = get_json(&format!("{root_base}/props"), bearer, timeout.min(2))
            .ok()
            .and_then(|v| {
                v.get("default_generation_settings")
                    .and_then(|g| g.get("n_ctx"))
                    .and_then(|n| n.as_u64())
            })
            .filter(|&n| n > 0);

        let mut models = Vec::with_capacity(rows.len());
        for row in rows {
            let Some(id) = row.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) else {
                continue;
            };
            let mut m = normalize_http_model(
                id,
                row,
                litellm_info.get(id),
                cached_by_id.get(id),
                llamacpp_ctx,
                defaults,
            );
            apply_overrides(&mut m, overrides);
            models.push(m);
        }

        let catalog = Catalog {
            updated_at: now_epoch(),
            gateway_url: url.clone(),
            gateway_status: "ready".to_string(),
            models,
        };
        let cache_path = paths.catalog_cache_file(&endpoint_cache_key(endpoint));
        let _ = write_json_pretty(&cache_path, &catalog, 0o600);
        Ok(catalog)
    })();

    match live_result {
        Ok(cat) => Ok(filtered(cat)),
        Err(err) => {
            if let Some(fallback) = cached {
                Ok(filtered(fallback))
            } else {
                Err(Error::msg(format!(
                    "Cannot discover models from {} ({err}). Check endpoint URL or pass --model with --allow-unknown-model.",
                    url
                )))
            }
        }
    }
}

fn normalize_http_model(
    id: &str,
    item: &Value,
    info: Option<&Value>,
    cached: Option<&ModelInfo>,
    llamacpp_ctx: Option<u64>,
    defaults: &ModelDefaults,
) -> ModelInfo {
    let meta = info.and_then(|v| v.get("model_info"));
    let caps = meta.and_then(|m| m.get("llmctl_capabilities"));

    let pick_u64 = |sources: &[Option<u64>]| -> Option<u64> {
        sources.iter().copied().flatten().find(|&v| v > 0)
    };

    let ctx = pick_u64(&[
        caps.and_then(|c| c.get("context_window")).and_then(|v| v.as_u64()),
        item.get("context_window").and_then(|v| v.as_u64()),
        item.get("max_model_len").and_then(|v| v.as_u64()),
        item.get("context_length").and_then(|v| v.as_u64()),
        item.get("meta")
            .and_then(|m| m.get("n_ctx_train"))
            .and_then(|v| v.as_u64()),
        meta.and_then(|m| m.get("max_input_tokens")).and_then(|v| v.as_u64()),
        meta.and_then(|m| m.get("max_tokens")).and_then(|v| v.as_u64()),
        llamacpp_ctx,
        cached.map(|c| c.context_window),
    ])
    .unwrap_or(defaults.context_window);

    let max_out = pick_u64(&[
        caps.and_then(|c| c.get("max_output_tokens")).and_then(|v| v.as_u64()),
        item.get("max_output_tokens").and_then(|v| v.as_u64()),
        meta.and_then(|m| m.get("max_output_tokens")).and_then(|v| v.as_u64()),
        cached.map(|c| c.max_output_tokens),
    ])
    .unwrap_or_else(|| {
        defaults
            .known_max_output_tokens
            .min((ctx / 2).max(defaults.max_output_tokens))
    });

    let raw_kind = caps
        .and_then(|c| c.get("kind"))
        .and_then(|v| v.as_str())
        .or_else(|| meta.and_then(|m| m.get("mode")).and_then(|v| v.as_str()))
        .or_else(|| item.get("kind").and_then(|v| v.as_str()))
        .unwrap_or("generation");

    let kind = match raw_kind {
        "embedding" => ModelKind::Embedding,
        "rerank" => ModelKind::Rerank,
        _ => cached
            .map(|c| c.kind.clone())
            .unwrap_or(ModelKind::Generation),
    };

    let modalities = extract_string_list(caps.and_then(|c| c.get("input_modalities")))
        .or_else(|| extract_string_list(item.get("input_modalities")))
        .or_else(|| extract_string_list(meta.and_then(|m| m.get("input_modalities"))))
        .or_else(|| cached.map(|c| c.input_modalities.clone()))
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| vec!["text".to_string()]);

    let reasoning = caps
        .and_then(|c| c.get("reasoning"))
        .or_else(|| meta.and_then(|m| m.get("reasoning")))
        .or_else(|| item.get("reasoning"))
        .and_then(|v| serde_json::from_value::<ReasoningProfile>(v.clone()).ok())
        .filter(|p| !p.is_empty())
        .or_else(|| cached.and_then(|c| c.reasoning.clone()));

    let sampling_defaults = caps
        .and_then(|c| c.get("sampling_defaults"))
        .or_else(|| meta.and_then(|m| m.get("sampling_defaults")))
        .and_then(|v| serde_json::from_value::<BTreeMap<String, f64>>(v.clone()).ok())
        .or_else(|| cached.and_then(|c| c.sampling_defaults.clone()));

    let auto_compact_threshold = caps
        .and_then(|c| c.get("auto_compact_threshold"))
        .and_then(|v| v.as_u64())
        .or_else(|| {
            meta.and_then(|m| m.get("auto_compact_threshold"))
                .and_then(|v| v.as_u64())
        })
        .or_else(|| cached.and_then(|c| c.auto_compact_threshold));

    let name = meta
        .and_then(|m| m.get("display_name"))
        .and_then(|v| v.as_str())
        .or_else(|| item.get("name").and_then(|v| v.as_str()))
        .or_else(|| cached.map(|c| c.name.as_str()))
        .unwrap_or(id)
        .to_string();

    let upstream_id = meta
        .and_then(|m| m.get("upstream_id"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| cached.and_then(|c| c.upstream_id.clone()));

    // Listing a registered deployment does not prove that its backend recovered.
    let mut available = None;
    for source in [Some(item), meta, caps].into_iter().flatten() {
        if source.get("stale").and_then(Value::as_bool) == Some(true)
            || source.get("available").and_then(Value::as_bool) == Some(false)
        {
            available = Some(false);
            break;
        }
        if source.get("available").and_then(Value::as_bool) == Some(true) {
            available = Some(true);
        }
    }
    let available = available.or_else(|| cached.map(|m| m.available)).unwrap_or(true);

    ModelInfo {
        id: id.to_string(),
        name,
        available,
        kind,
        context_window: ctx,
        max_output_tokens: max_out,
        input_modalities: modalities,
        reasoning,
        sampling_defaults,
        auto_compact_threshold,
        claude_profile: cached.and_then(|c| c.claude_profile.clone()),
        upstream_id,
    }
}

fn extract_string_list(val: Option<&Value>) -> Option<Vec<String>> {
    let arr = val?.as_array()?;
    let items: Vec<String> = arr
        .iter()
        .filter_map(|x| x.as_str().map(|s| s.to_string()))
        .collect();
    if items.is_empty() {
        None
    } else {
        Some(items)
    }
}

pub fn apply_overrides(model: &mut ModelInfo, overrides: &[ModelOverrideRule]) {
    for rule in overrides {
        if !rule.matches(&model.id) {
            continue;
        }
        if let Some(ctx) = rule.context_window {
            model.context_window = ctx;
        }
        if let Some(out) = rule.max_output_tokens {
            model.max_output_tokens = out;
        }
        if let Some(ref mods) = rule.input_modalities {
            model.input_modalities = mods.clone();
        }
        if let Some(ref prof) = rule.claude_profile {
            model.claude_profile = Some(prof.clone());
        }
        if let Some(t) = rule.auto_compact_threshold {
            model.auto_compact_threshold = Some(t);
        }
        if let Some(ref r) = rule.reasoning {
            model.reasoning = Some(r.clone());
        }
        if let Some(ref s) = rule.sampling_defaults {
            model.sampling_defaults = Some(s.clone());
        }
    }
}

#[cfg(test)]
mod availability_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn registry_is_not_a_health_check() {
        let resolve = |row: Value, info: Value, cache: Option<&ModelInfo>| {
            normalize_http_model("model", &row, Some(&json!({"model_info":info})),
                                 cache, None, &ModelDefaults::default())
        };
        let live = resolve(json!({}), json!({}), None);
        assert!(live.is_available_generation());
        let down = resolve(json!({}), json!({"stale":true,"available":false}), Some(&live));
        assert!(!down.is_available_generation());
        assert!(!resolve(json!({}), json!({}), Some(&down)).available);
        assert!(!resolve(json!({"available":true}), json!({"stale":true}), None).available);
        assert!(!resolve(json!({"available":false}), json!({"available":true}), None).available);
        assert!(resolve(json!({}), json!({"available":true,"stale":false}), Some(&down)).available);
    }
}
