//! Cross-platform OS/architecture detection, file locking, atomic writes, and process execution.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    Macos,
    Windows,
}

impl Os {
    pub fn as_str(self) -> &'static str {
        match self {
            Os::Linux => "linux",
            Os::Macos => "darwin",
            Os::Windows => "windows",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X64,
    Arm64,
}

impl Arch {
    pub fn as_str(self) -> &'static str {
        match self {
            Arch::X64 => "x64",
            Arch::Arm64 => "arm64",
        }
    }

    pub fn rust_arch(self) -> &'static str {
        match self {
            Arch::X64 => "x86_64",
            Arch::Arm64 => "aarch64",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Libc {
    Gnu,
    Musl,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Platform {
    pub os: Os,
    pub arch: Arch,
    pub libc: Libc,
    pub avx2: bool,
}

impl Platform {
    pub fn current() -> Result<Self> {
        let os = match std::env::consts::OS {
            "linux" => Os::Linux,
            "macos" => Os::Macos,
            "windows" => Os::Windows,
            other => return Err(Error::msg(format!("Unsupported operating system: {other}"))),
        };
        let arch = match std::env::consts::ARCH {
            "x86_64" => Arch::X64,
            "aarch64" => Arch::Arm64,
            other => return Err(Error::msg(format!("Unsupported CPU architecture: {other}"))),
        };
        let libc = if os == Os::Linux {
            if detect_linux_musl() {
                Libc::Musl
            } else {
                Libc::Gnu
            }
        } else {
            Libc::Other
        };
        let avx2 = detect_avx2(arch);
        Ok(Self {
            os,
            arch,
            libc,
            avx2,
        })
    }

    pub fn exe_name(self, base: &str) -> String {
        if self.os == Os::Windows && !base.ends_with(".exe") {
            format!("{base}.exe")
        } else {
            base.to_string()
        }
    }

    /// Anthropic Claude Code release manifest platform key.
    pub fn claude_target(self) -> String {
        let base = match self.os {
            Os::Linux => format!("linux-{}", self.arch.as_str()),
            Os::Macos => format!("darwin-{}", self.arch.as_str()),
            Os::Windows => format!("win32-{}", self.arch.as_str()),
        };
        if self.os == Os::Linux && self.libc == Libc::Musl {
            format!("{base}-musl")
        } else {
            base
        }
    }

    /// Candidate asset names for Oh My Pi (`can1357/oh-my-pi`) releases.
    pub fn omp_asset_candidates(self) -> Vec<String> {
        match (self.os, self.arch) {
            (Os::Linux, Arch::X64) => vec!["omp-linux-x64".into()],
            (Os::Linux, Arch::Arm64) => vec!["omp-linux-arm64".into()],
            (Os::Macos, Arch::Arm64) => vec!["omp-darwin-arm64".into()],
            (Os::Macos, Arch::X64) => vec!["omp-darwin-x64".into()],
            (Os::Windows, Arch::X64) => vec!["omp-windows-x64.exe".into(), "omp-win32-x64.exe".into()],
            (Os::Windows, Arch::Arm64) => vec![
                "omp-windows-arm64.exe".into(),
                "omp-windows-x64.exe".into(),
            ],
        }
    }

    /// Candidate npm package names for OpenCode v2 (`@opencode/cli`) in preference order.
    pub fn opencode_v2_packages(self) -> Vec<String> {
        let base = format!("@opencode/cli-{}-{}", self.os.as_str(), self.arch.as_str());
        let baseline = self.arch == Arch::X64 && !self.avx2;
        match (self.os, self.arch) {
            (Os::Linux, Arch::X64) => match (self.libc == Libc::Musl, baseline) {
                (true, true) => vec![
                    format!("{base}-baseline-musl"),
                    format!("{base}-musl"),
                    format!("{base}-baseline"),
                    base,
                ],
                (true, false) => vec![
                    format!("{base}-musl"),
                    format!("{base}-baseline-musl"),
                    base.clone(),
                    format!("{base}-baseline"),
                ],
                (false, true) => vec![
                    format!("{base}-baseline"),
                    base.clone(),
                    format!("{base}-baseline-musl"),
                    format!("{base}-musl"),
                ],
                (false, false) => vec![
                    base.clone(),
                    format!("{base}-baseline"),
                    format!("{base}-musl"),
                    format!("{base}-baseline-musl"),
                ],
            },
            (Os::Linux, Arch::Arm64) => {
                if self.libc == Libc::Musl {
                    vec![format!("{base}-musl"), base]
                } else {
                    vec![base.clone(), format!("{base}-musl")]
                }
            }
            (Os::Macos, Arch::X64) => {
                if baseline {
                    vec![format!("{base}-baseline"), base]
                } else {
                    vec![base.clone(), format!("{base}-baseline")]
                }
            }
            (Os::Macos, Arch::Arm64) => vec![base],
            (Os::Windows, Arch::X64) => {
                if baseline {
                    vec![format!("{base}-baseline"), base]
                } else {
                    vec![base.clone(), format!("{base}-baseline")]
                }
            }
            (Os::Windows, Arch::Arm64) => vec![
                base,
                "@opencode/cli-windows-x64-baseline".into(),
                "@opencode/cli-windows-x64".into(),
            ],
        }
    }

    /// Candidate Rust target triples for OpenAI Codex prebuilt GitHub release assets.
    pub fn codex_target_triples(self) -> Vec<&'static str> {
        match (self.os, self.arch) {
            (Os::Linux, Arch::X64) => {
                if self.libc == Libc::Musl {
                    vec!["x86_64-unknown-linux-musl", "x86_64-unknown-linux-gnu"]
                } else {
                    vec!["x86_64-unknown-linux-gnu", "x86_64-unknown-linux-musl"]
                }
            }
            (Os::Linux, Arch::Arm64) => {
                if self.libc == Libc::Musl {
                    vec!["aarch64-unknown-linux-musl", "aarch64-unknown-linux-gnu"]
                } else {
                    vec!["aarch64-unknown-linux-gnu", "aarch64-unknown-linux-musl"]
                }
            }
            (Os::Macos, Arch::Arm64) => vec!["aarch64-apple-darwin"],
            (Os::Macos, Arch::X64) => vec!["x86_64-apple-darwin"],
            (Os::Windows, Arch::X64) => vec!["x86_64-pc-windows-msvc"],
            (Os::Windows, Arch::Arm64) => vec!["aarch64-pc-windows-msvc", "x86_64-pc-windows-msvc"],
        }
    }
}

fn detect_linux_musl() -> bool {
    if Path::new("/etc/alpine-release").is_file() {
        return true;
    }
    if let Ok(entries) = fs::read_dir("/lib") {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s.starts_with("libc.musl-") && s.ends_with(".so.1") {
                return true;
            }
        }
    }
    false
}

fn detect_avx2(arch: Arch) -> bool {
    if arch != Arch::X64 {
        return false;
    }
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        std::arch::is_x86_feature_detected!("avx2")
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        false
    }
}

