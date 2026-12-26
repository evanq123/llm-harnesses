//! Pi (`@earendil-works/pi-coding-agent`) — isolated, endpoint-agnostic harness.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use harness_core::auth::resolve_auth;
use harness_core::cloud::CloudPolicy;
use harness_core::config::{EndpointConfig, WorkspaceConfig};
use harness_core::contract::{
    build_orca_picker_payload, handle_common_subcommand, select_model, LaunchContext,
};
use harness_core::discovery::ModelInfo;
use harness_core::flags::{is_meta_flag, parse_wrapper_flags};
use harness_core::installer::{
    activate, backup_file, create_stage_dir, current_binary, current_receipt, now_secs,
    npm_install_into, npm_package_info, sync_embedded_file, Receipt,
};
use harness_core::node::Node;
use harness_core::paths::HarnessPaths;
use harness_core::platform::{
    current_env, ensure_private_dir, exec_replace, write_json_pretty, FileLock,
};
use harness_core::privacy::build_private_env;
use harness_core::reasoning::{resolve_effort, to_thinking_tier};
use harness_core::{Error, Result};
use serde_json::{json, Value};

pub const HARNESS_NAME: &str = "pi";
pub const PI_PROVIDER: &str = "llm-local";
const PI_PACKAGE: &str = "@earendil-works/pi-coding-agent";

const EMBEDDED_PERM_CFG: &str = include_str!("../assets/pi-permission-system.config.json");

/// Sync the embedded Pi permission config without clobbering user edits.
pub fn sync_extensions(home: &Path) -> Result<Vec<PathBuf>> {
    let ext_root = home.join("extensions");
    ensure_private_dir(&ext_root)?;
    let perm_cfg = ext_root.join("pi-permission-system/config.json");
    if sync_embedded_file(&perm_cfg, EMBEDDED_PERM_CFG, 0o600, false)? {
        return Ok(vec![perm_cfg]);
    }
    Ok(Vec::new())
}

pub fn native_selection(home: &Path) -> Option<String> {
    let text = fs::read_to_string(home.join("settings.json")).ok()?;
    let val: Value = serde_json::from_str(&text).ok()?;
    if val.get("defaultProvider").and_then(|v| v.as_str()) == Some(PI_PROVIDER) {
        return val
            .get("defaultModel")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }
    None
}

