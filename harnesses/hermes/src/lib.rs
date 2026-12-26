//! Hermes Agent (`NousResearch/hermes-agent`) — isolated, endpoint-agnostic harness
//! with uniform opt-in cloud provider policy (local-only by default).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use harness_core::auth::resolve_auth;
use harness_core::cloud::{canonical_provider, CloudPolicy};
use harness_core::config::{EndpointConfig, WorkspaceConfig};
use harness_core::contract::{
    build_orca_picker_payload, handle_common_subcommand, select_model, LaunchContext,
};
use harness_core::discovery::ModelInfo;
use harness_core::fixture::{FixtureConfig, FixtureServer};
use harness_core::flags::is_meta_flag;
use harness_core::http_client::get_json_follow;
use harness_core::installer::{
    activate, create_stage_dir, current_binary, current_dir, current_receipt, now_secs, Receipt,
};
use harness_core::paths::HarnessPaths;
use harness_core::platform::{
    atomic_write_str, current_env, ensure_private_dir, exec_replace, which, FileLock,
};
use harness_core::privacy::build_private_env;
use harness_core::reasoning::resolve_effort;
use harness_core::{Error, Result};
use serde_json::{json, Value};

pub const HARNESS_NAME: &str = "hermes";
pub const HERMES_LOCAL_PROVIDER: &str = "custom:llm";
const RELEASES_API: &str = "https://api.github.com/repos/NousResearch/hermes-agent/releases/latest";
const REPO_URL: &str = "https://github.com/NousResearch/hermes-agent.git";

