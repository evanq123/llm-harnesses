//! Oh My Pi (`omp`) — isolated, cross-platform, endpoint-agnostic harness.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use harness_core::auth::resolve_auth;
use harness_core::cloud::CloudPolicy;
use harness_core::config::{EndpointConfig, WorkspaceConfig};
use harness_core::contract::{handle_common_subcommand, select_model, LaunchContext};
use harness_core::discovery::ModelInfo;
use harness_core::fixture::{FixtureConfig, FixtureServer};
use harness_core::flags::is_meta_flag;
use harness_core::http_client::get_json_follow;
use harness_core::installer::{
    activate, create_stage_dir, current_binary, current_receipt, download_resumable, now_secs,
    sha256_file, Receipt,
};
use harness_core::paths::HarnessPaths;
use harness_core::platform::{
    atomic_write_str, chmod_executable, current_env, ensure_private_dir, exec_replace,
    verify_executable_magic, FileLock, Platform,
};
use harness_core::privacy::build_private_env;
use harness_core::reasoning::{resolve_effort, to_thinking_tier, ReasoningProfile};
use harness_core::{Error, Result};
use serde_json::{json, Value};

pub const HARNESS_NAME: &str = "omp";
pub const OMP_PROVIDER: &str = "llm";
const RELEASES_API: &str = "https://api.github.com/repos/can1357/oh-my-pi/releases/latest";

fn strip_provider(model_id: &str) -> &str {
    model_id
        .trim()
        .strip_prefix("llm/")
        .unwrap_or(model_id.trim())
}

pub fn native_selection(home: &Path) -> Option<String> {
    let text = fs::read_to_string(home.join("config.yml")).ok()?;
    let val: Value = serde_yaml_ng::from_str(&text).ok()?;
    let raw = val.get("modelRoles")?.get("default")?.as_str()?;
    let bare = strip_provider(raw.strip_suffix(":off").unwrap_or(raw));
    (!bare.is_empty()).then(|| bare.to_string())
}

fn thinking_config(profile: &ReasoningProfile) -> Option<Value> {
    let mut effort_map = serde_json::Map::new();
    if profile.options.contains_key("thinking") && !profile.options.contains_key("high") {
        effort_map.insert("high".into(), json!("thinking"));
    }
    let efforts: Vec<String> = ["minimal", "low", "medium", "high", "xhigh", "max"]
        .iter()
        .filter(|t| profile.options.contains_key(**t) || effort_map.contains_key(**t))
        .map(|s| (*s).to_string())
        .collect();
    if efforts.is_empty() {
        return None;
    }
    let mut obj = json!({
        "mode": "effort",
        "efforts": efforts,
        "requiresEffort": !profile.has_disable(),
    });
    if let Some(ref def) = profile.default {
        let mapped = to_thinking_tier(def);
        if efforts.contains(&mapped) {
            obj["defaultLevel"] = json!(mapped);
        }
    }
    if !effort_map.is_empty() {
        obj["effortMap"] = Value::Object(effort_map);
    }
    Some(obj)
}

fn model_selector(model: &ModelInfo) -> String {
    let mut sel = format!("{OMP_PROVIDER}/{}", model.id);
    if model
        .reasoning
        .as_ref()
        .and_then(|r| r.default.as_deref())
        == Some("none")
    {
        sel.push_str(":off");
    }
    sel
}

