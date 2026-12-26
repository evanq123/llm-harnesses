//! OpenCodex — isolated, endpoint-agnostic OpenAI Codex harness.

pub mod mcp_router;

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
use harness_core::flags::is_meta_flag;
use harness_core::http_client::get_json_follow;
use harness_core::installer::{
    activate, create_stage_dir, current_binary, current_receipt, download_resumable,
    extract_tar_gz, extract_zip, now_secs, sha256_file, Receipt,
};
use harness_core::node::Node;
use harness_core::paths::HarnessPaths;
use harness_core::platform::{
    atomic_write_str, chmod_executable, current_env, ensure_private_dir, exec_replace,
    write_json_pretty, FileLock, Platform,
};
use harness_core::privacy::build_private_env;
use harness_core::reasoning::resolve_effort;
use harness_core::{Error, Result};
use serde_json::{json, Value};
use toml_edit::{value, DocumentMut, Item, Table};

pub const HARNESS_NAME: &str = "opencodex";
const RELEASES_API: &str = "https://api.github.com/repos/openai/codex/releases/latest";
const EMBEDDED_ACP_PKG_JSON: &str = include_str!("../assets/acp/package.json");

const ACP_PATCHES: &[(&str, &str, &str)] = &[(
    "codex-acp/dist/index.js",
    "sessionState.titleGen = this.createTitleGenerator(sessionState);",
    "sessionState.titleGen = undefined;",
)];

