//! Cross-platform isolated config, data, cache, and per-harness home directories.

use std::path::{Path, PathBuf};

use directories::ProjectDirs;

use crate::platform::expand_tilde;

#[derive(Debug, Clone)]
pub struct HarnessPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    /// Optional legacy checkout root if `LLM_HARNESSES_ROOT` is set.
    pub legacy_root: Option<PathBuf>,
}

impl HarnessPaths {
    pub fn resolve() -> Self {
        let legacy_root = std::env::var("LLM_HARNESSES_ROOT")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|v| expand_tilde(v.trim()));

        if let Ok(home) = std::env::var("LLM_HARNESS_HOME") {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                let base = expand_tilde(trimmed);
                return Self {
                    config_dir: base.join("config"),
                    data_dir: base.join("data"),
                    cache_dir: base.join("cache"),
                    legacy_root,
                };
            }
        }

        if let Some(proj) = ProjectDirs::from("dev", "llm-harnesses", "llm-harnesses") {
            return Self {
                config_dir: proj.config_dir().to_path_buf(),
                data_dir: proj.data_local_dir().to_path_buf(),
                cache_dir: proj.cache_dir().to_path_buf(),
                legacy_root,
            };
        }

        let fallback = directories::UserDirs::new()
            .map(|u| u.home_dir().join(".llm-harnesses"))
            .unwrap_or_else(|| PathBuf::from(".llm-harnesses"));
        Self {
            config_dir: fallback.join("config"),
            data_dir: fallback.join("data"),
            cache_dir: fallback.join("cache"),
            legacy_root,
        }
    }

    pub fn from_root(root: impl AsRef<Path>) -> Self {
        let base = root.as_ref();
        Self {
            config_dir: base.join("config"),
            data_dir: base.join("data"),
            cache_dir: base.join("cache"),
            legacy_root: None,
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    pub fn model_overrides_file(&self) -> PathBuf {
        self.config_dir.join("model-overrides.toml")
    }

    /// Uniform isolated home directory for a harness (`<data_dir>/homes/<harness>`).
    /// Never conflicts with `~/.claude`, `~/.codex`, `~/.pi`, `~/.config/opencode`, etc.
    pub fn harness_home(&self, harness: &str) -> PathBuf {
        self.data_dir.join("homes").join(harness)
    }

    pub fn install_root(&self, harness: &str) -> PathBuf {
        self.data_dir.join("installations").join(harness)
    }

    pub fn acp_install_root(&self, harness: &str) -> PathBuf {
        self.data_dir
            .join("installations")
            .join(format!("acp-{harness}"))
    }

    pub fn assets_dir(&self, harness: &str) -> PathBuf {
        self.data_dir.join("assets").join(harness)
    }

    pub fn backups_dir(&self) -> PathBuf {
        self.data_dir.join("backups")
    }

    pub fn lock_file(&self, name: &str) -> PathBuf {
        self.cache_dir.join("locks").join(format!("{name}.lock"))
    }

    pub fn catalog_cache_file(&self, endpoint_key: &str) -> PathBuf {
        let sanitized: String = endpoint_key
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        self.cache_dir
            .join("catalogs")
            .join(format!("{sanitized}.json"))
    }

    pub fn resolve_path(&self, raw: &str) -> PathBuf {
        let expanded = expand_tilde(raw);
        if expanded.is_absolute() {
            return expanded;
        }
        if let Some(ref legacy) = self.legacy_root {
            let candidate = legacy.join(&expanded);
            if candidate.exists() {
                return candidate;
            }
        }
        self.config_dir.join(expanded)
    }
}
