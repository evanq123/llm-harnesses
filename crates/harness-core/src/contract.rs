//! Shared Orca contract (`--orca-models-json`), interactive model picker, and common subcommands.

use std::io::{self, Write};

use serde::Serialize;

use crate::auth::resolve_auth;
use crate::cloud::CloudPolicy;
use crate::config::{EndpointConfig, WorkspaceConfig};
use crate::discovery::{discover_catalog, Catalog, ModelInfo};
use crate::flags::WrapperFlags;
use crate::installer::{current_binary, current_receipt, rollback};
use crate::paths::HarnessPaths;
use crate::platform::{atomic_write_str, stdin_is_tty};
use crate::{Error, Result};

#[derive(Debug, Serialize)]
pub struct OrcaPickerModel {
    pub id: String,
    pub name: String,
    pub context_window: u64,
    pub reasoning: serde_json::Value,
}

#[derive(Debug, Serialize)]
pub struct OrcaPickerPayload {
    pub selected: String,
    pub models: Vec<OrcaPickerModel>,
}

pub fn build_orca_picker_payload(
    models: &[ModelInfo],
    current: Option<&str>,
    wire_id: impl Fn(&str) -> String,
    default_if_missing: bool,
) -> OrcaPickerPayload {
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    let selected_bare = match current {
        Some(c) if ids.contains(&c) => Some(c.to_string()),
        _ if default_if_missing => ids.iter().min().map(|s| (*s).to_string()),
        _ => None,
    };
    let selected = selected_bare.map(|s| wire_id(&s)).unwrap_or_default();
    let rows = models
        .iter()
        .map(|m| OrcaPickerModel {
            id: wire_id(&m.id),
            name: m.id.clone(),
            context_window: m.context_window,
            reasoning: m
                .reasoning
                .as_ref()
                .and_then(|r| serde_json::to_value(r).ok())
                .unwrap_or_else(|| serde_json::json!({})),
        })
        .collect();
    OrcaPickerPayload {
        selected,
        models: rows,
    }
}

/// Interactive or non-interactive model selection across available generation models.
pub fn select_model(
    models: &mut Vec<ModelInfo>,
    saved: Option<&str>,
    explicit: Option<&str>,
    pick: bool,
    allow_unknown: bool,
    defaults: &crate::config::ModelDefaults,
    overrides: &[crate::config::ModelOverrideRule],
) -> Result<String> {
    if let Some(req) = explicit {
        if models.iter().any(|m| m.id == req) {
            return Ok(req.to_string());
        }
        if allow_unknown {
            models.push(ModelInfo::synthetic(req, defaults, overrides));
            return Ok(req.to_string());
        }
        return Err(Error::msg(format!(
            "Model '{req}' was not found on the active endpoint. Pass --allow-unknown-model to use it anyway."
        )));
    }
    if !pick
        && let Some(cur) = saved
            && models.iter().any(|m| m.id == cur) {
                return Ok(cur.to_string());
            }
    if models.is_empty() {
        return Err(Error::msg(
            "No generation models are available on the active endpoint.",
        ));
    }
    if !stdin_is_tty() {
        let mut ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        ids.sort_unstable();
        return Ok(ids[0].to_string());
    }
    let mut ids: Vec<String> = models.iter().map(|m| m.id.clone()).collect();
    ids.sort();
    for (idx, id) in ids.iter().enumerate() {
        eprintln!("{:2}. {}", idx + 1, id);
    }
    eprint!("Model number: ");
    let _ = io::stderr().flush();
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    let chosen: usize = input
        .trim()
        .parse()
        .map_err(|_| Error::msg("Invalid model selection"))?;
    if chosen == 0 || chosen > ids.len() {
        return Err(Error::msg("Invalid model selection"));
    }
    Ok(ids[chosen - 1].clone())
}

/// Resolved runtime context for a harness invocation.
pub struct LaunchContext {
    pub paths: HarnessPaths,
    pub config: WorkspaceConfig,
    pub endpoint: EndpointConfig,
    pub cloud: CloudPolicy,
    pub flags: WrapperFlags,
}