pub fn configure(
    home: &Path,
    models: &[ModelInfo],
    endpoint: &EndpointConfig,
    cloud: &CloudPolicy,
    paths: &HarnessPaths,
    sync_bundled_extensions: bool,
) -> Result<()> {
    ensure_private_dir(home)?;
    if sync_bundled_extensions {
        sync_extensions(home)?;
    }

    let mut entries = Vec::with_capacity(models.len());
    for m in models {
        let modalities: Vec<&str> = m
            .input_modalities
            .iter()
            .filter(|x| matches!(x.as_str(), "text" | "image"))
            .map(|s| s.as_str())
            .collect();
        let has_reasoning = m
            .reasoning
            .as_ref()
            .map(|r| !r.options.is_empty())
            .unwrap_or(false);
        let mut entry = json!({
            "id": m.id,
            "name": m.id,
            "contextWindow": m.context_window,
            "maxTokens": m.max_output_tokens,
            "reasoning": has_reasoning,
            "input": if modalities.is_empty() { vec!["text"] } else { modalities },
            "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0}
        });
        if let Some(ref prof) = m.reasoning
            && !prof.options.is_empty() {
                let mut tmap = serde_json::Map::new();
                for tier in ["minimal", "low", "medium", "high", "xhigh", "max"] {
                    if prof.options.contains_key(tier) {
                        tmap.insert(tier.into(), json!(tier));
                    } else {
                        tmap.insert(tier.into(), Value::Null);
                    }
                }
                tmap.insert(
                    "off".into(),
                    if prof.options.contains_key("none") {
                        json!("none")
                    } else {
                        Value::Null
                    },
                );
                if prof.options.contains_key("thinking") && !prof.options.contains_key("high") {
                    tmap.insert("high".into(), json!("thinking"));
                }
                entry["thinkingLevelMap"] = Value::Object(tmap);
            }
        entries.push(entry);
    }

    let models_path = home.join("models.json");
    let mut data: Value = if models_path.is_file() {
        serde_json::from_str(&fs::read_to_string(&models_path)?).unwrap_or_else(|_| json!({}))
    } else {
        json!({})
    };

    let local_provider = json!({
        "api": "openai-completions",
        "baseUrl": endpoint.normalized_base_url(),
        "apiKey": "$LLM_GATEWAY_API_KEY",
        "compat": {
            "supportsDeveloperRole": endpoint.compat.developer_role,
            "supportsUsageInStreaming": true,
            "supportsReasoningEffort": true,
        },
        "models": entries,
    });

    if cloud.is_local_only() {
        if let Some(existing) = data.get("providers").and_then(|v| v.as_object())
            && existing.keys().any(|k| k != PI_PROVIDER) {
                backup_file(paths, "pi-models", &models_path)?;
            }
        data["providers"] = json!({ PI_PROVIDER: local_provider });
    } else {
        let allowed_native = cloud.allowed_native_ids(HARNESS_NAME);
        let obj = data
            .as_object_mut()
            .ok_or_else(|| Error::msg("Invalid pi models.json"))?;
        let providers = obj
            .entry("providers")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(|| Error::msg("Invalid providers object in pi models.json"))?;
        if !cloud.is_all_allowed() {
            providers.retain(|k, _| {
                k == PI_PROVIDER || allowed_native.iter().any(|a| a.eq_ignore_ascii_case(k))
            });
        }
        providers.insert(PI_PROVIDER.into(), local_provider);
    }
    write_json_pretty(&models_path, &data, 0o600)?;

    let settings_path = home.join("settings.json");
    let mut settings: Value = if settings_path.is_file() {
        serde_json::from_str(&fs::read_to_string(&settings_path)?).unwrap_or_else(|_| json!({}))
    } else {
        json!({})
    };
    let s_obj = settings
        .as_object_mut()
        .ok_or_else(|| Error::msg("Invalid pi settings.json"))?;
    s_obj.insert("enableInstallTelemetry".into(), json!(false));

    let valid_ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    let prev_prov = s_obj
        .get("defaultProvider")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let prev_model = s_obj
        .get("defaultModel")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let keep_cloud_default = !cloud.is_local_only()
        && prev_prov
            .as_deref()
            .map(|p| p != PI_PROVIDER && cloud.allows(p))
            .unwrap_or(false);

    if !keep_cloud_default && !valid_ids.is_empty() {
        let still_valid = prev_prov.as_deref() == Some(PI_PROVIDER)
            && prev_model
                .as_deref()
                .map(|m| valid_ids.contains(&m))
                .unwrap_or(false);
        if !still_valid {
            s_obj.insert("defaultProvider".into(), json!(PI_PROVIDER));
            s_obj.insert("defaultModel".into(), json!(valid_ids[0]));
        }
    }
    write_json_pretty(&settings_path, &settings, 0o600)?;
    Ok(())
}

pub fn build_env(
    inherited: &BTreeMap<String, String>,
    home: &Path,
    api_key: &str,
    cloud: &CloudPolicy,
    paths: &HarnessPaths,
) -> Result<BTreeMap<String, String>> {
    let mut env = build_private_env(HARNESS_NAME, inherited, cloud, paths, &[])?;
    // Strictly isolated from ~/.pi/agent.
    env.insert("PI_CODING_AGENT_DIR".into(), home.display().to_string());
    env.insert("LLM_GATEWAY_API_KEY".into(), api_key.to_string());
    Ok(env)
}