pub fn native_selection(home: &Path) -> Option<String> {
    let text = fs::read_to_string(home.join("config.toml")).ok()?;
    let val: toml::Value = toml::from_str(&text).ok()?;
    val.get("model")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn codex_catalog(models: &[ModelInfo]) -> Value {
    let rows: Vec<Value> = models
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let levels: Vec<Value> = m
                .reasoning
                .as_ref()
                .map(|r| {
                    r.options
                        .iter()
                        .map(|(effort, opt)| {
                            json!({
                                "effort": effort,
                                "description": opt.description.clone().unwrap_or_else(|| effort.clone())
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let default_level = m.reasoning.as_ref().and_then(|r| r.default.clone());
            let modalities: Vec<&str> = m
                .input_modalities
                .iter()
                .filter(|x| matches!(x.as_str(), "text" | "image" | "audio"))
                .map(|s| s.as_str())
                .collect();
            json!({
                "slug": m.id,
                "display_name": m.id,
                "description": m.name,
                "supported_reasoning_levels": levels,
                "default_reasoning_level": default_level,
                "shell_type": "unified_exec",
                "visibility": "list",
                "supported_in_api": true,
                "priority": i,
                "availability_nux": null,
                "upgrade": null,
                "support_verbosity": false,
                "default_verbosity": null,
                "apply_patch_tool_type": null,
                "supports_reasoning_summary_parameter": false,
                "supports_search_tool": false,
                "truncation_policy": {"mode": "tokens", "limit": 10000_u64.min(m.context_window / 4)},
                "context_window": m.context_window,
                "auto_compact_token_limit": m.context_window * 9 / 10,
                "experimental_supported_tools": [],
                "input_modalities": if modalities.is_empty() { vec!["text"] } else { modalities },
                "tool_mode": "direct",
                "include_apps_usage_instructions": false,
                "model_messages": {
                    "instructions_template": "You are OpenCodex, a coding assistant. Inspect the working directory, follow its instructions, make the requested changes, and verify your work. Use the available tools to act on the user's request. Be concise and report actual results."
                }
            })
        })
        .collect();
    json!({ "models": rows })
}

fn ensure_table<'a>(doc: &'a mut DocumentMut, path: &[&str]) -> &'a mut Table {
    let mut current = doc.as_table_mut();
    for key in path {
        if !current.contains_key(key) || !current[*key].is_table() {
            let mut t = Table::new();
            t.set_implicit(true);
            current.insert(key, Item::Table(t));
        }
        current = current[*key].as_table_mut().unwrap();
    }
    current.set_implicit(false);
    current
}

pub fn configure(
    home: &Path,
    models: &[ModelInfo],
    selected: Option<&str>,
    endpoint: &EndpointConfig,
    shell_network: bool,
) -> Result<()> {
    ensure_private_dir(home)?;
    let cfg_path = home.join("config.toml");
    let mut doc: DocumentMut = if cfg_path.is_file() {
        fs::read_to_string(&cfg_path)?
            .parse::<DocumentMut>()
            .unwrap_or_default()
    } else {
        DocumentMut::new()
    };

    let models_json_path = home.join("models.json");
    doc["model_provider"] = value("llm");
    doc["check_for_update_on_startup"] = value(false);
    doc["cli_auth_credentials_store"] = value("file");
    doc["web_search"] = value("disabled");
    doc["model_catalog_json"] = value(models_json_path.display().to_string());
    if let Some(sel) = selected {
        doc["model"] = value(sel);
    }

    let provider = ensure_table(&mut doc, &["model_providers", "llm"]);
    provider["name"] = value(format!("LLM Endpoint ({})", endpoint.name));
    provider["base_url"] = value(endpoint.normalized_base_url());
    provider["env_key"] = value("LLM_GATEWAY_API_KEY");
    provider["wire_api"] = value(endpoint.wire_api.as_codex_str());
    provider["requires_openai_auth"] = value(false);
    provider["supports_websockets"] = value(false);
    let timeout_ms = ((endpoint.generation_timeout_secs.max(1800) + 60) * 1000) as i64;
    provider["stream_idle_timeout_ms"] = value(timeout_ms);

    if shell_network {
        let sb = ensure_table(&mut doc, &["sandbox_workspace_write"]);
        sb["network_access"] = value(true);
    }

    // Reasoning defaults if the chosen model advertises an explicit profile.
    if let Some(sel) = selected
        && let Some(chosen) = models.iter().find(|m| m.id == sel)
            && let Some(ref prof) = chosen.reasoning
                && let Some(ref def) = prof.default {
                    for key in ["model_reasoning_effort", "plan_mode_reasoning_effort"] {
                        let existing = doc.get(key).and_then(|v| v.as_str()).unwrap_or("");
                        if !prof.options.contains_key(existing) {
                            doc[key] = value(def.as_str());
                        }
                    }
                }

    // Privacy & telemetry opt-outs.
    ensure_table(&mut doc, &["analytics"])["enabled"] = value(false);
    ensure_table(&mut doc, &["feedback"])["enabled"] = value(false);
    let otel = ensure_table(&mut doc, &["otel"]);
    otel["exporter"] = value("none");
    otel["trace_exporter"] = value("none");
    otel["metrics_exporter"] = value("none");
    otel["log_user_prompt"] = value(false);
    let feats = ensure_table(&mut doc, &["features"]);
    feats["plugins"] = value(false);
    feats["remote_plugin"] = value(false);
    feats["plugin_sharing"] = value(false);

    // Register our native Rust stdio MCP router (no Python, no marketplace sync).
    if let Ok(self_exe) = std::env::current_exe() {
        let mcp = ensure_table(&mut doc, &["mcp_servers", "opencodex_model_router"]);
        mcp["command"] = value(self_exe.display().to_string());
        let mut arr = toml_edit::Array::new();
        arr.push("mcp-router");
        mcp["args"] = value(arr);
        mcp["enabled"] = value(true);
    }

    write_json_pretty(&models_json_path, &codex_catalog(models), 0o600)?;
    atomic_write_str(&cfg_path, &doc.to_string(), 0o600)?;
    Ok(())
}

pub fn build_env(
    inherited: &BTreeMap<String, String>,
    home: &Path,
    api_key: Option<&str>,
    cloud: &CloudPolicy,
    paths: &HarnessPaths,
) -> Result<BTreeMap<String, String>> {
    // Always isolate CODEX_HOME from ~/.codex even when cloud providers are opted in.
    let mut env = build_private_env(HARNESS_NAME, inherited, cloud, paths, &["CODEX_"])?;
    env.insert("CODEX_HOME".into(), home.display().to_string());
    if let Some(k) = api_key {
        env.insert("LLM_GATEWAY_API_KEY".into(), k.to_string());
    }
    Ok(env)
}

/// Download the official prebuilt GitHub release binary for the current OS/arch.
pub fn install(paths: &HarnessPaths, _cfg: &WorkspaceConfig) -> Result<()> {
    let _lock = FileLock::acquire(&paths.lock_file("install-opencodex"))?;
    let plat = Platform::current()?;
    let release = get_json_follow(RELEASES_API, 30)?;
    let tag = release
        .get("tag_name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::msg("Latest Codex GitHub release is missing tag_name"))?
        .to_string();
    if release.get("prerelease").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Err(Error::msg("Latest Codex release is a prerelease"));
    }

    let root = paths.install_root(HARNESS_NAME);
    if let Some(cur) = current_receipt(&root)
        && cur.tag.as_deref() == Some(&tag) && current_binary(&root, HARNESS_NAME).is_ok() {
            println!("OpenCodex already includes {tag}");
            return Ok(());
        }

    let assets = release
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or_else(|| Error::msg("Codex release is missing assets"))?;

    let mut chosen_asset: Option<(String, String, Option<String>, Option<u64>)> = None;
    for triple in plat.codex_target_triples() {
        for suffix in [".tar.gz", ".zip", ".exe", ""] {
            let expected_exact = format!("codex-{triple}{suffix}");
            for asset in assets {
                let name = asset.get("name").and_then(|v| v.as_str()).unwrap_or("");
                if name == expected_exact {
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
                        chosen_asset = Some((name.to_string(), url, sha, size));
                        break;
                    }
                }
            }
            if chosen_asset.is_some() {
                break;
            }
        }
        if chosen_asset.is_some() {
            break;
        }
    }

    let (asset_name, url, expected_sha, expected_size) = chosen_asset.ok_or_else(|| {
        Error::msg(format!(
            "No prebuilt Codex release asset found for {:?} {:?} in {tag}. You can build from source with `opencodex build <checkout-dir>`.",
            plat.os, plat.arch
        ))
    })?;

    let download_file = root.join("downloads").join(format!("{tag}-{asset_name}"));
    println!("Downloading OpenCodex {tag} ({asset_name})...");
    download_resumable(&url, &download_file, expected_size)?;

    let actual_sha = sha256_file(&download_file)?;
    if let Some(ref exp) = expected_sha
        && &actual_sha != exp {
            let _ = fs::remove_file(&download_file);
            return Err(Error::msg(
                "OpenCodex SHA-256 verification failed; existing installation preserved",
            ));
        }

    let stage = create_stage_dir(&root)?;
    let bin_name = plat.exe_name("codex");
    let target_bin = stage.join(&bin_name);

    if asset_name.ends_with(".tar.gz") {
        let unpacked = stage.join("unpacked");
        extract_tar_gz(&download_file, &unpacked)?;
        let found = find_codex_binary(&unpacked, &bin_name)?;
        fs::copy(&found, &target_bin)?;
        let _ = fs::remove_dir_all(&unpacked);
    } else if asset_name.ends_with(".zip") {
        let unpacked = stage.join("unpacked");
        extract_zip(&download_file, &unpacked)?;
        let found = find_codex_binary(&unpacked, &bin_name)?;
        fs::copy(&found, &target_bin)?;
        let _ = fs::remove_dir_all(&unpacked);
    } else {
        fs::copy(&download_file, &target_bin)?;
    }
    chmod_executable(&target_bin)?;

    let check = Command::new(&target_bin).arg("--version").output()?;
    if !check.status.success() {
        let _ = fs::remove_dir_all(&stage);
        return Err(Error::msg("OpenCodex candidate failed --version check"));
    }

    let receipt = Receipt {
        version: tag.trim_start_matches("rust-v").to_string(),
        tag: Some(tag.clone()),
        source: Some(url),
        sha256: Some(actual_sha),
        binary: bin_name,
        installed_at: now_secs(),
        validation: Some("prebuilt-release-version-check".into()),
        ..Default::default()
    };
    activate(&root, &stage, &receipt)?;
    println!("OpenCodex {tag} verified and activated");
    Ok(())
}

fn find_codex_binary(dir: &Path, expected_name: &str) -> Result<PathBuf> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let p = entry.path();
        if p.is_file() {
            let fname = entry.file_name().to_string_lossy().to_string();
            if fname == expected_name || fname.starts_with("codex-") {
                return Ok(p);
            }
        } else if p.is_dir()
            && let Ok(found) = find_codex_binary(&p, expected_name) {
                return Ok(found);
            }
    }
    Err(Error::msg(format!(
        "Could not locate {expected_name} inside extracted Codex archive"
    )))
}

