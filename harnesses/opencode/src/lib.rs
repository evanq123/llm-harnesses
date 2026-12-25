//! OpenCode 2 (`@opencode/cli` v2.x) — isolated, zero-Node native installer & launcher.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use harness_core::auth::resolve_auth;
use harness_core::cloud::CloudPolicy;
use harness_core::config::{EndpointConfig, ReasoningTransport, WorkspaceConfig};
use harness_core::contract::{
    build_orca_picker_payload, handle_common_subcommand, select_model, LaunchContext,
};
use harness_core::discovery::ModelInfo;
use harness_core::fixture::{FixtureConfig, FixtureServer};
use harness_core::flags::is_meta_flag;
use harness_core::installer::{
    activate, create_stage_dir, current_binary, current_receipt, download_resumable,
    extract_tar_gz, now_secs, npm_package_info, sync_embedded_file, verify_sri, Receipt,
};
use harness_core::paths::HarnessPaths;
use harness_core::platform::{
    chmod_executable, current_env, ensure_private_dir, exec_replace, write_json_pretty, FileLock,
    Platform,
};
use harness_core::privacy::build_private_env;
use harness_core::reasoning::resolve_effort;
use harness_core::{Error, Result};
use serde_json::{json, Value};

pub const HARNESS_NAME: &str = "opencode";
const OPENCODE_PKG: &str = "@opencode/cli";
const EMBEDDED_PLUGIN_PKG: &str = include_str!("../assets/router-v2/package.json");
const EMBEDDED_PLUGIN_JS: &str = include_str!("../assets/router-v2/index.mjs");

pub fn ensure_router_plugin(paths: &HarnessPaths) -> Result<PathBuf> {
    let dir = paths.assets_dir(HARNESS_NAME).join("router-v2");
    sync_embedded_file(&dir.join("package.json"), EMBEDDED_PLUGIN_PKG, 0o644, true)?;
    sync_embedded_file(&dir.join("index.mjs"), EMBEDDED_PLUGIN_JS, 0o644, true)?;
    Ok(dir)
}

pub fn file_uri(path: &Path) -> String {
    let abs = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = abs.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}

pub fn configure(
    home: &Path,
    plugin_dir: &Path,
    catalog_file_override: Option<&Path>,
) -> Result<PathBuf> {
    ensure_private_dir(home)?;
    let cfg_path = home.join("opencode.json");
    let mut data: Value = if cfg_path.is_file() {
        serde_json::from_str(&fs::read_to_string(&cfg_path)?).unwrap_or_else(|_| json!({}))
    } else {
        json!({"$schema": "https://opencode.ai/config.json"})
    };
    let obj = data
        .as_object_mut()
        .ok_or_else(|| Error::msg("Invalid opencode.json"))?;
    obj.insert("share".into(), json!("disabled"));
    obj.insert("update".into(), json!("disable"));
    obj.entry("compaction")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .map(|c| c.insert("auto".into(), json!(true)));

    let mut plugin_opts = serde_json::Map::new();
    if let Some(cat) = catalog_file_override {
        plugin_opts.insert("catalogFile".into(), json!(cat.display().to_string()));
    }
    let plugin_uri = file_uri(plugin_dir);
    let entry = json!({
        "package": plugin_uri,
        "options": Value::Object(plugin_opts),
    });

    let mut plugins: Vec<Value> = obj
        .get("plugins")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| {
            let pkg = p
                .as_str()
                .or_else(|| p.get("package").and_then(|v| v.as_str()))
                .unwrap_or("");
            !pkg.ends_with("/router-v2") && pkg != plugin_uri
        })
        .collect();
    plugins.push(entry);
    obj.insert("plugins".into(), Value::Array(plugins));

    write_json_pretty(&cfg_path, &data, 0o600)?;
    Ok(cfg_path)
}