impl LaunchContext {
    pub fn load(
        harness: &str,
        raw_args: &[String],
        consume_model: bool,
        consume_provider: bool,
    ) -> Result<Self> {
        let paths = HarnessPaths::resolve();
        let config = WorkspaceConfig::load(&paths)?;
        let flags = crate::flags::parse_wrapper_flags(raw_args, consume_model, consume_provider)?;
        let endpoint = config.resolve_endpoint(
            harness,
            flags.endpoint.as_deref(),
            flags.base_url.as_deref(),
            flags.api_key_env.as_deref(),
            flags.wire_api,
        )?;
        let cloud = config.resolve_cloud_policy(harness, &flags.allow_cloud);
        Ok(Self {
            paths,
            config,
            endpoint,
            cloud,
            flags,
        })
    }

    pub fn discover(&self, force_refresh: bool) -> Result<Catalog> {
        let auth = resolve_auth(&self.endpoint, &self.paths)?;
        discover_catalog(
            &self.endpoint,
            &auth,
            &self.config.defaults,
            &self.config.model_overrides,
            &self.paths,
            force_refresh,
        )
    }
}

/// Handle universal maintenance subcommands shared by every harness binary.
/// Returns `Ok(Some(exit_code))` if handled, or `Ok(None)` to proceed with launch.
pub fn handle_common_subcommand(
    harness: &str,
    args: &[String],
    install_fn: impl FnOnce(&HarnessPaths, &WorkspaceConfig) -> Result<()>,
) -> Result<Option<i32>> {
    let Some(first) = args.first().map(|s| s.as_str()) else {
        return Ok(None);
    };
    let paths = HarnessPaths::resolve();
    let cfg = WorkspaceConfig::load(&paths)?;

    match first {
        "install" | "update" | "--update" | "upgrade" => {
            install_fn(&paths, &cfg)?;
            Ok(Some(0))
        }
        "rollback" => {
            let receipt = rollback(&paths.install_root(harness), harness)?;
            println!("Rolled back {harness} to {}", receipt.version);
            Ok(Some(0))
        }
        "catalog" => {
            let refresh = args.iter().any(|a| a == "--refresh");
            let ctx = LaunchContext::load(harness, &args[1..], false, false)?;
            let cat = ctx.discover(refresh)?;
            println!("{}", serde_json::to_string_pretty(&cat)?);
            Ok(Some(0))
        }
        "status" => {
            let root = paths.install_root(harness);
            let receipt = current_receipt(&root);
            let bin = current_binary(&root, harness).ok();
            let ep = cfg.resolve_endpoint(harness, None, None, None, None)?;
            let cloud = cfg.resolve_cloud_policy(harness, &[]);
            let info = serde_json::json!({
                "harness": harness,
                "installed": receipt.is_some(),
                "version": receipt.as_ref().map(|r| &r.version),
                "binary": bin.map(|p| p.display().to_string()),
                "isolated_home": paths.harness_home(harness).display().to_string(),
                "config_file": paths.config_file().display().to_string(),
                "endpoint": {
                    "name": ep.name,
                    "base_url": ep.normalized_base_url(),
                    "wire_api": ep.wire_api,
                },
                "cloud_policy": {
                    "mode": cloud.mode,
                    "allowed": cloud.allowed,
                }
            });
            println!("{}", serde_json::to_string_pretty(&info)?);
            Ok(Some(0))
        }
        "config" if args.get(1).map(|s| s.as_str()) == Some("init") => {
            let cfg_file = paths.config_file();
            if cfg_file.exists() && !args.iter().any(|a| a == "--force") {
                return Err(Error::msg(format!(
                    "Config already exists at {} (pass --force to overwrite)",
                    cfg_file.display()
                )));
            }
            atomic_write_str(&cfg_file, WorkspaceConfig::sample_toml(), 0o600)?;
            println!("Wrote starter configuration to {}", cfg_file.display());
            Ok(Some(0))
        }
        _ => Ok(None),
    }
}
