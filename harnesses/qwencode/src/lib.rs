//! Qwen Code — isolated, endpoint-agnostic harness.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use harness_core::auth::resolve_auth;
use harness_core::cloud::CloudPolicy;
use harness_core::config::{EndpointConfig, ReasoningTransport, WorkspaceConfig};
use harness_core::contract::{
    build_orca_picker_payload, handle_common_subcommand, select_model, LaunchContext,
};
use harness_core::discovery::ModelInfo;
use harness_core::flags::is_meta_flag;
use harness_core::installer::{
    activate, backup_file, create_stage_dir, current_binary, current_receipt, now_secs,
    npm_install_into, npm_package_info, Receipt,
};
use harness_core::node::Node;
use harness_core::paths::HarnessPaths;
use harness_core::platform::{
    current_env, ensure_private_dir, exec_replace, write_json_pretty, FileLock,
};
use harness_core::privacy::build_private_env;
use harness_core::reasoning::resolve_effort;
use harness_core::{Error, Result};
use serde_json::{json, Value};

pub const HARNESS_NAME: &str = "qwencode";
const QWEN_PACKAGE: &str = "@qwen-code/qwen-code";

pub fn native_selection(home: &Path) -> Option<String> {
    let text = fs::read_to_string(home.join("settings.json")).ok()?;
    let val: Value = serde_json::from_str(&text).ok()?;
    val.get("model")
        .and_then(|m| m.get("name"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn qwen_capabilities(model: &ModelInfo, endpoint: &EndpointConfig, effort: Option<&str>) -> Value {
    let has_mod = |k: &str| model.input_modalities.iter().any(|m| m == k);
    let mut generation = json!({
        "contextWindowSize": model.context_window,
        "samplingParams": {"max_tokens": model.max_output_tokens},
        "modalities": {
            "image": has_mod("image"),
            "audio": has_mod("audio"),
            "video": has_mod("video"),
            "pdf": has_mod("pdf"),
        }
    });
    if endpoint.disable_client_timeouts {
        generation["timeout"] = json!(0);
        generation["streamIdleTimeoutMs"] = json!(0);
    }

    let mut result = json!({"generationConfig": generation});
    let Some(ref profile) = model.reasoning else {
        if let Some(lvl) = effort {
            if lvl == "none" {
                result["generationConfig"]["reasoning"] = json!(false);
            } else {
                result["generationConfig"]["reasoning"] = json!({"effort": lvl});
            }
        }
        return result;
    };

    let tiers = profile.effort_tiers();
    let effective = effort
        .map(|s| s.to_string())
        .or_else(|| profile.default.clone());
    let use_chat_template = !matches!(
        endpoint.compat.reasoning_transport,
        ReasoningTransport::None | ReasoningTransport::OpenaiEffort
    );

    if !tiers.is_empty() {
        let mut controls = json!({"profile": "openai-effort", "efforts": tiers});
        if let Some(ref def) = profile.default
            && tiers.contains(def) {
                controls["defaultEffort"] = json!(def);
            }
        result["capabilities"] = json!({"reasoning": controls});
    } else if !profile.options.is_empty() {
        result["capabilities"] = json!({"reasoning": {"profile": "qwen-chat-template"}});
    }

    if let Some(lvl) = effective {
        if lvl == "minimal" {
            result["generationConfig"]["samplingParams"]["reasoning_effort"] = json!("minimal");
        } else if lvl == "none" {
            result["generationConfig"]["reasoning"] = json!(false);
        } else if lvl == "thinking" {
            result["generationConfig"]["reasoning"] = json!({});
        } else {
            result["generationConfig"]["reasoning"] = json!({"effort": lvl});
        }
        if use_chat_template
            && let Some(opt) = profile.options.get(&lvl)
                && let Some(ref kwargs) = opt.chat_template_kwargs {
                    result["generationConfig"]["samplingParams"]["chat_template_kwargs"] =
                        kwargs.clone();
                }
    }
    result
}

pub fn configure(
    home: &Path,
    models: &[ModelInfo],
    selected: Option<&str>,
    effort: Option<&str>,
    endpoint: &EndpointConfig,
    cloud: &CloudPolicy,
    paths: &HarnessPaths,
) -> Result<()> {
    ensure_private_dir(home)?;
    let settings_path = home.join("settings.json");
    let mut data: Value = if settings_path.is_file() {
        serde_json::from_str(&fs::read_to_string(&settings_path)?).unwrap_or_else(|_| json!({}))
    } else {
        json!({})
    };

    let base = endpoint.normalized_base_url();
    let mut providers = Vec::with_capacity(models.len());
    for m in models {
        let eff = if selected == Some(m.id.as_str()) {
            effort
        } else {
            None
        };
        let mut entry = json!({
            "id": m.id,
            "name": m.id,
            "baseUrl": base,
            "envKey": "LLM_GATEWAY_API_KEY",
            "wireApi": "chat-completions",
        });
        if let (Some(eobj), Some(cobj)) = (
            entry.as_object_mut(),
            qwen_capabilities(m, endpoint, eff).as_object(),
        ) {
            for (k, v) in cobj {
                eobj.insert(k.clone(), v.clone());
            }
        }
        providers.push(entry);
    }

    if cloud.is_local_only() && settings_path.is_file() {
        let has_extra = data
            .get("modelProviders")
            .and_then(|v| v.as_object())
            .map(|m| m.keys().any(|k| k != "llm"))
            .unwrap_or(false);
        if has_extra {
            backup_file(paths, "qwencode", &settings_path)?;
        }
    }

    let obj = data
        .as_object_mut()
        .ok_or_else(|| Error::msg("Invalid qwencode settings.json"))?;

    if cloud.is_local_only() {
        obj.insert("modelProviders".into(), json!({"llm": providers}));
        obj.insert("providerProtocol".into(), json!({"llm": "openai"}));
        obj.insert("security".into(), json!({"auth": {"selectedType": "openai"}}));
    } else {
        obj.entry("modelProviders")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .map(|m| m.insert("llm".into(), Value::Array(providers)));
        obj.entry("providerProtocol")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .map(|m| m.insert("llm".into(), json!("openai")));
    }

    if let Some(sel) = selected {
        obj.entry("model")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .map(|m| m.insert("name".into(), json!(sel)));
    }

    // Always keep vendor telemetry disabled.
    obj.insert("privacy".into(), json!({"usageStatisticsEnabled": false}));
    obj.entry("general")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .map(|g| g.insert("enableAutoUpdate".into(), json!(false)));
    obj.insert(
        "telemetry".into(),
        json!({
            "enabled": false,
            "logPrompts": false,
            "includeSensitiveSpanAttributes": false
        }),
    );

    write_json_pretty(&settings_path, &data, 0o600)?;
    Ok(())
}

pub fn build_env(
    inherited: &BTreeMap<String, String>,
    home: &Path,
    endpoint: &EndpointConfig,
    api_key: &str,
    cloud: &CloudPolicy,
    paths: &HarnessPaths,
) -> Result<BTreeMap<String, String>> {
    let mut env = build_private_env(HARNESS_NAME, inherited, cloud, paths, &["QWEN_"])?;
    env.insert("QWEN_HOME".into(), home.display().to_string());
    env.insert("LLM_GATEWAY_API_KEY".into(), api_key.to_string());
    if cloud.is_local_only() {
        env.insert("OPENAI_API_KEY".into(), api_key.to_string());
        env.insert("OPENAI_BASE_URL".into(), endpoint.normalized_base_url());
    }
    Ok(env)
}

pub fn install(paths: &HarnessPaths, _cfg: &WorkspaceConfig) -> Result<()> {
    let _lock = FileLock::acquire(&paths.lock_file("install-qwencode"))?;
    let info = npm_package_info(QWEN_PACKAGE, "latest")?;
    let version = info
        .get("version")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::msg("Qwen Code npm metadata missing version"))?
        .to_string();

    let root = paths.install_root(HARNESS_NAME);
    if let Some(cur) = current_receipt(&root)
        && cur.version == version && current_binary(&root, HARNESS_NAME).is_ok() {
            println!("QwenCode already includes {version}");
            return Ok(());
        }

    let runtime = Node::for_package(&info)?;
    let stage = create_stage_dir(&root)?;
    let spec = format!("{QWEN_PACKAGE}@{version}");
    println!("Installing {spec}...");
    if let Err(err) = npm_install_into(&runtime, &stage, std::slice::from_ref(&spec), &[]) {
        let _ = fs::remove_dir_all(&stage);
        return Err(err);
    }

    let rel_bin = if cfg!(windows) {
        "node_modules/.bin/qwen.cmd"
    } else {
        "node_modules/.bin/qwen"
    };
    let bin = stage.join(rel_bin);
    let check = runtime.command(&bin).arg("--help").output()?;
    if !check.status.success() {
        let _ = fs::remove_dir_all(&stage);
        return Err(Error::msg("QwenCode --help verification failed"));
    }

    let receipt = Receipt {
        version: version.clone(),
        source: Some("npm".into()),
        integrity: info
            .get("dist")
            .and_then(|d| d.get("integrity"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        binary: rel_bin.into(),
        installed_at: now_secs(),
        validation: Some("npm-help-check".into()),
        ..Default::default()
    };
    activate(&root, &stage, &receipt)?;
    println!("QwenCode {version} verified and activated");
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
            |id| format!("{id}(openai)"),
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
    let executable = current_binary(&ctx.paths.install_root(HARNESS_NAME), HARNESS_NAME)?;
    let runtime = Node::installed(&ctx.paths, HARNESS_NAME, QWEN_PACKAGE)?;
    let auth = resolve_auth(&ctx.endpoint, &ctx.paths)?;

    if is_meta_flag(&ctx.flags.passthrough) {
        let mut env = build_env(
            &current_env(),
            &home,
            &ctx.endpoint,
            auth.client_key(),
            &ctx.cloud,
            &ctx.paths,
        )?;
        runtime.apply(&mut env);
        return exec_replace(&executable, &ctx.flags.passthrough, &env);
    }

    let force_refresh = !ctx.flags.passthrough.iter().any(|a| a == "--list-models");
    let mut models = ctx.discover(force_refresh)?.generation_models();
    let explicit_clean = ctx
        .flags
        .model
        .as_deref()
        .map(|m| m.strip_suffix("(openai)").unwrap_or(m));
    let saved = native_selection(&home);
    let selected = select_model(
        &mut models,
        saved.as_deref(),
        explicit_clean,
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
    )?;

    configure(
        &home,
        &models,
        Some(&selected),
        resolved_eff.as_deref(),
        &ctx.endpoint,
        &ctx.cloud,
        &ctx.paths,
    )?;

    let mut env = build_env(
        &current_env(),
        &home,
        &ctx.endpoint,
        auth.client_key(),
        &ctx.cloud,
        &ctx.paths,
    )?;

    let mut final_args = Vec::new();
    if explicit_clean.is_some() || ctx.flags.pick_model {
        final_args.push("--model".into());
        final_args.push(selected);
    }
    final_args.extend(ctx.flags.passthrough.iter().cloned());

    runtime.apply(&mut env);
    exec_replace(&executable, &final_args, &env)
}