#[allow(clippy::too_many_arguments)]
pub fn build_env(
    inherited: &BTreeMap<String, String>,
    home: &Path,
    config_file: &Path,
    endpoint: &EndpointConfig,
    api_key: &str,
    cloud: &CloudPolicy,
    paths: &HarnessPaths,
    inline_config: Option<&Value>,
) -> Result<BTreeMap<String, String>> {
    let mut env = build_private_env(HARNESS_NAME, inherited, cloud, paths, &[])?;
    // In portable/test mode (LLM_HARNESS_HOME), isolate XDG dirs under `home`.
    // In default user mode, preserve OpenCode 2's native ~/.config/opencode & XDG dirs.
    if paths.isolated_homes {
        ensure_private_dir(&home.join("config"))?;
        ensure_private_dir(&home.join("data"))?;
        ensure_private_dir(&home.join("state"))?;
        ensure_private_dir(&home.join("cache"))?;
        env.insert("XDG_CONFIG_HOME".into(), home.join("config").display().to_string());
        env.insert("XDG_DATA_HOME".into(), home.join("data").display().to_string());
        env.insert("XDG_STATE_HOME".into(), home.join("state").display().to_string());
        env.insert("XDG_CACHE_HOME".into(), home.join("cache").display().to_string());
    }
    env.insert("OPENCODE_CONFIG".into(), config_file.display().to_string());
    if cloud.is_local_only() {
        env.insert("OPENCODE_AUTH_CONTENT".into(), "{}".into());
    }
    env.insert("LLM_GATEWAY_API_KEY".into(), api_key.to_string());
    env.insert("OPENCODE_HARNESS_ENDPOINT_NAME".into(), endpoint.name.clone());
    env.insert(
        "OPENCODE_HARNESS_DISABLE_TIMEOUTS".into(),
        if endpoint.disable_client_timeouts { "1" } else { "0" }.into(),
    );
    let transport_str = match endpoint.compat.reasoning_transport {
        ReasoningTransport::Auto => "auto",
        ReasoningTransport::OpenaiEffort => "openai-effort",
        ReasoningTransport::ChatTemplateKwargs => "chat-template-kwargs",
        ReasoningTransport::None => "none",
    };
    env.insert("OPENCODE_HARNESS_REASONING_TRANSPORT".into(), transport_str.into());
    env.insert(
        "OPENCODE_HARNESS_CLOUD_POLICY".into(),
        json!({
            "mode": cloud.mode,
            "allowed": cloud.allowed_native_ids(HARNESS_NAME),
        })
        .to_string(),
    );
    if let Ok(self_exe) = std::env::current_exe() {
        env.insert("OPENCODE_HARNESS_BIN".into(), self_exe.display().to_string());
    }
    if let Some(inline) = inline_config {
        env.insert("OPENCODE_CONFIG_CONTENT".into(), inline.to_string());
    }
    Ok(env)
}

fn validate_candidate(binary: &Path, paths: &HarnessPaths) -> Result<()> {
    let plugin_dir = ensure_router_plugin(paths)?;
    let server = FixtureServer::start(FixtureConfig::openai(
        "fixture-model",
        Some("fixture-not-a-secret".into()),
    ))?;
    let tmp = tempfile::Builder::new().prefix("opencode2-check-").tempdir()?;
    let home = tmp.path().join("home");
    let cat_path = tmp.path().join("catalog.json");
    write_json_pretty(
        &cat_path,
        &json!({
            "gateway_status": "ready",
            "gateway_url": server.base_url(),
            "models": [{
                "id": "fixture-model",
                "name": "fixture-model",
                "available": true,
                "kind": "generation",
                "context_window": 32768,
                "max_output_tokens": 4096,
                "input_modalities": ["text"]
            }]
        }),
        0o600,
    )?;

    let cfg_file = configure(&home, &plugin_dir, Some(&cat_path))?;
    let ep = EndpointConfig {
        name: "fixture".into(),
        base_url: server.base_url(),
        ..Default::default()
    };
    let inline = json!({
        "share": "disabled",
        "update": "disable",
        "model": "llm/fixture-model",
        "agents": {"title": {"model": "llm/fixture-model"}}
    });
    let fixture_paths = HarnessPaths::from_root(tmp.path());
    let env = build_env(
        &current_env(),
        &home,
        &cfg_file,
        &ep,
        "fixture-not-a-secret",
        &CloudPolicy::default(),
        &fixture_paths,
        Some(&inline),
    )?;

    let out = Command::new(binary)
        .args(["run", "--standalone", "--model", "llm/fixture-model", "Reply OK."])
        .current_dir(tmp.path())
        .env_clear()
        .envs(&env)
        .output()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() || !stdout.contains("OK") || server.requests().is_empty() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(Error::msg(format!(
            "OpenCode 2 local fixture validation failed: {}",
            stderr.chars().take(1000).collect::<String>()
        )));
    }
    Ok(())
}

