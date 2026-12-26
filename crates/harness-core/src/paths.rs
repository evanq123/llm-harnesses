//! Cross-platform config, data, cache, and per-harness home directories.
//!
//! By default each harness uses its native home directory (`~/.pi/agent`,
//! `~/.config/opencode`, `~/.omp/agent`, `~/.qwen`, `~/.dsh`, `~/.hermes`, `~/.vibe`),
//! EXCEPT `openclaude` (`~/.openclaude`) and `opencodex` (`~/.opencodex`) which use
//! dedicated directories so they never conflict with official `~/.claude` or `~/.codex`.
//!
//! Setting `LLM_HARNESS_HOME` switches all harnesses into portable isolated mode
//! under `<LLM_HARNESS_HOME>/data/homes/<harness>`.

use std::path::{Path, PathBuf};

use directories::{ProjectDirs, UserDirs};

use crate::platform::expand_tilde;

#[derive(Debug, Clone)]
pub struct HarnessPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    /// When true (tests or explicit `LLM_HARNESS_HOME`), keep every harness home
    /// strictly inside `data_dir/homes/<harness>`.
    pub isolated_homes: bool,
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
                    isolated_homes: true,
                    legacy_root,
                };
            }
        }

        if let Some(proj) = ProjectDirs::from("dev", "llm-harnesses", "llm-harnesses") {
            return Self {
                config_dir: proj.config_dir().to_path_buf(),
                data_dir: proj.data_local_dir().to_path_buf(),
                cache_dir: proj.cache_dir().to_path_buf(),
                isolated_homes: false,
                legacy_root,
            };
        }

        let fallback = user_home_dir().join(".llm-harnesses");
        Self {
            config_dir: fallback.join("config"),
            data_dir: fallback.join("data"),
            cache_dir: fallback.join("cache"),
            isolated_homes: false,
            legacy_root,
        }
    }

    pub fn from_root(root: impl AsRef<Path>) -> Self {
        let base = root.as_ref();
        Self {
            config_dir: base.join("config"),
            data_dir: base.join("data"),
            cache_dir: base.join("cache"),
            isolated_homes: true,
            legacy_root: None,
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    pub fn model_overrides_file(&self) -> PathBuf {
        self.config_dir.join("model-overrides.toml")
    }

    /// Resolve the home/config directory for a harness.
    ///
    /// - `openclaude` -> `~/.openclaude` (never conflicts with official `~/.claude`)
    /// - `opencodex`  -> `~/.opencodex`  (never conflicts with official `~/.codex`)
    /// - `pi`         -> `$PI_CODING_AGENT_DIR` or `~/.pi/agent`
    /// - `opencode`   -> `$XDG_CONFIG_HOME/opencode` or `~/.config/opencode`
    /// - `omp`        -> `~/.omp/agent`
    /// - `qwencode`   -> `~/.qwen`
    /// - `dsh`        -> `~/.dsh`
    /// - `hermes`     -> `~/.hermes`
    /// - `vibe`       -> `~/.vibe`
    ///
    /// When `LLM_HARNESS_HOME` is set (portable mode) or in tests, all homes live
    /// under `<data_dir>/homes/<harness>`.
    pub fn harness_home(&self, harness: &str) -> PathBuf {
        if self.isolated_homes {
            return self.data_dir.join("homes").join(harness);
        }
        Self::default_harness_home_for(&user_home_dir(), harness)
    }

    /// Pure helper for computing default per-harness home paths relative to `user_home`.
    pub fn default_harness_home_for(user_home: &Path, harness: &str) -> PathBuf {
        let env_dir = |var: &str| -> Option<PathBuf> {
            std::env::var(var)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .map(|v| expand_tilde(v.trim()))
        };
        match harness {
            "openclaude" => env_dir("OPENCLAUDE_HOME")
                .or_else(|| env_dir("OPENCLAUDE_CONFIG_DIR"))
                .unwrap_or_else(|| user_home.join(".openclaude")),
            "opencodex" => env_dir("OPENCODEX_HOME")
                .unwrap_or_else(|| user_home.join(".opencodex")),
            "pi" => env_dir("PI_CODING_AGENT_DIR")
                .unwrap_or_else(|| user_home.join(".pi").join("agent")),
            "opencode" => env_dir("XDG_CONFIG_HOME")
                .map(|d| d.join("opencode"))
                .unwrap_or_else(|| user_home.join(".config").join("opencode")),
            "omp" => user_home.join(".omp").join("agent"),
            "qwencode" => env_dir("QWEN_HOME").unwrap_or_else(|| user_home.join(".qwen")),
            "dsh" => env_dir("DSH_HOME").unwrap_or_else(|| user_home.join(".dsh")),
            "hermes" => env_dir("HERMES_HOME").unwrap_or_else(|| user_home.join(".hermes")),
            "vibe" => env_dir("VIBE_HOME").unwrap_or_else(|| user_home.join(".vibe")),
            other => user_home.join(format!(".{other}")),
        }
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

pub(crate) fn user_home_dir() -> PathBuf {
    UserDirs::new()
        .map(|u| u.home_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}