pub fn install(paths: &HarnessPaths, _cfg: &WorkspaceConfig) -> Result<()> {
    let _lock = FileLock::acquire(&paths.lock_file("install-pi"))?;
    let info = npm_package_info(PI_PACKAGE, "latest")?;
    let version = info
        .get("version")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::msg("Pi npm metadata missing version"))?
        .to_string();

    let root = paths.install_root(HARNESS_NAME);
    if let Some(cur) = current_receipt(&root)
        && cur.version == version && current_binary(&root, HARNESS_NAME).is_ok() {
            println!("Pi already includes {version}");
            return Ok(());
        }

    let runtime = Node::for_package(&info)?;
    let stage = create_stage_dir(&root)?;
    let spec = format!("{PI_PACKAGE}@{version}");
    println!("Installing {spec}...");
    if let Err(err) = npm_install_into(&runtime, &stage, std::slice::from_ref(&spec), &["--install-strategy=nested"]) {
        let _ = fs::remove_dir_all(&stage);
        return Err(err);
    }

    let rel_bin = format!("node_modules/{PI_PACKAGE}/dist/cli.js");
    let bin = stage.join(&rel_bin);
    if !bin.is_file() {
        let _ = fs::remove_dir_all(&stage);
        return Err(Error::msg(format!("Pi install missing {rel_bin}")));
    }

    let tmp = tempfile::Builder::new().prefix("pi-check-").tempdir()?;
    let mut check_env = build_env(
        &current_env(),
        tmp.path(),
        "fixture-key",
        &CloudPolicy::default(),
        paths,
    )?;
    runtime.apply(&mut check_env);
    let out = Command::new(&runtime.binary)
        .args([bin.to_string_lossy().as_ref(), "--version"])
        .env_clear()
        .envs(&check_env)
        .output()?;
    if !out.status.success() || !String::from_utf8_lossy(&out.stdout).contains(&version) {
        let _ = fs::remove_dir_all(&stage);
        return Err(Error::msg("Pi candidate failed --version check"));
    }

    let receipt = Receipt {
        version: version.clone(),
        source: Some("npm".into()),
        integrity: info
            .get("dist")
            .and_then(|d| d.get("integrity"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        binary: rel_bin,
        installed_at: now_secs(),
        validation: Some("npm-version-check".into()),
        ..Default::default()
    };
    activate(&root, &stage, &receipt)?;
    println!("Pi {version} verified and activated");
    Ok(())
}

fn apply_effort(args: &mut Vec<String>, raw: &str, models: &[ModelInfo], home: &Path) -> Result<()> {
    // Pi owns --model. Inspect it without removing it from the native CLI.
    let selected = parse_wrapper_flags(args, true, false)?.model
        .or_else(|| native_selection(home)).unwrap_or_default();
    let id = selected.strip_prefix(PI_PROVIDER)
        .and_then(|s| s.strip_prefix('/')).unwrap_or(&selected);
    let profile = models.iter().find(|m| m.id == id).and_then(|m| m.reasoning.as_ref());
    if let Some(level) = resolve_effort(Some(raw), profile, id)? {
        args.splice(..0, ["--thinking".to_owned(), to_thinking_tier(&level)]);
    }
    Ok(())
}

#[test]
fn effort_preserves_native_model_and_prompt() {
    for (level, expected) in [("none", "off"), ("thinking", "high"), ("medium", "medium")] {
        let mut args = vec!["--model".into(), "vendor/model".into(), "-p".into(), "hello".into()];
        apply_effort(&mut args, level, &[], Path::new(".")).unwrap();
        assert_eq!(args, ["--thinking", expected, "--model", "vendor/model", "-p", "hello"]);
    }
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
            |id| format!("{PI_PROVIDER}/{id}"),
            true,
        );
        println!("{}", serde_json::to_string(&payload)?);
        return Ok(0);
    }

    if args.first().map(|s| s.as_str()) == Some("sync-extensions") {
        let paths = HarnessPaths::resolve();
        let home = paths.harness_home(HARNESS_NAME);
        let synced = sync_extensions(&home)?;
        if synced.is_empty() {
            println!("Pi permission config already exists in {}", home.join("extensions").display());
        } else {
            for p in synced {
                println!("synced {}", p.display());
            }
        }
        return Ok(0);
    }

    if let Some(code) = handle_common_subcommand(HARNESS_NAME, args, install)? {
        return Ok(code);
    }

    let ctx = LaunchContext::load(HARNESS_NAME, args, false, false)?;
    let home = ctx.paths.harness_home(HARNESS_NAME);
    let cli_js = current_binary(&ctx.paths.install_root(HARNESS_NAME), HARNESS_NAME)?;
    let runtime = Node::installed(&ctx.paths, HARNESS_NAME, PI_PACKAGE)?;
    let auth = resolve_auth(&ctx.endpoint, &ctx.paths)?;

    let mut passthrough = ctx.flags.passthrough.clone();
    if !is_meta_flag(&passthrough) {
        let sync_ext = ctx
            .config
            .harnesses
            .get(HARNESS_NAME)
            .and_then(|h| h.sync_extensions)
            .unwrap_or(true);
        let mut models = ctx.discover(true)?.generation_models();
        configure(&home, &models, &ctx.endpoint, &ctx.cloud, &ctx.paths, sync_ext)?;
        if ctx.flags.pick_model {
            let sel = select_model(
                &mut models,
                native_selection(&home).as_deref(),
                None,
                true,
                ctx.flags.allow_unknown_model,
                &ctx.config.defaults,
                &ctx.config.model_overrides,
            )?;
            let mut next = vec![
                "--provider".into(),
                PI_PROVIDER.into(),
                "--model".into(),
                sel,
            ];
            next.extend(passthrough);
            passthrough = next;
        }
        if let Some(raw) = ctx.flags.effort.as_deref() {
            apply_effort(&mut passthrough, raw, &models, &home)?;
        }
    } else {
        ensure_private_dir(&home)?;
    }

    let mut env = build_env(
        &current_env(),
        &home,
        auth.client_key(),
        &ctx.cloud,
        &ctx.paths,
    )?;

    let mut node_args = vec![cli_js.display().to_string()];
    node_args.extend(passthrough);
    runtime.apply(&mut env);
    exec_replace(&runtime.binary, &node_args, &env)
}
