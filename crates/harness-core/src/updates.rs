//! Stable wrapper updates are independent of upstream harness installations.
use crate::{
    Error, Result, http_client, installer,
    paths::HarnessPaths,
    platform::{self, Arch, FileLock, Libc, Os, Platform},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPO: &str = "evanq123/llm-harnesses";
const BINS: &[&str] = &[
    "llm-harnesses",
    "openclaude",
    "opencodex",
    "opencode",
    "opencode2",
    "qwencode",
    "qwen",
    "pi",
    "omp",
    "dsh",
    "dsh-web",
    "hermes",
    "vibe",
    "vibe-acp",
];
const MARK: &str = "llm-harnesses:wrapper-v1:";
fn version(s: &str) -> Result<[u64; 3]> {
    let invalid = || Error::msg("Expected a stable major.minor.patch version");
    let mut parts = s.split('.');
    let mut v = [0; 3];
    for n in &mut v {
        let x = parts.next().ok_or_else(invalid)?;
        *n = x.parse().map_err(|_| invalid())?;
        if n.to_string() != x {
            return Err(invalid());
        }
    }
    if parts.next().is_some() {
        return Err(invalid());
    }
    Ok(v)
}
fn target(p: Platform) -> Result<String> {
    let suffix = match p.os {
        Os::Linux if p.libc == Libc::Gnu => "unknown-linux-gnu",
        Os::Macos => "apple-darwin",
        Os::Windows if p.arch == Arch::X64 => "pc-windows-msvc",
        _ => return Err(Error::msg("No compatible wrapper release target")),
    };
    Ok(format!("{}-{suffix}", p.arch.rust_arch()))
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
}
#[derive(Deserialize)]
struct Release {
    tag_name: String,
    prerelease: bool,
    draft: bool,
    assets: Vec<Asset>,
}
impl Release {
    fn stable(&self) -> Result<&str> {
        if self.prerelease || self.draft {
            return Err(Error::msg("Not a stable release"));
        }
        let v = self
            .tag_name
            .strip_prefix('v')
            .ok_or_else(|| Error::msg("Missing version tag"))?;
        version(v)?;
        Ok(v)
    }
    fn fetch(pin: Option<&str>, seconds: u64) -> Result<Self> {
        let endpoint = if let Some(v) = pin {
            version(v)?;
            format!("tags/v{v}")
        } else {
            "latest".into()
        };
        let url = format!("https://api.github.com/repos/{REPO}/releases/{endpoint}");
        let release: Self = serde_json::from_value(http_client::get_json(&url, None, seconds)?)?;
        let v = release.stable()?;
        if pin.is_some_and(|p| p != v) {
            return Err(Error::msg("Unexpected release tag"));
        }
        Ok(release)
    }
    fn bundle(&self, p: Platform) -> Result<(&Asset, &str)> {
        let name = format!("llm-harnesses-bundle-{}.tar.gz", target(p)?);
        let asset = self
            .assets
            .iter()
            .find(|a| a.name == name && (1..=512 * 1024 * 1024).contains(&a.size))
            .ok_or_else(|| Error::msg(format!("Missing compatible release bundle {name}")))?;
        let digest = asset
            .digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
            .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| Error::msg("Missing GitHub SHA-256 digest"))?;
        Ok((asset, digest))
    }
}
#[derive(Default, Deserialize, Serialize)]
struct Notice {
    checked: u64,
    notified: Option<String>,
}
impl Notice {
    fn due(&self, now: u64) -> bool {
        self.checked == 0 || self.checked > now || now - self.checked >= 86400
    }
    fn record(&mut self, latest: &str) -> Result<bool> {
        if version(latest)? <= version(VERSION)? || self.notified.as_deref() == Some(latest) {
            return Ok(false);
        }
        self.notified = Some(latest.into());
        Ok(true)
    }
}
fn quiet(args: &[String]) -> bool {
    args.iter().any(|a| {
        matches!(
            a.as_str(),
            "catalog"
                | "list"
                | "status"
                | "config"
                | "self-update"
                | "self-rollback"
                | "--wrapper-version"
                | "--version"
                | "-V"
                | "--acp"
                | "acp"
                | "--orca-models-json"
                | "--print"
                | "-p"
                | "exec"
                | "--headless"
                | "--non-interactive"
                | "--output-format"
                | "--format"
                | "--quiet"
                | "-q"
        ) || a.contains("json")
            || a.starts_with("--output-format=")
            || a.starts_with("--format=")
    })
}
pub(crate) fn notice() -> Result<()> {
    if !io::stderr().is_terminal()
        || !io::stdout().is_terminal()
        || !io::stdin().is_terminal()
        || [
            "CI",
            "LLM_HARNESSES_NO_UPDATE_CHECK",
            "LLM_HARNESSES_DISABLE_UPDATE_CHECK",
        ]
        .iter()
        .any(|k| std::env::var_os(k).is_some())
        || std::env::current_exe()?
            .file_stem()
            .is_some_and(|n| n == "vibe-acp")
        || quiet(&std::env::args().skip(1).collect::<Vec<_>>())
    {
        return Ok(());
    }
    let cache = HarnessPaths::resolve().cache_dir.join("wrappers");
    let _lock = FileLock::acquire(&cache.join("notice.lock"))?;
    let file = cache.join("notice.json");
    let mut state: Notice = fs::read(&file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let now = installer::now_secs() as u64;
    if !state.due(now) {
        return Ok(());
    }
    state.checked = now;
    platform::write_json_pretty(&file, &state, 0o600)?;
    let r = Release::fetch(None, 2)?;
    r.bundle(Platform::current()?)?;
    let latest = r.stable()?;
    if state.record(latest)? {
        platform::write_json_pretty(&file, &state, 0o600)?;
        eprintln!(
            "[notice] llm-harnesses {VERSION} → {latest} available. Run llm-harnesses self-update"
        );
    }
    Ok(())
}

fn names(p: Platform) -> BTreeSet<String> {
    BINS.iter().map(|n| p.exe_name(n)).collect()
}
fn recognized(path: &Path, os: Os) -> Result<bool> {
    if !path.try_exists()?
        || !path.symlink_metadata()?.is_file()
        || path.metadata()?.len() > 128 * 1024 * 1024
        || platform::verify_executable_magic(path, os).is_err()
    {
        return Ok(false);
    }
    let bytes = fs::read(path)?;
    let contains = |s: &str| bytes.windows(s.len()).any(|w| w == s.as_bytes());
    Ok(contains(MARK)
        || [
            "LLM_HARNESSES_ROOT",
            "LLM_HARNESS_HOME",
            "LLM_GATEWAY_URL",
            "LLM_CATALOG_FILE",
        ]
        .into_iter()
        .all(contains))
}
fn extract(path: &Path, stage: &Path, p: Platform, ver: &str) -> Result<()> {
    let mut expected = names(p);
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(fs::File::open(path)?));
    for entry in tar.entries()? {
        let mut e = entry?;
        let name = String::from_utf8(e.path_bytes().to_vec())
            .map_err(|_| Error::msg("Invalid asset name"))?;
        if !expected.remove(&name)
            || !e.header().entry_type().is_file()
            || e.size() > 128 * 1024 * 1024
        {
            return Err(Error::msg("Unexpected wrapper archive member"));
        }
        let dest = stage.join(name);
        let mut out = fs::File::create_new(&dest)?;
        if io::copy(&mut e, &mut out)? != e.size() {
            return Err(Error::msg("Truncated wrapper"));
        }
        drop(out);
        platform::chmod_executable(&dest)?;
        if !recognized(&dest, p.os)? {
            return Err(Error::msg("Invalid wrapper binary"));
        }
        let check = std::process::Command::new(&dest)
            .arg("--wrapper-version")
            .output()?;
        if !check.status.success()
            || String::from_utf8_lossy(&check.stdout).trim() != format!("{MARK}{ver}")
        {
            return Err(Error::msg("Wrapper release version mismatch"));
        }
    }
    if !expected.is_empty() {
        return Err(Error::msg("Incomplete wrapper bundle"));
    }
    Ok(())
}
#[derive(Serialize, Deserialize)]
struct CopyRecord {
    name: String,
    mirror: bool,
    old: String,
    new: String,
}
fn mirror_path(p: Platform) -> PathBuf {
    crate::paths::user_home_dir()
        .join(".opencode/bin")
        .join(p.exe_name("opencode"))
}
fn destination(dir: &Path, p: Platform, r: &CopyRecord) -> Result<PathBuf> {
    if !names(p).contains(&r.name) || (r.mirror && r.name != p.exe_name("opencode")) {
        return Err(Error::msg("Invalid rollback entry"));
    }
    Ok(if r.mirror {
        mirror_path(p)
    } else {
        dir.join(&r.name)
    })
}
fn replace(src: &Path, dest: &Path) -> Result<()> {
    #[cfg(windows)]
    if dest.canonicalize()? == std::env::current_exe()?.canonicalize()? {
        self_replace::self_replace(src)?;
        return Ok(());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dest.parent().unwrap())?;
    io::copy(&mut fs::File::open(src)?, &mut tmp)?;
    platform::chmod_executable(tmp.path())?;
    tmp.as_file().sync_all()?;
    tmp.persist(dest).map_err(|e| e.error)?;
    Ok(())
}
fn activate(
    dir: &Path,
    p: Platform,
    from: &Path,
    records: &[CopyRecord],
    reverse: bool,
) -> Result<()> {
    let mut changes = Vec::new();
    let undo = tempfile::tempdir_in(dir)?;
    for (index, r) in records.iter().enumerate() {
        let dest = destination(dir, p, r)?;
        let src = from.join(&r.name);
        let (before, after) = if reverse {
            (&r.new, &r.old)
        } else {
            (&r.old, &r.new)
        };
        if !recognized(&dest, p.os)?
            || !recognized(&src, p.os)?
            || installer::sha256_file(&dest)? != *before
            || installer::sha256_file(&src)? != *after
        {
            return Err(Error::msg(format!(
                "Wrapper changed or unrecognized: {}",
                r.name
            )));
        }
        let saved = undo.path().join(index.to_string());
        fs::copy(&dest, &saved)?;
        changes.push((dest, src, saved));
    }
    for (i, (dest, src, _)) in changes.iter().enumerate() {
        if let Err(err) = replace(src, dest) {
            for (prev, _, saved) in changes[..i].iter().rev() {
                if replace(saved, prev).is_err() {
                    return Err(Error::msg(format!(
                        "{err}. Recovery copies retained in {}",
                        undo.keep().display()
                    )));
                }
            }
            return Err(err);
        }
    }
    Ok(())
}
fn apply(dir: &Path, p: Platform, stage: &Path, state: &Path) -> Result<()> {
    let backup = tempfile::Builder::new()
        .prefix("previous-")
        .tempdir_in(state)?;
    let mut rows = vec![];
    for name in names(p) {
        let dest = dir.join(&name);
        if !recognized(&dest, p.os)? {
            continue;
        }
        let old = installer::sha256_file(&dest)?;
        let new = installer::sha256_file(&stage.join(&name))?;
        if old == new {
            continue;
        }
        fs::copy(&dest, backup.path().join(&name))?;
        if name == p.exe_name("opencode")
            && recognized(&mirror_path(p), p.os)?
            && installer::sha256_file(&mirror_path(p))? == old
        {
            rows.push(CopyRecord {
                name: name.clone(),
                mirror: true,
                old: old.clone(),
                new: new.clone(),
            });
        }
        rows.push(CopyRecord {
            name,
            mirror: false,
            old,
            new,
        });
    }
    if rows.is_empty() {
        println!("No installed wrappers need replacement.");
        return Ok(());
    }
    platform::write_json_pretty(&backup.path().join("manifest.json"), &rows, 0o600)?;
    let backup = backup.keep();
    let pointer = state.join("previous");
    let prior = fs::read_to_string(&pointer).ok();
    platform::atomic_write_str(
        &pointer,
        backup.file_name().unwrap().to_str().unwrap(),
        0o600,
    )?;
    if let Err(err) = activate(dir, p, stage, &rows, false) {
        if let Some(old) = prior {
            platform::atomic_write_str(&pointer, &old, 0o600)?
        } else {
            fs::remove_file(pointer)?
        }
        return Err(err);
    }
    println!(
        "Updated {} wrapper binaries. Use self-rollback to restore them.",
        rows.len()
    );
    Ok(())
}
fn rollback(dir: &Path, p: Platform, state: &Path) -> Result<()> {
    let pointer = state.join("previous");
    let name =
        fs::read_to_string(&pointer).map_err(|_| Error::msg("No previous wrapper installation"))?;
    if !name.starts_with("previous-") || name.contains(['/', '\\']) {
        return Err(Error::msg("Invalid backup name"));
    }
    let backup = state.join(name);
    let rows: Vec<CopyRecord> = serde_json::from_slice(&fs::read(backup.join("manifest.json"))?)?;
    activate(dir, p, &backup, &rows, true)?;
    fs::remove_file(pointer)?;
    println!("Restored {} wrapper binaries.", rows.len());
    Ok(())
}
fn verify(path: &Path, size: u64, digest: &str) -> Result<()> {
    if path.metadata()?.len() != size || installer::sha256_file(path)? != digest {
        return Err(Error::msg("Wrapper bundle size or SHA-256 mismatch"));
    }
    Ok(())
}
fn command(args: &[String]) -> Result<i32> {
    let p = Platform::current()?;
    if args[0] == "--wrapper-version" {
        println!("{MARK}{VERSION}");
        return Ok(0);
    }
    let exe = std::env::current_exe()?;
    let dir = exe.parent().unwrap();
    let state = dir.join(".llm-harnesses-updates");
    if args[0] == "self-rollback" {
        if args.len() != 1 {
            return Err(Error::msg("Usage: self-rollback"));
        }
        let _lock = FileLock::acquire(&state.join("update.lock"))?;
        rollback(dir, p, &state)?;
        return Ok(0);
    }
    let (check, pin) = match &args[1..] {
        [] => (false, None),
        [flag] if flag == "--check" => (true, None),
        [flag, v] if flag == "--version" => (false, Some(v.strip_prefix('v').unwrap_or(v))),
        _ => {
            return Err(Error::msg(
                "Usage: self-update [--check | --version VERSION]",
            ));
        }
    };
    let release = Release::fetch(pin, 10)?;
    let ver = release.stable()?;
    println!(
        "llm-harnesses {VERSION}, {} {ver}",
        if pin.is_some() {
            "requested"
        } else {
            "latest stable"
        }
    );
    if check || (pin.is_none() && version(ver)? < version(VERSION)?) {
        return Ok(0);
    }
    let (asset, digest) = release.bundle(p)?;
    let _lock = FileLock::acquire(&state.join("update.lock"))?;
    let url = format!(
        "https://github.com/{REPO}/releases/download/v{ver}/{}",
        asset.name
    );
    let file = state.join(format!("{digest}.tar.gz"));
    installer::download_resumable(&url, &file, Some(asset.size))?;
    if let Err(e) = verify(&file, asset.size, digest) {
        if file.metadata()?.len() >= asset.size {
            fs::remove_file(file)?
        }
        return Err(e);
    }
    let stage = tempfile::tempdir_in(&state)?;
    extract(&file, stage.path(), p, ver)?;
    apply(dir, p, stage.path(), &state)?;
    fs::remove_file(file)?;
    Ok(0)
}
pub(crate) fn run(f: impl FnOnce() -> Result<i32>) -> Result<i32> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if matches!(
        args.first().map(String::as_str),
        Some("self-update" | "self-rollback" | "--wrapper-version")
    ) {
        return command(&args);
    }
    let code = f()?;
    if code == 0 {
        let _ = notice();
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_once_per_day_and_notices_once_per_release() {
        let mut n = Notice::default();
        assert!(n.due(100));
        n.checked = 100;
        assert!(!n.due(86499));
        assert!(n.due(86500));
        assert!(!n.record(VERSION).unwrap());
        assert!(n.record("99.10.0").unwrap());
        assert!(!n.record("99.10.0").unwrap());
        assert!(n.record("99.11.0").unwrap());
        assert!(version("0.10.0").unwrap() > version("0.9.0").unwrap());
        for v in [
            "v1.0.0",
            "4.5",
            "01.0.0",
            "1.1.2-rc.1",
            "1.2.3/path",
            "latest",
        ] {
            assert!(version(v).is_err())
        }
        for flag in [
            "--orca-models-json",
            "--acp",
            "--output-format=stream-json",
            "catalog",
            "-p",
            "self-update",
        ] {
            assert!(quiet(&[flag.into()]))
        }
        assert!(!quiet(&["help".into()]));
    }
    #[test]
    fn releases_must_be_stable_and_hash_verified() {
        let p = Platform::current().unwrap();
        let mut r = Release {
            tag_name: "v1.2.3".into(),
            prerelease: true,
            draft: false,
            assets: vec![],
        };
        assert!(r.stable().is_err());
        r.prerelease = false;
        r.draft = true;
        assert!(r.stable().is_err());
        r.draft = false;
        assert_eq!(r.stable().unwrap(), "1.2.3");
        assert!(r.bundle(p).is_err());
        r.assets.push(Asset {
            name: format!("llm-harnesses-bundle-{}.tar.gz", target(p).unwrap()),
            size: 2,
            digest: None,
        });
        assert!(r.bundle(p).is_err());
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("asset");
        fs::write(&file, b"hi").unwrap();
        let hash = installer::sha256_file(&file).unwrap();
        r.assets[0].digest = Some(format!("sha256:{hash}"));
        verify(&file, 2, r.bundle(p).unwrap().1).unwrap();
        assert!(verify(&file, 1, &hash).is_err());
        fs::write(&file, b"no").unwrap();
        assert!(verify(&file, 2, &hash).is_err());
    }
    #[test]
    fn rollback_preserves_unrelated_binaries_and_refuses_drift() {
        let p = Platform::current().unwrap();
        let t = tempfile::tempdir().unwrap();
        let dir = t.path();
        let stage = dir.join("stage");
        fs::create_dir(&stage).unwrap();
        let state = dir.join("history");
        fs::create_dir(&state).unwrap();
        let wrapper = dir.join(p.exe_name("qwen"));
        let other = dir.join(p.exe_name("pi"));
        let mut old = match p.os {
            Os::Linux => b"\x7fELF".to_vec(),
            Os::Windows => b"MZ00".to_vec(),
            Os::Macos => vec![0xcf, 0xfa, 0xed, 0xfe],
        };
        old.extend_from_slice(MARK.as_bytes());
        let mut new = old.clone();
        new.push(1);
        fs::write(&wrapper, &old).unwrap();
        fs::write(&other, b"foreign").unwrap();
        fs::write(stage.join(p.exe_name("qwen")), &new).unwrap();
        apply(dir, p, &stage, &state).unwrap();
        assert_eq!(fs::read(&other).unwrap(), b"foreign");
        assert_eq!(fs::read(&wrapper).unwrap(), new);
        fs::write(&wrapper, b"drift").unwrap();
        assert!(rollback(dir, p, &state).is_err());
        assert_eq!(fs::read(&wrapper).unwrap(), b"drift");
        fs::write(&wrapper, &new).unwrap();
        rollback(dir, p, &state).unwrap();
        assert_eq!(fs::read(&wrapper).unwrap(), old);
        assert!(!dir.join(p.exe_name("qwencode")).exists());
    }
    #[test]
    fn reject_links_and_unknown_archive_members() {
        let p = Platform::current().unwrap();
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("archive");
        for (kind, name) in [
            (tar::EntryType::Symlink, p.exe_name("qwen")),
            (tar::EntryType::Regular, "unknown".into()),
        ] {
            let out = flate2::write::GzEncoder::new(
                fs::File::create(&file).unwrap(),
                flate2::Compression::fast(),
            );
            let mut tar = tar::Builder::new(out);
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(kind);
            h.set_size(0);
            h.set_mode(0o755);
            tar.append_data(&mut h, name, io::empty()).unwrap();
            tar.into_inner().unwrap().finish().unwrap();
            assert!(extract(&file, t.path(), p, VERSION).is_err());
        }
    }
}
