//! DeepSeek Harness (`@deepseek-ai/dsh`) — isolated, endpoint-agnostic harness.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use harness_core::auth::resolve_auth;
use harness_core::cloud::CloudPolicy;
use harness_core::config::{EndpointConfig, WorkspaceConfig};
use harness_core::contract::{
    build_orca_picker_payload, handle_common_subcommand, select_model, LaunchContext,
};
use harness_core::discovery::ModelInfo;
use harness_core::fixture::{FixtureConfig, FixtureServer};
use harness_core::flags::is_meta_flag;
use harness_core::installer::{
    activate, create_stage_dir, current_binary, current_receipt, now_secs, npm_install_into,
    npm_package_info, Receipt,
};
use harness_core::paths::HarnessPaths;
use harness_core::platform::{
    chmod_executable, current_env, ensure_private_dir, exec_replace, which, write_json_pretty,
    atomic_write_str, FileLock,
};
use harness_core::privacy::build_private_env;
use harness_core::reasoning::{resolve_effort, to_thinking_tier};
use harness_core::{Error, Result};
use serde_json::{json, Value};

pub const HARNESS_NAME: &str = "dsh";
pub const DSH_PROVIDER: &str = "llm";
const DSH_PACKAGE: &str = "@deepseek-ai/dsh";
const DSH_BINARY_REL: &str = "node_modules/@deepseek-ai/dsh/lib/bin.js";
const DSH_SPAWN_HELPER_REL: &str =
    "node_modules/@deepseek-ai/dsh-subprocess-local/scripts/ensure-spawn-helper.mjs";

const HOME_START: &str = "# >>> llm-harnesses-managed-dsh (managed; do not edit) >>>";
const HOME_END: &str = "# <<< llm-harnesses-managed-dsh <<<";
const WEB_START: &str = "# >>> llm-harnesses-managed-dsh-web (managed; do not edit) >>>";
const WEB_END: &str = "# <<< llm-harnesses-managed-dsh-web <<<";
const ACP_START: &str = "# >>> llm-harnesses-managed-dsh-acp (managed; do not edit) >>>";
const ACP_END: &str = "# <<< llm-harnesses-managed-dsh-acp <<<";