pub fn ensure_private_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn check_secret_permissions(file: &Path) -> Result<()> {
    if !file.is_file() {
        return Err(Error::msg(format!(
            "Credential file does not exist: {}",
            file.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(file)?.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(Error::msg(format!(
                "Credential must be an owner-only file (0600): {}",
                file.display()
            )));
        }
    }
    Ok(())
}

pub fn chmod_executable(file: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(file, fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    {
        let _ = file;
    }
    Ok(())
}

pub fn verify_executable_magic(file: &Path, os: Os) -> Result<()> {
    use std::io::Read;
    let mut f = File::open(file)?;
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic)?;
    let valid = match os {
        Os::Linux => magic == [0x7f, b'E', b'L', b'F'],
        Os::Macos => matches!(
            magic,
            [0xcf, 0xfa, 0xed, 0xfe]
                | [0xfe, 0xed, 0xfa, 0xcf]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xbe, 0xba, 0xfe, 0xca]
        ),
        Os::Windows => magic[0] == b'M' && magic[1] == b'Z',
    };
    if !valid {
        return Err(Error::msg(format!(
            "Downloaded binary is not a valid {} executable: {}",
            os.as_str(),
            file.display()
        )));
    }
    Ok(())
}

pub fn atomic_write(path: &Path, content: &[u8], mode: u32) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::msg(format!("Invalid file path: {}", path.display())))?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".tmp-")
        .tempfile_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
    }
    tmp.write_all(content)?;
    tmp.as_file().sync_all()?;
    match tmp.persist(path) {
        Ok(_) => Ok(()),
        Err(err) => {
            // On Windows, replacing an existing file can fail if target exists; remove & retry.
            #[cfg(windows)]
            {
                let _ = fs::remove_file(path);
                err.file
                    .persist(path)
                    .map(|_| ())
                    .map_err(|e| Error::msg(format!("Failed writing {}: {}", path.display(), e)))
            }
            #[cfg(not(windows))]
            {
                Err(Error::msg(format!(
                    "Failed writing {}: {}",
                    path.display(),
                    err
                )))
            }
        }
    }
}

