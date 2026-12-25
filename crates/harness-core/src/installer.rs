//! Cross-platform resumable downloads, SHA-256/SRI verification, archive extraction,
//! and privilege-free atomic versioned activation/rollback.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};

use crate::http_client::download_agent;
use crate::paths::HarnessPaths;
use crate::platform::{atomic_write_str, chmod_executable, ensure_private_dir, write_json_pretty};
use crate::{Error, Result};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstallState {
    #[serde(default)]
    pub current: Option<String>,
    #[serde(default)]
    pub previous: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Receipt {
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrity: Option<String>,
    pub binary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_binary: Option<String>,
    #[serde(default)]
    pub installed_at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<serde_json::Value>,
}

pub fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn read_state(install_root: &Path) -> InstallState {
    let state_file = install_root.join("state.json");
    if state_file.is_file()
        && let Ok(text) = fs::read_to_string(&state_file)
            && let Ok(state) = serde_json::from_str::<InstallState>(&text) {
                return state;
            }
    // Fallback: inspect Unix `current` symlink if present.
    let current_link = install_root.join("current");
    if let Ok(target) = fs::read_link(&current_link)
        && let Some(name) = target.file_name().and_then(|s| s.to_str()) {
            return InstallState {
                current: Some(name.to_string()),
                previous: None,
            };
        }
    InstallState::default()
}

pub fn current_dir(install_root: &Path) -> Option<PathBuf> {
    let state = read_state(install_root);
    let name = state.current?;
    let dir = install_root.join(name);
    dir.is_dir().then_some(dir)
}

pub fn current_receipt(install_root: &Path) -> Option<Receipt> {
    let dir = current_dir(install_root)?;
    let text = fs::read_to_string(dir.join("receipt.json")).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn current_binary(install_root: &Path, harness: &str) -> Result<PathBuf> {
    let dir = current_dir(install_root).ok_or_else(|| {
        Error::msg(format!(
            "{harness} is not installed. Run `{harness} install` first."
        ))
    })?;
    let receipt: Receipt = serde_json::from_str(&fs::read_to_string(dir.join("receipt.json"))?)
        .map_err(|_| Error::msg(format!("{harness} installation receipt is corrupt; run `{harness} install`")))?;
    let exe = dir.join(&receipt.binary);
    if !exe.is_file() {
        return Err(Error::msg(format!(
            "{harness} binary is missing ({}). Run `{harness} install`.",
            exe.display()
        )));
    }
    Ok(exe)
}

pub fn current_acp_binary(install_root: &Path, harness: &str) -> Result<PathBuf> {
    let dir = current_dir(install_root).ok_or_else(|| {
        Error::msg(format!(
            "{harness} is not installed. Run `{harness} install` first."
        ))
    })?;
    let receipt: Receipt = serde_json::from_str(&fs::read_to_string(dir.join("receipt.json"))?)?;
    let rel = receipt
        .acp_binary
        .ok_or_else(|| Error::msg(format!("{harness} receipt does not declare an ACP binary")))?;
    let exe = dir.join(rel);
    if !exe.is_file() {
        return Err(Error::msg(format!(
            "{harness} ACP binary is missing ({}). Run `{harness} install`.",
            exe.display()
        )));
    }
    Ok(exe)
}

/// Atomically activate `stage_dir` (must be a direct child of `install_root`) with its `receipt`.
pub fn activate(install_root: &Path, stage_dir: &Path, receipt: &Receipt) -> Result<()> {
    ensure_private_dir(install_root)?;
    write_json_pretty(&stage_dir.join("receipt.json"), receipt, 0o600)?;
    let dir_name = stage_dir
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| Error::msg("Invalid staging directory name"))?
        .to_string();

    let prev_state = read_state(install_root);
    let next_state = InstallState {
        previous: match prev_state.current {
            Some(ref c) if c != &dir_name => Some(c.clone()),
            _ => prev_state.previous,
        },
        current: Some(dir_name),
    };
    write_json_pretty(&install_root.join("state.json"), &next_state, 0o600)?;
    Ok(())
}

pub fn rollback(install_root: &Path, harness: &str) -> Result<Receipt> {
    let state = read_state(install_root);
    let prev = state
        .previous
        .ok_or_else(|| Error::msg(format!("No previous installation available for {harness}")))?;
    let prev_dir = install_root.join(&prev);
    if !prev_dir.is_dir() {
        return Err(Error::msg(format!(
            "Previous installation directory for {harness} no longer exists: {}",
            prev_dir.display()
        )));
    }
    let receipt: Receipt =
        serde_json::from_str(&fs::read_to_string(prev_dir.join("receipt.json"))?)?;
    let swapped = InstallState {
        current: Some(prev),
        previous: state.current,
    };
    write_json_pretty(&install_root.join("state.json"), &swapped, 0o600)?;
    Ok(receipt)
}

pub fn create_stage_dir(install_root: &Path) -> Result<PathBuf> {
    ensure_private_dir(install_root)?;
    let stage = install_root.join(now_nanos().to_string());
    ensure_private_dir(&stage)?;
    Ok(stage)
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Verify an npm SRI integrity string (`sha512-...` or `sha256-...`).
pub fn verify_sri(path: &Path, integrity: &str) -> Result<()> {
    let (algo, expected_b64) = integrity
        .split_once('-')
        .ok_or_else(|| Error::msg(format!("Unsupported integrity format: {integrity}")))?;
    let mut file = File::open(path)?;
    let mut buf = [0u8; 64 * 1024];
    let actual_b64 = match algo {
        "sha512" => {
            let mut hasher = Sha512::new();
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            base64::engine::general_purpose::STANDARD.encode(hasher.finalize())
        }
        "sha256" => {
            let mut hasher = Sha256::new();
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            base64::engine::general_purpose::STANDARD.encode(hasher.finalize())
        }
        other => return Err(Error::msg(format!("Unsupported SRI algorithm: {other}"))),
    };
    if actual_b64 != expected_b64 {
        return Err(Error::msg(format!(
            "Integrity mismatch for {} (expected {integrity})",
            path.display()
        )));
    }
    Ok(())
}

/// Resumable HTTPS download to `destination`.
pub fn download_resumable(url: &str, destination: &Path, expected_size: Option<u64>) -> Result<()> {
    if let Some(parent) = destination.parent() {
        ensure_private_dir(parent)?;
    }
    let mut existing = destination
        .metadata()
        .map(|m| m.len())
        .unwrap_or(0);
    if let Some(size) = expected_size {
        if existing == size {
            return Ok(());
        }
        if existing > size {
            let _ = fs::remove_file(destination);
            existing = 0;
        }
    }

    let agent = download_agent(300);
    let mut req = agent.get(url);
    if existing > 0 {
        req = req.set("Range", &format!("bytes={existing}-"));
    }

    let resp = match req.call() {
        Ok(r) => r,
        Err(ureq::Error::Status(416, _)) if existing > 0 => {
            let _ = fs::remove_file(destination);
            existing = 0;
            agent
                .get(url)
                .call()
                .map_err(|e| Error::msg(format!("Download failed for {url}: {e}")))?
        }
        Err(e) => return Err(Error::msg(format!("Download failed for {url}: {e}"))),
    };

    let append = existing > 0 && resp.status() == 206;
    let mut out = if append {
        OpenOptions::new().create(true).append(true).open(destination)?
    } else {
        File::create(destination)?
    };

    let mut reader = resp.into_reader();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| Error::msg(format!("Download read error: {e}")))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
    }
    out.flush()?;
    Ok(())
}

