//! Resolve per invocation: GUI sessions may outlive an NVM installation.
use crate::installer::current_dir;
use crate::paths::HarnessPaths;
use crate::platform::{executable_in, expand_tilde, which};
use crate::{Error, Result};
use node_semver::{Range, Version};
use serde_json::Value;
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Node {
    pub binary: PathBuf,
    path: String,
}

fn explicit(key: &str) -> Result<Option<PathBuf>> {
    let Ok(raw) = env::var(key) else {
        return Ok(None);
    };
    let value = raw.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let file = expand_tilde(value);
    let found = if file.is_absolute() {
        file.is_file().then_some(file)
    } else if file.components().count() == 1 {
        which(value)
    } else {
        None
    };
    found
        .map(Some)
        .ok_or_else(|| Error::msg(format!("{key} does not point to an installed executable")))
}

fn directories() -> Vec<PathBuf> {
    let mut dirs: Vec<_> = env::var_os("PATH")
        .iter()
        .flat_map(env::split_paths)
        .filter(|p| p.is_absolute())
        .collect();
    #[cfg(target_os = "macos")]
    let brew = [
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    #[cfg(target_os = "macos")]
    let prefer_nvm = env::var_os("NVM_DIR").is_some_and(|dir| !dir.is_empty());
    #[cfg(target_os = "macos")]
    if !prefer_nvm {
        dirs.extend(brew.clone());
    }
    let nvm = env::var("NVM_DIR")
        .ok()
        .filter(|s| !s.is_empty())
        .map(|s| expand_tilde(&s))
        .or_else(|| directories::UserDirs::new().map(|d| d.home_dir().join(".nvm")));
    if let Some(root) = nvm.filter(|p| p.is_absolute()) {
        let mut versions: Vec<_> = fs::read_dir(root.join("versions/node"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let version =
                    Version::parse(entry.file_name().to_str()?.trim_start_matches('v')).ok()?;
                Some((version, entry.path().join("bin")))
            })
            .collect();
        versions.sort_unstable_by(|a, b| b.cmp(a));
        dirs.extend(versions.into_iter().map(|(_, dir)| dir));
    }
    #[cfg(target_os = "macos")]
    if prefer_nvm {
        dirs.extend(brew);
    }
    dirs
}

impl Node {
    pub fn resolve(requirement: &str) -> Result<Self> {
        let range = Range::parse(requirement)
            .map_err(|_| Error::msg(format!("Unsupported Node.js engine range: {requirement}")))?;
        let candidates = match explicit("LLM_HARNESS_NODE")? {
            Some(path) => {
                // npm and installed shims run node by name, including through /usr/bin/env.
                #[cfg(windows)]
                let named_node = path
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("node.exe"));
                #[cfg(not(windows))]
                let named_node = path.file_name().is_some_and(|name| name == "node");
                if !named_node {
                    return Err(Error::msg(
                        "LLM_HARNESS_NODE must name a node executable (node.exe on Windows); use a stable bin/node symlink",
                    ));
                }
                vec![path]
            }
            None => directories()
                .iter()
                .filter_map(|d| executable_in(d, "node"))
                .collect(),
        };
        let mut seen = Vec::new();
        for binary in candidates {
            let Ok(out) = Command::new(&binary).arg("--version").output() else {
                continue;
            };
            let raw = String::from_utf8_lossy(&out.stdout);
            let Ok(version) = Version::parse(raw.trim().trim_start_matches('v')) else {
                continue;
            };
            if !out.status.success() || !range.satisfies(&version) {
                seen.push(version.to_string());
                continue;
            }
            let dir = binary.parent().unwrap_or(Path::new("."));
            let inherited = env::var_os("PATH");
            let path = env::join_paths(
                std::iter::once(dir.to_path_buf()).chain(
                    inherited
                        .iter()
                        .flat_map(env::split_paths)
                        .filter(|d| d != dir),
                ),
            )
            .map_err(|e| Error::msg(e.to_string()))?;
            return Ok(Self {
                binary,
                path: path.to_string_lossy().into_owned(),
            });
        }
        Err(Error::msg(format!(
            "Node.js {requirement} required (incompatible versions: {seen:?}). Install a compatible Node on PATH or under NVM_DIR, or set LLM_HARNESS_NODE to its node executable."
        )))
    }

    pub fn for_package(info: &Value) -> Result<Self> {
        Self::resolve(
            info.pointer("/engines/node")
                .and_then(Value::as_str)
                .unwrap_or(">=22"),
        )
    }

    pub fn installed(paths: &HarnessPaths, harness: &str, package: &str) -> Result<Self> {
        let dir = current_dir(&paths.install_root(harness))
            .ok_or_else(|| Error::msg(format!("Run {harness} install first")))?;
        let file = dir.join("node_modules").join(package).join("package.json");
        let info: Value = serde_json::from_slice(&fs::read(&file).map_err(|e| {
            Error::msg(format!(
                "Cannot read {package} package.json ({e}). Run {harness} install."
            ))
        })?)?;
        Self::for_package(&info)
    }

    pub fn npm(&self) -> Result<Command> {
        let candidates = match explicit("LLM_HARNESS_NPM")? {
            Some(path) => vec![path],
            None => self
                .binary
                .parent()
                .into_iter()
                .map(Path::to_path_buf)
                .chain(directories())
                .filter_map(|dir| executable_in(&dir, "npm"))
                .collect(),
        };
        for npm in candidates {
            let check = self.command(&npm).arg("--version").output();
            if check.is_ok_and(|out| {
                out.status.success()
                    && !String::from_utf8_lossy(&out.stderr).contains("does not support Node.js")
            }) {
                let mut cmd = self.command(&npm);
                crate::privacy::installer_ca(
                    &mut cmd,
                    &HarnessPaths::resolve(),
                    "NODE_EXTRA_CA_CERTS",
                )?;
                return Ok(cmd);
            }
        }
        Err(Error::msg(
            "Install a compatible npm with Node.js or set LLM_HARNESS_NPM to the npm executable",
        ))
    }

    pub fn apply(&self, env: &mut BTreeMap<String, String>) {
        #[cfg(windows)]
        env.retain(|key, _| !key.eq_ignore_ascii_case("PATH"));
        env.insert("PATH".into(), self.path.clone());
    }

    pub fn command(&self, program: &Path) -> Command {
        let mut cmd = Command::new(program);
        cmd.env("PATH", &self.path);
        cmd
    }
}