pub fn parse_model_spec(raw: &str) -> (Option<String>, String) {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("custom:llm:") {
        return (Some(HERMES_LOCAL_PROVIDER.into()), rest.trim().to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("custom:") {
        return (Some(HERMES_LOCAL_PROVIDER.into()), rest.trim().to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("llm:") {
        return (Some(HERMES_LOCAL_PROVIDER.into()), rest.trim().to_string());
    }
    if let Some((prefix, rest)) = trimmed.split_once(':') {
        let lower = prefix.to_ascii_lowercase();
        let canonical = canonical_provider(&lower);
        if harness_core::cloud::find_spec(&canonical).is_some() {
            return (Some(canonical), rest.trim().to_string());
        }
    }
    (None, trimmed.to_string())
}

pub fn native_provider_and_model(home: &Path) -> (Option<String>, Option<String>) {
    let Ok(text) = fs::read_to_string(home.join("config.yaml")) else {
        return (None, None);
    };
    let Ok(val) = serde_yaml_ng::from_str::<Value>(&text) else {
        return (None, None);
    };
    let Some(model_cfg) = val.get("model").and_then(|v| v.as_object()) else {
        return (None, None);
    };
    let default = model_cfg
        .get("default")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let prov = model_cfg
        .get("provider")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    (prov, default)
}

pub fn native_selection(home: &Path) -> Option<String> {
    let (prov, model) = native_provider_and_model(home);
    let model = model?;
    match prov.as_deref() {
        None | Some("" | "custom" | "custom:llm" | "llm") => Some(model),
        Some(p) => Some(format!("{p}:{model}")),
    }
}

fn to_hermes_provider(canonical: &str) -> String {
    if canonical == HERMES_LOCAL_PROVIDER || canonical == "custom" || canonical == "llm" {
        return HERMES_LOCAL_PROVIDER.to_string();
    }
    if let Some(spec) = harness_core::cloud::find_spec(canonical)
        && let Some(first) = spec.hermes_ids.first() {
            return (*first).to_string();
        }
    canonical.to_string()
}

pub fn configure(
    home: &Path,
    models: &[ModelInfo],
    selected: Option<&str>,
    provider_override: Option<&str>,
    effort: Option<&str>,
    endpoint: &EndpointConfig,
    cloud: &CloudPolicy,
) -> Result<()> {
    ensure_private_dir(home)?;
    let cfg_path = home.join("config.yaml");
    let mut data: Value = if cfg_path.is_file() {
        serde_yaml_ng::from_str(&fs::read_to_string(&cfg_path)?).unwrap_or_else(|_| json!({}))
    } else {
        json!({})
    };

    let (existing_prov, existing_model) = native_provider_and_model(home);
    let (parsed_prov, parsed_model) = match selected {
        Some(s) => {
            let (p, m) = parse_model_spec(s);
            (p, Some(m))
        }
        None => (None, None),
    };

    let target_prov = provider_override
        .map(|p| {
            let lower = p.trim().to_ascii_lowercase();
            if matches!(lower.as_str(), "custom" | "custom:llm" | "llm") {
                HERMES_LOCAL_PROVIDER.to_string()
            } else {
                canonical_provider(&lower)
            }
        })
        .or(parsed_prov)
        .or_else(|| {
            existing_prov.clone().filter(|p| {
                p == HERMES_LOCAL_PROVIDER || (!cloud.is_local_only() && cloud.allows(p))
            })
        })
        .unwrap_or_else(|| HERMES_LOCAL_PROVIDER.to_string());

    if target_prov != HERMES_LOCAL_PROVIDER && !cloud.allows(&target_prov) {
        return Err(Error::msg(format!(
            "Cloud provider '{target_prov}' is disabled. Opt in via [cloud] / [harnesses.hermes.cloud] or --allow-cloud {target_prov}."
        )));
    }

    let target_model = parsed_model
        .or(existing_model)
        .or_else(|| models.first().map(|m| m.id.clone()))
        .unwrap_or_default();

    let mut llm_models_map = serde_json::Map::new();
    for m in models {
        llm_models_map.insert(m.id.clone(), json!({"context_length": m.context_window}));
    }

    let base_url = endpoint.normalized_base_url();
    let default_local = if target_prov == HERMES_LOCAL_PROVIDER && !target_model.is_empty() {
        target_model.clone()
    } else {
        models.first().map(|m| m.id.clone()).unwrap_or_default()
    };

    let mut llm_provider_cfg = json!({
        "name": format!("LLM Endpoint ({})", endpoint.name),
        "api": base_url,
        "key_env": "LLM_GATEWAY_API_KEY",
        "discover_models": false,
    });
    if !default_local.is_empty() {
        llm_provider_cfg["default_model"] = json!(default_local);
    }
    if !llm_models_map.is_empty() {
        llm_provider_cfg["models"] = Value::Object(llm_models_map);
    }

    let obj = data
        .as_object_mut()
        .ok_or_else(|| Error::msg("Invalid hermes config.yaml"))?;

    if target_prov == HERMES_LOCAL_PROVIDER {
        if let Some(lvl) = effort
            && !lvl.is_empty() && lvl != "default" {
                llm_provider_cfg["extra_body"] = json!({"reasoning_effort": lvl});
            }
        obj.insert(
            "model".into(),
            json!({
                "default": target_model,
                "provider": HERMES_LOCAL_PROVIDER,
                "base_url": base_url,
                "api_key": "${LLM_GATEWAY_API_KEY}",
            }),
        );
        obj.entry("agent")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .map(|a| a.insert("reasoning_effort".into(), json!("")));
    } else {
        obj.insert(
            "model".into(),
            json!({
                "default": target_model,
                "provider": to_hermes_provider(&target_prov),
            }),
        );
        if let Some(lvl) = effort {
            obj.entry("agent")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .map(|a| a.insert("reasoning_effort".into(), json!(lvl)));
        }
    }

    obj.insert("providers".into(), json!({"llm": llm_provider_cfg}));
    obj.insert("custom_providers".into(), json!([]));
    obj.insert("fallback_providers".into(), json!([]));
    obj.insert("credential_pool_strategies".into(), json!({}));
    obj.insert(
        "model_catalog".into(),
        json!({"enabled": false, "url": "", "ttl_hours": 1, "providers": {}}),
    );
    obj.insert(
        "telemetry".into(),
        json!({"shared_metrics": {"enabled": false, "send": false}}),
    );
    obj.entry("updates")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .map(|u| u.insert("check".into(), json!(false)));

    let rendered = serde_yaml_ng::to_string(&data)
        .map_err(|e| Error::msg(format!("Failed serializing hermes config.yaml: {e}")))?;
    atomic_write_str(&cfg_path, &rendered, 0o600)?;
    Ok(())
}

pub fn build_env(
    inherited: &BTreeMap<String, String>,
    home: &Path,
    state_dir: Option<&Path>,
    api_key: Option<&str>,
    cloud: &CloudPolicy,
    paths: &HarnessPaths,
) -> Result<BTreeMap<String, String>> {
    let mut env = build_private_env(
        HARNESS_NAME,
        inherited,
        cloud,
        paths,
        &["HERMES_", "CUSTOM_BASE_URL", "CUSTOM_API_KEY"],
    )?;
    env.insert("HERMES_HOME".into(), home.display().to_string());
    if let Some(sd) = state_dir {
        env.insert("HERMES_INSTALL_STATE_DIR".into(), sd.display().to_string());
    }
    if let Some(k) = api_key {
        env.insert("LLM_GATEWAY_API_KEY".into(), k.to_string());
    }
    Ok(env)
}

fn hermes_venv_bin(venv: &Path, name: &str) -> PathBuf {
    if cfg!(windows) {
        venv.join("Scripts").join(format!("{name}.exe"))
    } else {
        venv.join("bin").join(name)
    }
}

fn validate_candidate(stage: &Path, expected_tag: &str, paths: &HarnessPaths) -> Result<()> {
    let venv = stage.join("venv");
    let hermes_bin = hermes_venv_bin(&venv, "hermes");
    let state_dir = stage.join("state");
    if !hermes_bin.is_file() {
        return Err(Error::msg("Hermes candidate is missing venv hermes binary"));
    }

    let server = FixtureServer::start(FixtureConfig::openai(
        "fixture-model",
        Some("fixture-not-a-secret".into()),
    ))?;
    let tmp = tempfile::Builder::new().prefix("hermes-check-").tempdir()?;
    let home = tmp.path().join("hermes-home");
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
        None,
        &ep,
        &CloudPolicy::default(),
    )?;
    let env = build_env(
        &current_env(),
        &home,
        Some(&state_dir),
        Some("fixture-not-a-secret"),
        &CloudPolicy::default(),
        paths,
    )?;

    let ver = Command::new(&hermes_bin)
        .arg("--version")
        .current_dir(tmp.path())
        .env_clear()
        .envs(&env)
        .output()?;
    let expected = expected_tag.trim_start_matches('v');
    if !ver.status.success() || !String::from_utf8_lossy(&ver.stdout).contains(expected) {
        return Err(Error::msg("Hermes candidate reported unexpected version"));
    }

    let chat = Command::new(&hermes_bin)
        .args(["chat", "-q", "Reply OK.", "--yolo", "--ignore-rules"])
        .current_dir(tmp.path())
        .env_clear()
        .envs(&env)
        .output()?;
    if !chat.status.success()
        || !String::from_utf8_lossy(&chat.stdout).contains("OK")
        || server.requests().is_empty()
    {
        return Err(Error::msg("Hermes local OpenAI fixture validation failed"));
    }
    Ok(())
}

pub fn install(paths: &HarnessPaths, cfg: &WorkspaceConfig) -> Result<()> {
    let _lock = FileLock::acquire(&paths.lock_file("install-hermes"))?;
    let uv = which("uv").ok_or_else(|| {
        Error::msg("`uv` is required to install Hermes (hermes-agent is a Python app). Install uv first.")
    })?;
    let git = which("git").ok_or_else(|| Error::msg("`git` is required to install Hermes"))?;

    let release = get_json_follow(RELEASES_API, 30)?;
    let tag = release
        .get("tag_name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::msg("Hermes release metadata is missing tag_name"))?
        .to_string();
    let version = tag.trim_start_matches('v').to_string();

    let root = paths.install_root(HARNESS_NAME);
    if let Some(cur) = current_receipt(&root)
        && cur.tag.as_deref() == Some(&tag) && current_binary(&root, HARNESS_NAME).is_ok() {
            println!("Hermes already includes {tag}");
            return Ok(());
        }

    let stage = create_stage_dir(&root)?;
    let repo_dir = stage.join("repo");
    let venv_dir = stage.join("venv");
    let state_dir = stage.join("state");
    ensure_private_dir(&state_dir)?;

    let py_ver = cfg
        .harnesses
        .get(HARNESS_NAME)
        .and_then(|h| h.python_version.as_deref());

    let res = (|| -> Result<()> {
        println!("Cloning Hermes {tag}...");
        let mut clone_cmd = Command::new(&git);
        harness_core::privacy::installer_ca(&mut clone_cmd, paths, "GIT_SSL_CAINFO")?;
        let clone = clone_cmd
            .args([
                "clone",
                "--depth",
                "1",
                "--branch",
                &tag,
                REPO_URL,
                &repo_dir.display().to_string(),
            ])
            .status()?;
        if !clone.success() {
            return Err(Error::msg("git clone of hermes-agent failed"));
        }

        println!(
            "Syncing Hermes Python ({}) environment via uv...",
            py_ver.unwrap_or("upstream default")
        );
        let mut sync_cmd = Command::new(&uv);
        harness_core::privacy::installer_ca(&mut sync_cmd, paths, "SSL_CERT_FILE")?;
        sync_cmd
            .args(["sync", "--frozen", "--no-dev", "--extra", "all"])
            .current_dir(&repo_dir)
            .env("UV_PROJECT_ENVIRONMENT", &venv_dir);
        if let Some(ver) = py_ver {
            sync_cmd.args(["--python", ver]).env("UV_PYTHON", ver);
        }
        let sync = sync_cmd.status()?;
        if !sync.success() {
            return Err(Error::msg("uv sync for hermes-agent failed"));
        }

        println!("Validating Hermes against local OpenAI fixture...");
        validate_candidate(&stage, &tag, paths)?;
        Ok(())
    })();

    if let Err(err) = res {
        let _ = fs::remove_dir_all(&stage);
        return Err(err);
    }

    let rel_bin = if cfg!(windows) {
        "venv/Scripts/hermes.exe"
    } else {
        "venv/bin/hermes"
    };
    let receipt = Receipt {
        version,
        tag: Some(tag.clone()),
        source: Some(REPO_URL.into()),
        binary: rel_bin.into(),
        installed_at: now_secs(),
        validation: Some("local-openai-fixture".into()),
        ..Default::default()
    };
    activate(&root, &stage, &receipt)?;
    println!("Hermes {tag} verified and activated");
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
            |id| format!("custom:{id}"),
            true,
        );
        println!("{}", serde_json::to_string(&payload)?);
        return Ok(0);
    }

    if let Some(code) = handle_common_subcommand(HARNESS_NAME, args, install)? {
        return Ok(code);
    }

    let ctx = LaunchContext::load(HARNESS_NAME, args, true, true)?;
    let home = ctx.paths.harness_home(HARNESS_NAME);
    ensure_private_dir(&home)?;
    let install_root = ctx.paths.install_root(HARNESS_NAME);
    let executable = current_binary(&install_root, HARNESS_NAME)?;
    let state_dir = current_dir(&install_root).map(|d| d.join("state"));
    let auth = resolve_auth(&ctx.endpoint, &ctx.paths)?;

    let sub = ctx
        .flags
        .passthrough
        .first()
        .filter(|a| !a.starts_with('-'))
        .map(|s| s.as_str())
        .unwrap_or("");
    let non_inf = matches!(
        sub,
        "auth"
            | "config"
            | "cron"
            | "doctor"
            | "help"
            | "hooks"
            | "login"
            | "logout"
            | "mcp"
            | "memory"
            | "model"
            | "plugins"
            | "pm"
            | "profile"
            | "sessions"
            | "setup"
            | "skills"
            | "status"
            | "tools"
            | "uninstall"
            | "version"
    );
    if is_meta_flag(&ctx.flags.passthrough) || non_inf {
        let env = build_env(
            &current_env(),
            &home,
            state_dir.as_deref(),
            Some(auth.client_key()),
            &ctx.cloud,
            &ctx.paths,
        )?;
        return exec_replace(&executable, &ctx.flags.passthrough, &env);
    }

    let requested_provider = ctx.flags.provider.as_deref();
    let parsed_spec = ctx.flags.model.as_deref().map(parse_model_spec);
    let is_cloud_launch = requested_provider
        .map(|p| !matches!(p.to_ascii_lowercase().as_str(), "custom" | "custom:llm" | "llm"))
        .unwrap_or(false)
        || parsed_spec
            .as_ref()
            .and_then(|(p, _)| p.as_deref())
            .map(|p| p != HERMES_LOCAL_PROVIDER)
            .unwrap_or(false);

    let mut models = match ctx.discover(true) {
        Ok(cat) => cat.generation_models(),
        Err(_) if is_cloud_launch => Vec::new(),
        Err(err) => return Err(err),
    };

    let selected = if is_cloud_launch {
        ctx.flags.model.clone()
    } else {
        let explicit_bare = parsed_spec.as_ref().map(|(_, m)| m.as_str());
        let saved = native_selection(&home);
        let sel = select_model(
            &mut models,
            saved.as_deref(),
            explicit_bare,
            ctx.flags.pick_model,
            ctx.flags.allow_unknown_model,
            &ctx.config.defaults,
            &ctx.config.model_overrides,
        )?;
        Some(sel)
    };

    let chosen = selected
        .as_deref()
        .and_then(|s| models.iter().find(|m| m.id == s));
    let resolved_eff = if let Some(ref sel) = selected {
        resolve_effort(
            ctx.flags.effort.as_deref(),
            chosen.and_then(|m| m.reasoning.as_ref()),
            sel,
        )?
    } else {
        ctx.flags.effort.clone()
    };

    configure(
        &home,
        &models,
        selected.as_deref(),
        requested_provider,
        resolved_eff.as_deref(),
        &ctx.endpoint,
        &ctx.cloud,
    )?;

    let mut final_args = ctx.flags.passthrough.clone();
    if ctx.flags.model.is_some() || ctx.flags.provider.is_some() {
        let pos = if final_args.first().map(|s| s.as_str()) == Some("chat") {
            1
        } else {
            0
        };
        let mut flags_to_insert = Vec::new();
        if let Some(p) = requested_provider {
            flags_to_insert.push("--provider".into());
            flags_to_insert.push(to_hermes_provider(&canonical_provider(p)));
        }
        if let Some(ref sel) = selected {
            let (_, bare) = parse_model_spec(sel);
            if !bare.is_empty() {
                flags_to_insert.push("--model".into());
                flags_to_insert.push(bare);
            }
        }
        for (offset, item) in flags_to_insert.into_iter().enumerate() {
            final_args.insert(pos + offset, item);
        }
    }

    let env = build_env(
        &current_env(),
        &home,
        state_dir.as_deref(),
        Some(auth.client_key()),
        &ctx.cloud,
        &ctx.paths,
    )?;
    exec_replace(&executable, &final_args, &env)
}