pub fn native_selection(home: &Path) -> Option<String> {
    let text = fs::read_to_string(home.join("selection.json")).ok()?;
    let val: Value = serde_json::from_str(&text).ok()?;
    val.get("model")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn native_effort(home: &Path) -> Option<String> {
    let text = fs::read_to_string(home.join("selection.json")).ok()?;
    let val: Value = serde_json::from_str(&text).ok()?;
    val.get("effort")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn merge_managed_yaml_block(
    existing: &str,
    start_marker: &str,
    end_marker: &str,
    rows: &[Value],
) -> Result<String> {
    let body = serde_yaml_ng::to_string(rows)
        .map_err(|e| Error::msg(format!("Failed serializing DSH YAML: {e}")))?;
    let managed = format!("{start_marker}\n{}{end_marker}\n", body);

    let trimmed = existing.trim();
    let cleaned = if trimmed == "[]" { "" } else { existing };

    if let Some(s_idx) = cleaned.find(start_marker)
        && let Some(e_rel) = cleaned[s_idx..].find(end_marker) {
            let mut end_idx = s_idx + e_rel + end_marker.len();
            if cleaned[end_idx..].starts_with('\n') {
                end_idx += 1;
            }
            return Ok(format!("{}{}{}", &cleaned[..s_idx], managed, &cleaned[end_idx..]));
        }

    let stripped = cleaned.trim_end_matches('\n');
    if stripped.is_empty() {
        Ok(managed)
    } else {
        Ok(format!("{stripped}\n\n{managed}"))
    }
}

fn privacy_base_rows(cloud: &CloudPolicy) -> Vec<Value> {
    let mut rows = vec![
        json!({"id": "session-telemetry-otel", "disabled": true}),
        json!({"id": "otel", "disabled": true}),
        json!({"id": "session-log-deepseek", "disabled": true}),
        json!({"id": "plugin-package-inventory-deepseek", "disabled": true}),
        json!({"id": "web-search-deepseek", "disabled": true}),
        json!({"id": "web-deepseek-api", "disabled": true}),
    ];
    if !cloud.allows("deepseek") {
        rows.push(json!({"id": "llm-deepseek", "disabled": true}));
        rows.push(json!({"id": "llm-deepseek-account", "disabled": true}));
    }
    rows
}

fn privacy_web_rows() -> Vec<Value> {
    vec![
        json!({"id": "desktop-product-telemetry", "disabled": true}),
        json!({"id": "product-analytics", "disabled": true}),
        json!({"id": "ui-plugin-manager", "config": {"registryProbeEnabled": false}}),
    ]
}

fn reasoning_efforts_value(model: &ModelInfo) -> Value {
    let Some(ref prof) = model.reasoning else {
        return json!(false);
    };
    if prof.options.is_empty() {
        return json!(false);
    }
    let mut map = serde_json::Map::new();
    if prof.options.contains_key("none") {
        map.insert("off".into(), json!("none"));
    }
    for tier in ["minimal", "low", "medium", "high", "xhigh", "max"] {
        if prof.options.contains_key(tier) {
            map.insert(tier.into(), json!(tier));
        }
    }
    if prof.options.contains_key("thinking") && !prof.options.contains_key("high") {
        map.insert("high".into(), json!("thinking"));
    }
    if map.is_empty() {
        json!(false)
    } else {
        Value::Object(map)
    }
}

pub fn configure(
    home: &Path,
    models: &[ModelInfo],
    selected: Option<&str>,
    effort: Option<&str>,
    endpoint: &EndpointConfig,
    cloud: &CloudPolicy,
) -> Result<()> {
    ensure_private_dir(home)?;
    let mut model_entries = Vec::with_capacity(models.len());
    for m in models {
        let modalities: Vec<&str> = m
            .input_modalities
            .iter()
            .filter(|x| matches!(x.as_str(), "text" | "image"))
            .map(|s| s.as_str())
            .collect();
        model_entries.push(json!({
            "id": m.id,
            "name": m.name,
            "contextWindow": m.context_window,
            "maxTokens": m.max_output_tokens,
            "input": if modalities.is_empty() { vec!["text"] } else { modalities },
            "reasoningEfforts": reasoning_efforts_value(m),
        }));
    }

    let mut rows = privacy_base_rows(cloud);
    let timeout_ms = (endpoint.generation_timeout_secs.max(1800) + 60) * 1000;
    if !model_entries.is_empty() {
        rows.push(json!({
            "id": "llm-pi-ai",
            "config": {
                "providers": {
                    DSH_PROVIDER: {
                        "displayName": format!("LLM Endpoint ({})", endpoint.name),
                        "api": "openai-completions",
                        "baseURL": endpoint.normalized_base_url(),
                        "apiKeyEnv": "LLM_GATEWAY_API_KEY",
                        "streamIdleTimeoutMs": timeout_ms,
                        "compat": {
                            "supportsDeveloperRole": endpoint.compat.developer_role,
                            "supportsUsageInStreaming": true,
                            "supportsReasoningEffort": true,
                        },
                        "models": model_entries,
                    }
                }
            }
        }));
    }

    let effective = selected
        .and_then(|s| models.iter().find(|m| m.id == s))
        .or_else(|| models.first());

    if let Some(m) = effective {
        let mut default_cfg = json!({"provider": DSH_PROVIDER, "model": m.id});
        let eff = effort
            .map(to_thinking_tier)
            .or_else(|| m.reasoning.as_ref().and_then(|r| r.default.as_deref()).map(to_thinking_tier));
        if let Some(ref e) = eff
            && reasoning_efforts_value(m)
                .as_object()
                .map(|o| o.contains_key(e))
                .unwrap_or(false)
            {
                default_cfg["reasoningEffort"] = json!(e);
            }
        rows.push(json!({"id": "agent-default-model", "config": default_cfg}));
    }

    let home_patch = home.join("cordis.patch.yml");
    let existing_home = fs::read_to_string(&home_patch).unwrap_or_default();
    let merged_home = merge_managed_yaml_block(&existing_home, HOME_START, HOME_END, &rows)?;
    atomic_write_str(&home_patch, &merged_home, 0o600)?;

    let web_patch = home.join("profiles/web/cordis.patch.yml");
    if let Some(parent) = web_patch.parent() {
        ensure_private_dir(parent)?;
    }
    let existing_web = fs::read_to_string(&web_patch).unwrap_or_default();
    let merged_web = merge_managed_yaml_block(&existing_web, WEB_START, WEB_END, &privacy_web_rows())?;
    atomic_write_str(&web_patch, &merged_web, 0o600)?;

    if let Some(m) = effective {
        let acp_patch = home.join("profiles/acp/cordis.patch.yml");
        if let Some(parent) = acp_patch.parent() {
            ensure_private_dir(parent)?;
        }
        let existing_acp = fs::read_to_string(&acp_patch).unwrap_or_default();
        let acp_rows = vec![json!({"id": "acp", "config": {"provider": DSH_PROVIDER, "model": m.id}})];
        let merged_acp = merge_managed_yaml_block(&existing_acp, ACP_START, ACP_END, &acp_rows)?;
        atomic_write_str(&acp_patch, &merged_acp, 0o600)?;
    }

    if let Some(sel) = selected {
        let mut selection = json!({"model": sel});
        if let Some(e) = effort {
            selection["effort"] = json!(e);
        }
        write_json_pretty(&home.join("selection.json"), &selection, 0o600)?;
    }
    Ok(())
}

pub fn build_env(
    inherited: &BTreeMap<String, String>,
    home: &Path,
    api_key: Option<&str>,
    cloud: &CloudPolicy,
    paths: &HarnessPaths,
) -> Result<BTreeMap<String, String>> {
    let mut env = build_private_env(HARNESS_NAME, inherited, cloud, paths, &[])?;
    env.insert("DSH_HOME".into(), home.display().to_string());
    if let Some(k) = api_key {
        env.insert("LLM_GATEWAY_API_KEY".into(), k.to_string());
    }
    Ok(env)
}

fn validate_candidate(binary: &Path, expected_version: &str, paths: &HarnessPaths) -> Result<()> {
    let node = which("node").ok_or_else(|| Error::msg("Node.js is required to run DSH"))?;
    let server = FixtureServer::start(FixtureConfig::openai(
        "fixture-model",
        Some("fixture-not-a-secret".into()),
    ))?;
    let tmp = tempfile::Builder::new().prefix("dsh-check-").tempdir()?;
    let home = tmp.path().join("dsh-home");
    let ep = EndpointConfig {
        name: "fixture".into(),
        base_url: server.base_url(),
        ..Default::default()
    };
    let model = ModelInfo::synthetic("fixture-model", &Default::default(), &[]);
    configure(
        &home,
        &[model],
        Some("fixture-model"),
        None,
        &ep,
        &CloudPolicy::default(),
    )?;
    let env = build_env(
        &current_env(),
        &home,
        Some("fixture-not-a-secret"),
        &CloudPolicy::default(),
        paths,
    )?;

    let ver = Command::new(&node)
        .args([binary.to_string_lossy().as_ref(), "--version"])
        .env_clear()
        .envs(&env)
        .output()?;
    if !ver.status.success() || !String::from_utf8_lossy(&ver.stdout).contains(expected_version) {
        return Err(Error::msg("DSH candidate reported unexpected version"));
    }

    let headless = Command::new(&node)
        .args([binary.to_string_lossy().as_ref(), "headless", "Reply OK."])
        .current_dir(tmp.path())
        .env_clear()
        .envs(&env)
        .output()?;
    if !headless.status.success()
        || !String::from_utf8_lossy(&headless.stdout).contains("OK")
        || server.requests().is_empty()
    {
        return Err(Error::msg("DSH local OpenAI fixture validation failed"));
    }
    Ok(())
}

pub fn install(paths: &HarnessPaths, _cfg: &WorkspaceConfig) -> Result<()> {
    let _lock = FileLock::acquire(&paths.lock_file("install-dsh"))?;
    let info = npm_package_info(DSH_PACKAGE, "latest")?;
    let version = info
        .get("version")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::msg("DSH npm metadata missing version"))?
        .to_string();

    let root = paths.install_root(HARNESS_NAME);
    if let Some(cur) = current_receipt(&root)
        && cur.version == version && current_binary(&root, HARNESS_NAME).is_ok() {
            println!("DSH already includes {version}");
            return Ok(());
        }

    let stage = create_stage_dir(&root)?;
    let spec = format!("{DSH_PACKAGE}@{version}");
    println!("Installing {spec}...");
    if let Err(err) = npm_install_into(&stage, &[spec], &["--ignore-scripts"]) {
        let _ = fs::remove_dir_all(&stage);
        return Err(err);
    }

    let helper = stage.join(DSH_SPAWN_HELPER_REL);
    if helper.is_file()
        && let Some(node) = which("node") {
            let _ = Command::new(node).arg(&helper).status();
        }

    let bin = stage.join(DSH_BINARY_REL);
    if !bin.is_file() {
        let _ = fs::remove_dir_all(&stage);
        return Err(Error::msg(format!("DSH install missing {DSH_BINARY_REL}")));
    }
    chmod_executable(&bin)?;

    println!("Validating DSH against local OpenAI fixture...");
    if let Err(err) = validate_candidate(&bin, &version, paths) {
        let _ = fs::remove_dir_all(&stage);
        return Err(err);
    }

    let receipt = Receipt {
        version: version.clone(),
        source: Some("npm".into()),
        integrity: info
            .get("dist")
            .and_then(|d| d.get("integrity"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        binary: DSH_BINARY_REL.into(),
        installed_at: now_secs(),
        validation: Some("local-openai-fixture".into()),
        ..Default::default()
    };
    activate(&root, &stage, &receipt)?;
    println!("DSH {version} verified and activated");
    Ok(())
}

pub fn run(raw_args: &[String]) -> Result<i32> {
    let args = if raw_args.first().map(|s| s.as_str()) == Some("--") {
        &raw_args[1..]
    } else {
        raw_args
    };

    if args == ["--orca-models-json"] {
        let ctx = LaunchContext::load(HARNESS_NAME, &[], false, false)?;
        let models = ctx.discover(false)?.generation_models();
        let home = ctx.paths.harness_home(HARNESS_NAME);
        let current = native_selection(&home);
        let payload = build_orca_picker_payload(
            &models,
            current.as_deref(),
            |id| serde_json::to_string(&json!([DSH_PROVIDER, id])).unwrap_or_default(),
            true,
        );
        println!("{}", serde_json::to_string(&payload)?);
        return Ok(0);
    }

    if let Some(code) = handle_common_subcommand(HARNESS_NAME, args, install)? {
        return Ok(code);
    }

    let ctx = LaunchContext::load(HARNESS_NAME, args, true, false)?;
    let home = ctx.paths.harness_home(HARNESS_NAME);
    ensure_private_dir(&home)?;
    let bin = current_binary(&ctx.paths.install_root(HARNESS_NAME), HARNESS_NAME)?;
    let node = which("node").ok_or_else(|| Error::msg("Node.js is required to run DSH"))?;

    let mut passthrough = ctx.flags.passthrough.clone();
    let is_dump = passthrough
        .iter()
        .any(|a| matches!(a.as_str(), "--dump-config" | "--dump-default-config" | "--dump-config-schema"));
    if is_meta_flag(&passthrough) || is_dump || passthrough.first().map(|s| s.as_str()) == Some("plugin") {
        let env = build_env(&current_env(), &home, None, &ctx.cloud, &ctx.paths)?;
        let mut node_args = vec![bin.display().to_string()];
        node_args.extend(passthrough);
        return exec_replace(&node, &node_args, &env);
    }

    if passthrough.is_empty() || passthrough == ["."] {
        passthrough = vec!["web".into()];
    }

    let auth = resolve_auth(&ctx.endpoint, &ctx.paths)?;
    let mut models = ctx.discover(true)?.generation_models();

    let explicit_clean: Option<String> = ctx.flags.model.as_deref().map(|raw| {
        if raw.starts_with('[')
            && let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw)
                && arr.len() == 2
                    && let Some(mid) = arr[1].as_str() {
                        return mid.to_string();
                    }
        raw.to_string()
    });

    let saved = native_selection(&home);
    let selected = select_model(
        &mut models,
        saved.as_deref(),
        explicit_clean.as_deref(),
        ctx.flags.pick_model,
        ctx.flags.allow_unknown_model,
        &ctx.config.defaults,
        &ctx.config.model_overrides,
    )?;

    let chosen = models.iter().find(|m| m.id == selected);
    let resolved_eff = resolve_effort(
        ctx.flags.effort.as_deref(),
        chosen.and_then(|m| m.reasoning.as_ref()),
        &selected,
    )?
    .or_else(|| {
        if explicit_clean.is_none() {
            native_effort(&home)
        } else {
            None
        }
    });

    configure(
        &home,
        &models,
        Some(&selected),
        resolved_eff.as_deref(),
        &ctx.endpoint,
        &ctx.cloud,
    )?;

    let env = build_env(
        &current_env(),
        &home,
        Some(auth.client_key()),
        &ctx.cloud,
        &ctx.paths,
    )?;
    let mut node_args = vec![bin.display().to_string()];
    node_args.extend(passthrough);
    exec_replace(&node, &node_args, &env)
}