/// Download and verify the native OpenCode 2 platform tarball directly from npm (zero Node/npm needed!).
pub fn install(paths: &HarnessPaths, _cfg: &WorkspaceConfig) -> Result<()> {
    let _lock = FileLock::acquire(&paths.lock_file("install-opencode"))?;
    let plat = Platform::current()?;
    let meta = npm_package_info(OPENCODE_PKG, "latest")?;
    let version = meta
        .get("version")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::msg("@opencode/cli metadata is missing version"))?
        .to_string();
    if !version.starts_with("2.") {
        return Err(Error::msg(format!(
            "Expected OpenCode v2.x from {OPENCODE_PKG}, got {version}"
        )));
    }

    let root = paths.install_root(HARNESS_NAME);
    if let Some(cur) = current_receipt(&root)
        && cur.version == version && current_binary(&root, HARNESS_NAME).is_ok() {
            println!("OpenCode 2 already includes v{version}");
            return Ok(());
        }

    let opt_deps = meta
        .get("optionalDependencies")
        .and_then(|v| v.as_object())
        .ok_or_else(|| Error::msg("@opencode/cli v2 is missing optionalDependencies"))?;

    let mut selected_pkg: Option<(String, String)> = None;
    for candidate in plat.opencode_v2_packages() {
        if let Some(dep_ver) = opt_deps.get(&candidate).and_then(|v| v.as_str()) {
            selected_pkg = Some((candidate, dep_ver.to_string()));
            break;
        }
    }
    let (pkg_name, pkg_ver) = selected_pkg.ok_or_else(|| {
        Error::msg(format!(
            "No OpenCode 2 platform package matched {:?} {:?}",
            plat.os, plat.arch
        ))
    })?;

    let plat_meta = npm_package_info(&pkg_name, &pkg_ver)?;
    let dist = plat_meta
        .get("dist")
        .ok_or_else(|| Error::msg(format!("{pkg_name}@{pkg_ver} is missing dist metadata")))?;
    let tarball_url = dist
        .get("tarball")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::msg("Platform package is missing tarball URL"))?
        .to_string();
    let integrity = dist
        .get("integrity")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::msg("Platform package is missing SRI integrity"))?
        .to_string();

    let download = root
        .join("downloads")
        .join(format!("opencode-{version}.tgz"));
    println!("Downloading OpenCode 2 v{version} ({pkg_name})...");
    download_resumable(&tarball_url, &download, None)?;
    verify_sri(&download, &integrity)?;

    let stage = create_stage_dir(&root)?;
    let unpacked = stage.join("unpacked");
    extract_tar_gz(&download, &unpacked)?;

    let bin_name = plat.exe_name("opencode");
    let src_bin = find_opencode_binary(&unpacked)?;
    let target_bin = stage.join(&bin_name);
    fs::copy(&src_bin, &target_bin)?;
    chmod_executable(&target_bin)?;
    let _ = fs::remove_dir_all(&unpacked);

    let ver_check = Command::new(&target_bin).arg("--version").output()?;
    if !ver_check.status.success() {
        let _ = fs::remove_dir_all(&stage);
        return Err(Error::msg("OpenCode 2 binary failed --version check"));
    }

    println!("Validating OpenCode 2 with embedded v2 provider plugin fixture...");
    if let Err(err) = validate_candidate(&target_bin, paths) {
        let _ = fs::remove_dir_all(&stage);
        return Err(err);
    }

    let receipt = Receipt {
        version: version.clone(),
        source: Some(tarball_url),
        integrity: Some(integrity),
        binary: bin_name,
        installed_at: now_secs(),
        validation: Some("opencode-v2-provider-plugin-fixture".into()),
        ..Default::default()
    };
    activate(&root, &stage, &receipt)?;
    println!("OpenCode 2 v{version} verified and activated");
    Ok(())
}