pub fn atomic_write_str(path: &Path, content: &str, mode: u32) -> Result<()> {
    atomic_write(path, content.as_bytes(), mode)
}

pub fn write_json_pretty<T: serde::Serialize>(path: &Path, value: &T, mode: u32) -> Result<()> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    atomic_write_str(path, &text, mode)
}

/// Cross-platform exclusive file lock using Rust stdlib `File::lock()`.
pub struct FileLock {
    _file: File,
}

impl FileLock {
    pub fn acquire(lock_path: &Path) -> Result<Self> {
        if let Some(parent) = lock_path.parent() {
            ensure_private_dir(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(lock_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(lock_path, fs::Permissions::from_mode(0o600));
        }
        file.lock()
            .map_err(|e| Error::msg(format!("Failed to acquire lock {}: {e}", lock_path.display())))?;
        Ok(Self { _file: file })
    }
}

/// Locate an executable on PATH (checking PATHEXT on Windows).
pub fn which(name: &str) -> Option<PathBuf> {
    let candidate = Path::new(name);
    if candidate.components().count() > 1 {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    std::env::split_paths(&path_var).find_map(|dir| executable_in(&dir, name))
}

pub(crate) fn executable_in(dir: &Path, name: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    let exts = std::env::var("PATHEXT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());

    #[cfg(windows)]
    { windows_executable(dir, name, &exts) }
    #[cfg(not(windows))]
    {
        let direct = dir.join(name);
        is_executable_file(&direct).then_some(direct)
    }
}

// Extensionless shims next to npm.cmd can be Unix scripts.
#[cfg(any(windows, test))]
fn windows_executable(dir: &Path, name: &str, pathext: &str) -> Option<PathBuf> {
    if Path::new(name).extension().is_some() {
        let direct = dir.join(name);
        return direct.is_file().then_some(direct);
    }
    pathext
        .split(';')
        .map(str::trim)
        .filter(|ext| ext.starts_with('.') && ext.len() > 1)
        .map(|ext| dir.join(format!("{name}{}", ext.to_ascii_lowercase())))
        .find(|path| path.is_file())
}

#[cfg(not(windows))]
fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Replace the current process on Unix or run as foreground child on Windows.
pub fn exec_replace(
    program: &Path,
    args: &[String],
    env: &BTreeMap<String, String>,
) -> Result<i32> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    cmd.env_clear();
    cmd.envs(env);

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let _ = crate::updates::notice();
        let err = cmd.exec();
        Err(Error::msg(format!(
            "Failed to execute {}: {err}",
            program.display()
        )))
    }
    #[cfg(not(unix))]
    {
        let status = cmd.status().map_err(|err| {
            Error::msg(format!("Failed to execute {}: {err}", program.display()))
        })?;
        Ok(status.code().unwrap_or(1))
    }
}

/// Check if stdin is an interactive terminal.
pub fn stdin_is_tty() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal()
}

/// Read current process environment into a sorted map.
pub fn current_env() -> BTreeMap<String, String> {
    std::env::vars().collect()
}

/// Expand leading `~` to the user's home directory.
pub fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        if let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) {
            return home.join(rest);
        }
    } else if raw == "~"
        && let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) {
            return home;
        }
    PathBuf::from(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_lookup_skips_shell_shims_and_respects_pathext() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for file in ["npm", "npm.cmd", "npm.exe"] {
            fs::write(dir.join(file), "").unwrap();
        }
        let find = |name, exts| windows_executable(dir, name, exts);
        assert_eq!(find("npm", ".CMD;.EXE"), Some(dir.join("npm.cmd")));
        assert_eq!(find("npm", ".EXE;.CMD"), Some(dir.join("npm.exe")));
        assert_eq!(find("npm.exe", ".CMD"), Some(dir.join("npm.exe")));
        assert_eq!(find("npm", ".BAT"), None);
    }
}