pub fn configure(
    home: &Path,
    models: &[ModelInfo],
    selected: Option<&str>,
    endpoint: &EndpointConfig,
    cloud: &CloudPolicy,
) -> Result<()> {
    ensure_private_dir(home)?;
    let mut entries = Vec::with_capacity(models.len());
    for m in models {
        let thinking = m.reasoning.as_ref().and_then(thinking_config);
        let modalities: Vec<&str> = m
            .input_modalities
            .iter()
            .filter(|x| matches!(x.as_str(), "text" | "image"))
            .map(|s| s.as_str())
            .collect();
        let mut entry = json!({
            "id": m.id,
            "name": m.name,
            "contextWindow": m.context_window,
            "maxTokens": m.max_output_tokens,
            "reasoning": thinking.is_some(),
            "input": if modalities.is_empty() { vec!["text"] } else { modalities },
            "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0},
        });
        if let Some(t) = thinking {
            entry["thinking"] = t;
        }
        entries.push(entry);
    }

    let models_doc = json!({
        "providers": {
            OMP_PROVIDER: {
                "baseUrl": endpoint.normalized_base_url(),
                "apiKey": "LLM_GATEWAY_API_KEY",
                "api": "openai-completions",
                "compat": {
                    "supportsDeveloperRole": endpoint.compat.developer_role,
                    "supportsReasoningEffort": true,
                    "supportsUsageInStreaming": true,
                    "reasoningDisableMode": "none-effort",
                },
                "models": entries,
            }
        }
    });
    let models_yaml = serde_yaml_ng::to_string(&models_doc)
        .map_err(|e| Error::msg(format!("Failed serializing OMP models.yml: {e}")))?;
    atomic_write_str(&home.join("models.yml"), &models_yaml, 0o600)?;

    let cfg_path = home.join("config.yml");
    let mut cfg: Value = if cfg_path.is_file() {
        serde_yaml_ng::from_str(&fs::read_to_string(&cfg_path)?).unwrap_or_else(|_| json!({}))
    } else {
        json!({})
    };
    let obj = cfg
        .as_object_mut()
        .ok_or_else(|| Error::msg("Invalid OMP config.yml"))?;

    obj.insert("setupVersion".into(), json!(1));
    obj.insert("startup".into(), json!({"checkUpdate": false}));
    obj.insert("update".into(), json!({"auto": false}));
    obj.insert("marketplace".into(), json!({"autoUpdate": "off"}));
    obj.insert("usage".into(), json!({"refreshInterval": "off"}));
    obj.insert("telemetry".into(), json!({"otlpExportEnabled": false}));
    obj.insert("retry".into(), json!({"modelFallback": false}));
    obj.insert("providers".into(), json!({"webKeyless": false}));
    obj.insert(
        "models".into(),
        json!({
            "offline": cloud.is_local_only(),
            "noJudge": true,
            "noSpotlight": true,
        }),
    );

    let saved = native_selection(home);
    let chosen_model = selected
        .map(strip_provider)
        .and_then(|id| models.iter().find(|m| m.id == id))
        .or_else(|| {
            saved
                .as_deref()
                .and_then(|id| models.iter().find(|m| m.id == id))
        })
        .or_else(|| models.first());

    let roles = obj
        .entry("modelRoles")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| Error::msg("Invalid modelRoles in OMP config.yml"))?;

    if cloud.is_local_only() {
        roles.retain(|_, v| {
            v.as_str()
                .map(|s| s.starts_with(&format!("{OMP_PROVIDER}/")))
                .unwrap_or(false)
        });
    }
    if let Some(m) = chosen_model {
        roles.insert("default".into(), json!(model_selector(m)));
    }

    let cfg_yaml = serde_yaml_ng::to_string(&cfg)
        .map_err(|e| Error::msg(format!("Failed serializing OMP config.yml: {e}")))?;
    atomic_write_str(&cfg_path, &cfg_yaml, 0o600)?;
    Ok(())
}

pub fn build_env(
    inherited: &BTreeMap<String, String>,
    home: &Path,
    api_key: &str,
    cloud: &CloudPolicy,
    paths: &HarnessPaths,
) -> Result<BTreeMap<String, String>> {
    let mut env = build_private_env(HARNESS_NAME, inherited, cloud, paths, &["OMP_PROFILE"])?;
    env.insert("PI_CODING_AGENT_DIR".into(), home.display().to_string());
    env.insert("LLM_GATEWAY_API_KEY".into(), api_key.to_string());
    Ok(env)
}