fn find_opencode_binary(dir: &Path) -> Result<PathBuf> {
    for candidate in [
        dir.join("package/bin/opencode"),
        dir.join("package/bin/opencode.exe"),
    ] {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(Error::msg(
        "Extracted OpenCode 2 tarball does not contain package/bin/opencode",
    ))
}

fn format_model_arg(
    raw: &str,
    effort: Option<&str>,
    models: &[ModelInfo],
    cloud: &CloudPolicy,
    allow_unknown: bool,
) -> Result<String> {
    // Allow opted-in cloud provider models (e.g. `anthropic/claude-...`) to pass through cleanly.
    if let Some((prov, _)) = raw.split_once('/')
        && prov != "llm" && !cloud.is_local_only() && cloud.allows(prov) {
            return Ok(match effort {
                Some(e) if !e.is_empty() && e != "default" => format!("{raw}#{e}"),
                _ => raw.to_string(),
            });
        }
    let stripped = raw.strip_prefix("llm/").unwrap_or(raw);
    let (mid, variant) = match stripped.split_once('#') {
        Some((m, v)) => (m, Some(v)),
        None => (stripped, None),
    };
    let found = models.iter().find(|m| m.id == mid);
    if found.is_none() && !allow_unknown {
        return Err(Error::msg(format!(
            "Model '{mid}' is unavailable on endpoint (pass --allow-unknown-model to force)"
        )));
    }
    let resolved_eff = resolve_effort(
        effort.or(variant),
        found.and_then(|m| m.reasoning.as_ref()),
        mid,
    )?;
    Ok(match resolved_eff {
        Some(lvl) if !lvl.is_empty() => format!("llm/{mid}#{lvl}"),
        _ => format!("llm/{mid}"),
    })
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
        let payload = build_orca_picker_payload(&models, None, |id| format!("llm/{id}"), false);
        println!("{}", serde_json::to_string(&payload)?);
        return Ok(0);
    }

    if let Some(code) = handle_common_subcommand(HARNESS_NAME, args, install)? {
        return Ok(code);
    }

    let ctx = LaunchContext::load(HARNESS_NAME, args, true, false)?;
    let home = ctx.paths.harness_home(HARNESS_NAME);
    let plugin_dir = ensure_router_plugin(&ctx.paths)?;
    let cfg_file = configure(&home, &plugin_dir, None)?;
    let executable = current_binary(&ctx.paths.install_root(HARNESS_NAME), HARNESS_NAME)?;

    let auth = resolve_auth(&ctx.endpoint, &ctx.paths)?;
    if is_meta_flag(&ctx.flags.passthrough) {
        let env = build_env(
            &current_env(),
            &home,
            &cfg_file,
            &ctx.endpoint,
            auth.client_key(),
            &ctx.cloud,
            &ctx.paths,
            None,
        )?;
        return exec_replace(&executable, &ctx.flags.passthrough, &env);
    }

    let mut passthrough = ctx.flags.passthrough.clone();
    let mut inline = json!({"share": "disabled", "update": "disable"});
    let mut picked_env: Option<String> = None;

    if ctx.flags.pick_model || ctx.flags.model.is_some() {
        let mut models = ctx.discover(true)?.generation_models();
        let choice = if ctx.flags.pick_model {
            let sel = select_model(
                &mut models,
                None,
                None,
                true,
                ctx.flags.allow_unknown_model,
                &ctx.config.defaults,
                &ctx.config.model_overrides,
            )?;
            picked_env = Some(sel.clone());
            format_model_arg(
                &sel,
                ctx.flags.effort.as_deref(),
                &models,
                &ctx.cloud,
                ctx.flags.allow_unknown_model,
            )?
        } else {
            format_model_arg(
                ctx.flags.model.as_deref().unwrap(),
                ctx.flags.effort.as_deref(),
                &models,
                &ctx.cloud,
                ctx.flags.allow_unknown_model,
            )?
        };

        if ctx.flags.pick_model {
            let filtered: Vec<String> = passthrough
                .into_iter()
                .filter(|a| a != "--standalone")
                .collect();
            passthrough = vec![
                "mini".into(),
                "--standalone".into(),
                "--model".into(),
                choice,
            ];
            passthrough.extend(filtered);
        } else if matches!(passthrough.first().map(|s| s.as_str()), Some("mini" | "run")) {
            passthrough.insert(1, "--model".into());
            passthrough.insert(2, choice);
        } else {
            inline["model"] = json!(choice);
            inline["agents"] = json!({
                "build": {"model": choice},
                "plan": {"model": choice}
            });
            if !passthrough.iter().any(|a| a == "--standalone")
                && passthrough.first().map(|s| s.as_str()) != Some("acp")
            {
                passthrough.insert(0, "--standalone".into());
            }
        }
    }

    let mut env = build_env(
        &current_env(),
        &home,
        &cfg_file,
        &ctx.endpoint,
        auth.client_key(),
        &ctx.cloud,
        &ctx.paths,
        Some(&inline),
    )?;
    if let Some(p) = picked_env {
        env.insert("LLM_PICKED_MODEL".into(), p);
    }

    exec_replace(&executable, &passthrough, &env)
}
