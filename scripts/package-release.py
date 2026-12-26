"""Build and cross-check standalone and complete wrapper archives for a stable tag."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tomllib
import zipfile

BINS = "llm-harnesses openclaude opencodex opencode opencode2 qwencode qwen pi omp dsh dsh-web hermes vibe vibe-acp".split()
TARGETS = ("x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu",
           "x86_64-apple-darwin", "aarch64-apple-darwin", "x86_64-pc-windows-msvc")
DIST = Path("dist")
VERSION = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["package"]["version"]


def package(target, root):
    windows = "windows" in target
    DIST.mkdir(exist_ok=True)
    with tarfile.open(DIST / f"llm-harnesses-bundle-{target}.tar.gz", "w:gz") as bundle:
        for binary in BINS:
            name = binary + (".exe" if windows else "")
            path = root / name
            marker = subprocess.check_output([path, "--wrapper-version"], text=True).strip()
            if marker != f"llm-harnesses:wrapper-v1:{VERSION}":
                raise ValueError(f"Unexpected version of {binary}")
            bundle.add(path, arcname=name)
            if windows:
                with zipfile.ZipFile(DIST / f"{binary}-{target}.zip", "w", zipfile.ZIP_DEFLATED) as z:
                    z.write(path, name)
            else:
                with tarfile.open(DIST / f"{binary}-{target}.tar.gz", "w:gz") as t:
                    t.add(path, arcname=name)


def verify(target):
    windows = "windows" in target
    suffix = ".zip" if windows else ".tar.gz"
    with tarfile.open(DIST / f"llm-harnesses-bundle-{target}.tar.gz") as bundle:
        names = [b + (".exe" if windows else "") for b in BINS]
        if bundle.getnames() != names:
            raise ValueError("Incomplete bundle")
        for binary, name in zip(BINS, names):
            path = DIST / f"{binary}-{target}{suffix}"
            if windows:
                with zipfile.ZipFile(path) as z:
                    data = z.read(name)
            else:
                with tarfile.open(path) as t:
                    data = t.extractfile(name).read()
            if not data or data != bundle.extractfile(name).read():
                raise ValueError(f"Bundle mismatch for {binary}")


def manifest(tag):
    if tag != "v" + VERSION:
        raise ValueError("Release tag must match Cargo.toml")
    for target in TARGETS:
        verify(target)
    files = sorted(DIST.glob("*.tar.gz")) + sorted(DIST.glob("*.zip"))
    if len(files) != len(TARGETS) * (1 + len(BINS)):
        raise ValueError("Unexpected asset count")
    assets = {f.name: {"sha256": hashlib.sha256(f.read_bytes()).hexdigest(),
                       "size": f.stat().st_size} for f in files}
    metadata = DIST / "wrappers.json"
    metadata.write_text(json.dumps({"version": VERSION, "assets": assets}, indent=2) + "\n")
    (DIST / "SHA256SUMS").write_text("".join(
        f"{hashlib.sha256(f.read_bytes()).hexdigest()}  {f.name}\n" for f in [*files, metadata]))


if __name__ == "__main__":
    if sys.argv[1] == "manifest":
        manifest(sys.argv[2])
    else:
        package(sys.argv[1], Path(sys.argv[2]))
        verify(sys.argv[1])