fn validate_candidate(binary: &Path, expected_version: &str, paths: &HarnessPaths) -> Result<()> {
    let server = FixtureServer::start(FixtureConfig::openai(
        "fixture-model",
        Some("fixture-not-a-secret".into()),
    ))?;
    let tmp = tempfile::Builder::new().prefix("omp-check-").tempdir()?;
    let home = tmp.path().join("omp-home");
    let ep = EndpointConfig {
        name: "fixture".into(),
        base_url: server.base_url(),
        ..Default::default()
    };
    let model = ModelInfo::synthetic("fixture-model", &Default::default(), &[]);
    configure(&home, &[model], Some("fixture-model"), &ep, &CloudPolicy::default())?;
    let env = build_env(
        &current_env(),
        &home,
        "fixture-not-a-secret",
        &CloudPolicy::default(),
        paths,
    )?;

    let ver = Command::new(binary)
        .arg("--version")
        .current_dir(tmp.path())
        .env_clear()
        .envs(&env)
        .output()?;
    if !ver.status.success() || !String::from_utf8_lossy(&ver.stdout).contains(expected_version) {
        return Err(Error::msg("OMP candidate reported unexpected version"));
    }

    let res = Command::new(binary)
        .args([
            "-p",
            "--no-session",
            "--no-tools",
            "--offline",
            "--model",
            "llm/fixture-model",
            "Reply OK.",
        ])
        .current_dir(tmp.path())
        .env_clear()
        .envs(&env)
        .output()?;
    if !res.status.success()
        || !String::from_utf8_lossy(&res.stdout).contains("OK")
        || server.requests().is_empty()
    {
        return Err(Error::msg(
            "OMP local OpenAI fixture validation failed; existing installation preserved",
        ));
    }
    Ok(())
}