pub fn install_acp(paths: &HarnessPaths) -> Result<PathBuf> {
    let _lock = FileLock::acquire(&paths.lock_file("install-opencodex-acp"))?;
    let acp_root = paths.acp_install_root(HARNESS_NAME);
    let digest = {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(EMBEDDED_ACP_PKG_JSON.as_bytes());
        for (f, a, b) in ACP_PATCHES {
            h.update(f.as_bytes());
            h.update(a.as_bytes());
            h.update(b.as_bytes());
        }
        format!("{:x}", h.finalize())
    };
    let release_dir = acp_root.join(&digest[..16]);
    let adapter_bin = release_dir
        .join("node_modules/.bin")
        .join(if cfg!(windows) {
            "codex-acp.cmd"
        } else {
            "codex-acp"
        });
    if adapter_bin.is_file() {
        return Ok(adapter_bin);
    }

    ensure_private_dir(&acp_root)?;
    let staging = tempfile::Builder::new().prefix("stage-").tempdir_in(&acp_root)?;
    fs::write(staging.path().join("package.json"), EMBEDDED_ACP_PKG_JSON)?;
    let status = Node::resolve(">=22")?.npm()?
        .args(["install", "--ignore-scripts", "--no-audit", "--no-fund"])
        .current_dir(staging.path())
        .status()?;
    if !status.success() {
        return Err(Error::msg("Failed to install @agentclientprotocol/codex-acp"));
    }

    for (rel, before, after) in ACP_PATCHES {
        let target = staging
            .path()
            .join("node_modules/@agentclientprotocol")
            .join(rel);
        if target.is_file() {
            let code = fs::read_to_string(&target)?;
            if code.matches(before).count() == 1 {
                fs::write(&target, code.replacen(before, after, 1))?;
            }
        }
    }

    let persisted = staging.keep();
    fs::rename(&persisted, &release_dir)?;
    Ok(adapter_bin)
}

