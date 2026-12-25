//! Shared wrapper CLI flag parsing across all harnesses.

use crate::config::WireApi;
use crate::{Error, Result};

#[derive(Debug, Clone, Default)]
pub struct WrapperFlags {
    pub endpoint: Option<String>,
    pub base_url: Option<String>,
    pub api_key_env: Option<String>,
    pub wire_api: Option<WireApi>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub provider: Option<String>,
    pub pick_model: bool,
    pub allow_unknown_model: bool,
    pub allow_cloud: Vec<String>,
    /// Remaining arguments forwarded verbatim to the upstream harness.
    pub passthrough: Vec<String>,
}

/// Extract shared harness wrapper flags before `--`.
///
/// `consume_model` controls whether `--model`/`-m` is consumed by the wrapper
/// (true for most harnesses; set false if a harness wants to forward native flags).
pub fn parse_wrapper_flags(
    args: &[String],
    consume_model: bool,
    consume_provider: bool,
) -> Result<WrapperFlags> {
    let mut out = WrapperFlags::default();
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            out.passthrough.extend_from_slice(&args[i..]);
            break;
        }
        let (flag, eq_val) = match arg.split_once('=') {
            Some((k, v)) => (k, Some(v)),
            None => (arg.as_str(), None),
        };

        let take_value = |idx: &mut usize, eq: Option<&str>, name: &str| -> Result<String> {
            if let Some(v) = eq {
                if v.is_empty() {
                    return Err(Error::msg(format!("Expected a value for {name}")));
                }
                return Ok(v.to_string());
            }
            *idx += 1;
            let Some(next) = args.get(*idx) else {
                return Err(Error::msg(format!("Expected a value for {name}")));
            };
            Ok(next.clone())
        };

        match flag {
            "--pick-model" => out.pick_model = true,
            "--allow-unknown-model" => out.allow_unknown_model = true,
            "--endpoint" => {
                out.endpoint = Some(take_value(&mut i, eq_val, "--endpoint")?);
            }
            "--base-url" => {
                out.base_url = Some(take_value(&mut i, eq_val, "--base-url")?);
            }
            "--api-key-env" => {
                out.api_key_env = Some(take_value(&mut i, eq_val, "--api-key-env")?);
            }
            "--wire-api" => {
                let raw = take_value(&mut i, eq_val, "--wire-api")?;
                out.wire_api = Some(WireApi::parse(&raw)?);
            }
            "--allow-cloud" => {
                out.allow_cloud
                    .push(take_value(&mut i, eq_val, "--allow-cloud")?);
            }
            "--effort" => {
                out.effort = Some(take_value(&mut i, eq_val, "--effort")?);
            }
            "--model" | "-m" if consume_model => {
                out.model = Some(take_value(&mut i, eq_val, flag)?);
            }
            "--provider" if consume_provider => {
                out.provider = Some(take_value(&mut i, eq_val, "--provider")?);
            }
            _ => out.passthrough.push(arg.clone()),
        }
        i += 1;
    }
    Ok(out)
}

pub fn is_meta_flag(args: &[String]) -> bool {
    args.iter()
        .any(|a| matches!(a.as_str(), "--help" | "-h" | "--version" | "-V" | "-v"))
}