pub fn install(paths: &HarnessPaths, _cfg: &WorkspaceConfig) -> Result<()> {
    let _lock = FileLock::acquire(&paths.lock_file("install-omp"))?;
    let plat = Platform::current()?;
    let release = get_json_follow(RELEASES_API, 30)?;
    let tag = release
        .get("tag_name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::msg("OMP release is missing tag_name"))?
        .to_string();
    let version = tag.trim_start_matches('v').to_string();
    let assets = release
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or_else(|| Error::msg("OMP release is missing assets"))?;

    let mut chosen: Option<(String, String, Option<String>, Option<u64>)> = None;
    for candidate_name in plat.omp_asset_candidates() {
        if let Some(asset) = assets
            .iter()
            .find(|a| a.get("name").and_then(|v| v.as_str()) == Some(candidate_name.as_str()))
        {
            let url = asset
                .get("browser_download_url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let sha = asset
                .get("digest")
                .and_then(|v| v.as_str())
                .and_then(|d| d.strip_prefix("sha256:"))
                .map(|s| s.to_ascii_lowercase());
            let size = asset.get("size").and_then(|v| v.as_u64());
            if !url.is_empty() {
                chosen = Some((candidate_name, url, sha, size));
                break;
            }
        }
    }
    let (asset_name, url, expected_sha, expected_size) = chosen.ok_or_else(|| {
        Error::msg(format!(
            "No OMP release asset matched {:?} {:?}",
            plat.os, plat.arch
        ))
    })?;

    let root = paths.install_root(HARNESS_NAME);
    if let Some(cur) = current_receipt(&root)
        && cur.version == version && current_binary(&root, HARNESS_NAME).is_ok() {
            println!("OMP already includes v{version}");
            return Ok(());
        }

    let download = root.join("downloads").join(format!("{version}-{asset_name}"));
    println!("Downloading OMP v{version} ({asset_name})...");
    download_resumable(&url, &download, expected_size)?;

    let actual_sha = sha256_file(&download)?;
    if let Some(ref exp) = expected_sha
        && &actual_sha != exp {
            let _ = fs::remove_file(&download);
            return Err(Error::msg("OMP SHA-256 verification failed"));
        }
    verify_executable_magic(&download, plat.os)?;

    let stage = create_stage_dir(&root)?;
    let bin = stage.join(&asset_name);
    fs::copy(&download, &bin)?;
    chmod_executable(&bin)?;

    println!("Validating OMP against local OpenAI fixture...");
    if let Err(err) = validate_candidate(&bin, &version, paths) {
        let _ = fs::remove_dir_all(&stage);
        return Err(err);
    }

    let receipt = Receipt {
        version: version.clone(),
        tag: Some(tag),
        source: Some(url),
        sha256: Some(actual_sha),
        binary: asset_name,
        installed_at: now_secs(),
        validation: Some("local-openai-fixture".into()),
        ..Default::default()
    };
    activate(&root, &stage, &receipt)?;
    println!("OMP v{version} verified and activated");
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
        let saved = native_selection(&ctx.paths.harness_home(HARNESS_NAME));
        let payload = harness_core::contract::build_orca_picker_payload(
            &models,
            saved.as_deref(),
            |id| format!("{OMP_PROVIDER}/{id}"),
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
    let executable = current_binary(&ctx.paths.install_root(HARNESS_NAME), HARNESS_NAME)?;
    let auth = resolve_auth(&ctx.endpoint, &ctx.paths)?;

    let sub = ctx
        .flags
        .passthrough
        .first()
        .filter(|a| !a.starts_with('-'))
        .map(|s| s.as_str())
        .unwrap_or("");
    if is_meta_flag(&ctx.flags.passthrough) || matches!(sub, "config" | "help" | "toks" | "version") {
        let env = build_env(
            &current_env(),
            &home,
            auth.client_key(),
            &ctx.cloud,
            &ctx.paths,
        )?;
        return exec_replace(&executable, &ctx.flags.passthrough, &env);
    }
    if ctx.cloud.is_local_only() && matches!(sub, "login" | "auth-gateway") {
        return Err(Error::msg(
            "OMP cloud login is disabled in local-only mode. Opt in via [cloud] or --allow-cloud.",
        ));
    }

    if sub == "models" {
        let models = ctx.discover(false)?.generation_models();
        configure(&home, &models, None, &ctx.endpoint, &ctx.cloud)?;
        let env = build_env(
            &current_env(),
            &home,
            auth.client_key(),
            &ctx.cloud,
            &ctx.paths,
        )?;
        return exec_replace(&executable, &ctx.flags.passthrough, &env);
    }

    let mut models = ctx.discover(true)?.generation_models();
    let explicit_bare = ctx.flags.model.as_deref().map(strip_provider);
    let saved = native_selection(&home);
    let selected = select_model(
        &mut models,
        saved.as_deref(),
        explicit_bare,
        ctx.flags.pick_model,
        ctx.flags.allow_unknown_model,
        &ctx.config.defaults,
        &ctx.config.model_overrides,
    )?;

    let chosen = models.iter().find(|m| m.id == selected).cloned();
    let resolved_eff = resolve_effort(
        ctx.flags.effort.as_deref(),
        chosen.as_ref().and_then(|m| m.reasoning.as_ref()),
        &selected,
    )?;

    configure(&home, &models, Some(&selected), &ctx.endpoint, &ctx.cloud)?;

    let mut final_args = Vec::new();
    if (ctx.flags.model.is_some() || ctx.flags.pick_model)
        && let Some(ref m) = chosen {
            final_args.push("--model".into());
            final_args.push(model_selector(m));
        }
    if let Some(ref eff) = resolved_eff {
        final_args.push("--thinking".into());
        final_args.push(to_thinking_tier(eff));
    }
    if ctx.cloud.is_local_only() && !ctx.flags.passthrough.iter().any(|a| a == "--offline") {
        final_args.push("--offline".into());
    }
    final_args.extend(ctx.flags.passthrough.iter().cloned());

    let env = build_env(
        &current_env(),
        &home,
        auth.client_key(),
        &ctx.cloud,
        &ctx.paths,
    )?;
    exec_replace(&executable, &final_args, &env)
}