fn effort_args(requested: Option<&str>, models: &[ModelInfo], selected: &str) -> Result<Vec<String>> {
    let profile = models.iter().find(|m| m.id == selected).and_then(|m| m.reasoning.as_ref());
    // Keep the override local to this invocation, including exec resume.
    Ok(match resolve_effort(requested, profile, selected)? {
        Some(level) => vec!["-c".into(), format!("model_reasoning_effort={}", value(level))],
        None => vec![],
    })
}

#[test]
fn effort_override_is_explicit_and_quoted() {
    assert!(effort_args(None, &[], "model").unwrap().is_empty());
    for level in ["none", "thinking", "high"] {
        let args = effort_args(Some(level), &[], "model").unwrap();
        assert_eq!(args[0], "-c");
        assert_eq!(args[1], format!(r#"model_reasoning_effort="{level}""#));
    }
}

pub fn run(raw_args: &[String]) -> Result<i32> {
    let args = if raw_args.first().map(|s| s.as_str()) == Some("--") {
        &raw_args[1..]
    } else {
        raw_args
    };

    if args.first().map(|s| s.as_str()) == Some("mcp-router") {
        return mcp_router::serve_mcp();
    }

    if args == ["--orca-models-json"] {
        let ctx = LaunchContext::load(HARNESS_NAME, &[], false, false)?;
        let cat = ctx.discover(false)?;
        let models = cat.generation_models();
        let home = ctx.paths.harness_home(HARNESS_NAME);
        let current = native_selection(&home);
        let payload = build_orca_picker_payload(&models, current.as_deref(), |id| id.to_string(), true);
        println!("{}", serde_json::to_string(&payload)?);
        return Ok(0);
    }

    if args.first().map(|s| s.as_str()) == Some("acp-install") {
        let paths = HarnessPaths::resolve();
        let bin = install_acp(&paths)?;
        println!("Installed OpenCodex ACP adapter at {}", bin.display());
        return Ok(0);
    }

    if let Some(code) = handle_common_subcommand(HARNESS_NAME, args, install)? {
        return Ok(code);
    }

    if args.first().map(|s| s.as_str()) == Some("--acp") {
        return launch_acp(&args[1..]);
    }

    let ctx = LaunchContext::load(HARNESS_NAME, args, true, false)?;
    let home = ctx.paths.harness_home(HARNESS_NAME);
    ensure_private_dir(&home)?;
    let executable = current_binary(&ctx.paths.install_root(HARNESS_NAME), HARNESS_NAME)?;

    let is_admin = matches!(
        ctx.flags.passthrough.first().map(|s| s.as_str()),
        Some("plugin" | "plugins")
    );
    if is_admin || is_meta_flag(&ctx.flags.passthrough) {
        let env = build_env(&current_env(), &home, None, &ctx.cloud, &ctx.paths)?;
        return exec_replace(&executable, &ctx.flags.passthrough, &env);
    }

    let auth = resolve_auth(&ctx.endpoint, &ctx.paths)?;
    let mut models = ctx.discover(true)?.generation_models();
    let saved = native_selection(&home);
    let selected = select_model(
        &mut models,
        saved.as_deref(),
        ctx.flags.model.as_deref(),
        ctx.flags.pick_model,
        ctx.flags.allow_unknown_model,
        &ctx.config.defaults,
        &ctx.config.model_overrides,
    )?;

    configure(&home, &models, Some(&selected), &ctx.endpoint, true)?;
    let env = build_env(
        &current_env(),
        &home,
        Some(auth.client_key()),
        &ctx.cloud,
        &ctx.paths,
    )?;

    let mut final_args = Vec::new();
    final_args.extend(effort_args(ctx.flags.effort.as_deref(), &models, &selected)?);
    if ctx.flags.model.is_some() || ctx.flags.pick_model {
        final_args.push("--model".into());
        final_args.push(selected);
    }
    final_args.extend(ctx.flags.passthrough.iter().cloned());

    exec_replace(&executable, &final_args, &env)
}

fn launch_acp(args: &[String]) -> Result<i32> {
    let ctx = LaunchContext::load(HARNESS_NAME, args, true, false)?;
    let home = ctx.paths.harness_home(HARNESS_NAME);
    ensure_private_dir(&home)?;
    let executable = current_binary(&ctx.paths.install_root(HARNESS_NAME), HARNESS_NAME)?;
    let runtime = Node::resolve(">=22")?;
    let adapter = install_acp(&ctx.paths)?;
    let auth = resolve_auth(&ctx.endpoint, &ctx.paths)?;

    let mut models = ctx.discover(false)?.generation_models();
    let saved = native_selection(&home);
    let selected = select_model(
        &mut models,
        saved.as_deref(),
        ctx.flags.model.as_deref(),
        false,
        ctx.flags.allow_unknown_model,
        &ctx.config.defaults,
        &ctx.config.model_overrides,
    )?;

    configure(
        &home,
        &models,
        saved.as_deref().or(Some(&selected)),
        &ctx.endpoint,
        false,
    )?;

    let inherited = current_env();
    let instructions = inherited.get("OPENCODEX_INSTRUCTIONS").cloned().unwrap_or_default();
    let mut env = build_env(
        &inherited,
        &home,
        Some(auth.client_key()),
        &ctx.cloud,
        &ctx.paths,
    )?;
    env.remove("OPENCODEX_INSTRUCTIONS");
    env.insert("CODEX_PATH".into(), executable.display().to_string());
    env.insert("MODEL_PROVIDER".into(), "llm".into());
    let mut options = serde_json::Map::new();
    options.insert("model".into(), json!(selected));
    if !instructions.is_empty() {
        options.insert("developer_instructions".into(), json!(instructions));
    }
    env.insert(
        "CODEX_CONFIG".into(),
        serde_json::to_string(&Value::Object(options))?,
    );

    runtime.apply(&mut env);
    exec_replace(&adapter, &[], &env)
}
