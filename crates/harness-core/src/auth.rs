//! Universal endpoint authentication (keyless, env var, owner-only file, or auto).

use std::fs;
use std::path::Path;

use crate::config::{AuthConfig, EndpointConfig};
use crate::paths::HarnessPaths;
use crate::platform::check_secret_permissions;
use crate::{Error, Result};

pub const KEYLESS_PLACEHOLDER: &str = "local-no-key";

#[derive(Debug, Clone)]
pub struct ResolvedAuth {
    /// Bearer token sent on HTTP discovery requests (`None` for keyless endpoints).
    pub bearer_token: Option<String>,
}

impl ResolvedAuth {
    /// Value supplied to harness binaries that require a non-empty API key env var.
    pub fn client_key(&self) -> &str {
        self.bearer_token.as_deref().unwrap_or(KEYLESS_PLACEHOLDER)
    }

    pub fn is_keyless(&self) -> bool {
        self.bearer_token.is_none()
    }
}

pub fn read_secret_file(path: &Path) -> Result<String> {
    check_secret_permissions(path)?;
    let value = fs::read_to_string(path)?.trim().to_string();
    if value.is_empty() || value.contains('\n') || value.contains('\r') {
        return Err(Error::msg(format!(
            "Invalid credential file: {}",
            path.display()
        )));
    }
    Ok(value)
}

pub fn resolve_auth(endpoint: &EndpointConfig, paths: &HarnessPaths) -> Result<ResolvedAuth> {
    match &endpoint.auth {
        AuthConfig::None => Ok(ResolvedAuth { bearer_token: None }),
        AuthConfig::Env { var } => {
            let val = std::env::var(var)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .ok_or_else(|| {
                    Error::msg(format!(
                        "Endpoint '{}' requires environment variable {var} to be set",
                        endpoint.name
                    ))
                })?;
            Ok(ResolvedAuth {
                bearer_token: Some(val),
            })
        }
        AuthConfig::File { path } => {
            let resolved = paths.resolve_path(path);
            let val = read_secret_file(&resolved)?;
            Ok(ResolvedAuth {
                bearer_token: Some(val),
            })
        }
        AuthConfig::Auto => {
            // 1. Explicit env var
            for var in ["LLM_GATEWAY_API_KEY", "LLM_API_KEY"] {
                if let Ok(val) = std::env::var(var) {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() {
                        return Ok(ResolvedAuth {
                            bearer_token: Some(trimmed.to_string()),
                        });
                    }
                }
            }
            // 2. Explicit key file env var
            if let Ok(raw) = std::env::var("LLM_GATEWAY_KEY_FILE") {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    let p = paths.resolve_path(trimmed);
                    return Ok(ResolvedAuth {
                        bearer_token: Some(read_secret_file(&p)?),
                    });
                }
            }
            // 3. Optional legacy workspace key file if LLM_HARNESSES_ROOT is set
            if let Some(ref legacy) = paths.legacy_root {
                let candidate = legacy.join(".runtime/credentials/gateway/client-key");
                if candidate.is_file() {
                    return Ok(ResolvedAuth {
                        bearer_token: Some(read_secret_file(&candidate)?),
                    });
                }
            }
            // 4. Optional standard config dir key file
            let default_file = paths.config_dir.join("gateway-key");
            if default_file.is_file() {
                return Ok(ResolvedAuth {
                    bearer_token: Some(read_secret_file(&default_file)?),
                });
            }
            // 5. Keyless local server (Ollama, llama.cpp, vLLM, LM Studio, etc.)
            Ok(ResolvedAuth { bearer_token: None })
        }
    }
}