/// Extract a `.tar.gz` / `.tgz` archive into `dest_dir`, rejecting path traversal.
pub fn extract_tar_gz(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    fs::create_dir_all(dest_dir)?;
    let file = File::open(archive_path)?;
    let gz = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(gz);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let rel = entry.path()?.into_owned();
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(Error::msg(format!(
                "Refusing archive entry with unsafe path: {}",
                rel.display()
            )));
        }
        let target = dest_dir.join(&rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        entry.unpack(&target)?;
    }
    Ok(())
}

/// Extract a `.zip` archive into `dest_dir`, rejecting path traversal.
pub fn extract_zip(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    fs::create_dir_all(dest_dir)?;
    let file = File::open(archive_path)?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| Error::msg(format!("Invalid zip archive {}: {e}", archive_path.display())))?;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| Error::msg(format!("Failed reading zip entry {i}: {e}")))?;
        let Some(rel) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            return Err(Error::msg("Refusing zip entry with unsafe path"));
        };
        let target = dest_dir.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&target)?;
            io::copy(&mut entry, &mut out)?;
            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode()
                && mode & 0o111 != 0 {
                    let _ = chmod_executable(&target);
                }
        }
    }
    Ok(())
}

/// Materialize an embedded asset file only if missing or changed.
pub fn sync_embedded_file(dest: &Path, content: &str, mode: u32, overwrite: bool) -> Result<bool> {
    if dest.exists() && !overwrite {
        return Ok(false);
    }
    if dest.is_file()
        && let Ok(existing) = fs::read_to_string(dest)
            && existing == content {
                return Ok(false);
            }
    atomic_write_str(dest, content, mode)?;
    Ok(true)
}

/// Query npm registry metadata for a package + dist-tag/version.
pub fn npm_package_info(package: &str, version: &str) -> Result<serde_json::Value> {
    let encoded = package.replace('/', "%2f");
    let url = format!("https://registry.npmjs.org/{encoded}/{version}");
    crate::http_client::get_json_follow(&url, 30)
}

/// Ensure a standalone `npm` binary is available and run `npm install --prefix <stage>`.
pub fn npm_install_into(stage: &Path, specs: &[String], extra_flags: &[&str]) -> Result<()> {
    let npm = crate::platform::which("npm")
        .ok_or_else(|| Error::msg("Node.js and npm are required to install this harness"))?;
    let pkg = serde_json::json!({"name": "llm-harness-install", "private": true});
    write_json_pretty(&stage.join("package.json"), &pkg, 0o600)?;

    let mut cmd = std::process::Command::new(npm);
    cmd.arg("install")
        .arg("--prefix")
        .arg(stage)
        .arg("--save-exact")
        .arg("--no-audit")
        .arg("--no-fund");
    for f in extra_flags {
        cmd.arg(f);
    }
    for s in specs {
        cmd.arg(s);
    }
    let status = cmd.status()?;
    if !status.success() {
        return Err(Error::msg(format!(
            "npm install failed with status {}",
            status.code().unwrap_or(1)
        )));
    }
    Ok(())
}

/// Helper to create a timestamped backup of a user file before modifying it.
pub fn backup_file(paths: &HarnessPaths, prefix: &str, source: &Path) -> Result<()> {
    if !source.is_file() {
        return Ok(());
    }
    let dir = paths.backups_dir();
    ensure_private_dir(&dir)?;
    let ext = source
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("bak");
    let dest = dir.join(format!("{prefix}-{}.{ext}", now_nanos()));
    fs::copy(source, &dest)?;
    Ok(())
}
