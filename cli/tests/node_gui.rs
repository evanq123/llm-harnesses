#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

fn program(dir: &Path, name: &str, script: &str) {
    fs::create_dir_all(dir).unwrap();
    let file = dir.join(name);
    fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn gui_runtime_follows_nvm_and_obeys_package_engines_and_overrides() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let nvm = home.join("nvm/versions/node");
    let path = home.join("path");
    let root = home.join("data/installations/dsh");
    let pkg = root.join("test/node_modules/@deepseek-ai/dsh");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(
        pkg.join("package.json"),
        r#"{"engines":{"node":"^24.22.3 || >=26.13.1"}}"#,
    )
    .unwrap();
    fs::write(pkg.join("bin.js"), "").unwrap();
    fs::write(root.join("state.json"), r#"{"current":"test"}"#).unwrap();
    fs::write(
        root.join("test/receipt.json"),
        r#"{"version":"1","binary":"node_modules/@deepseek-ai/dsh/bin.js"}"#,
    )
    .unwrap();
    let run = |cmd: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_llm-harnesses"));
        command
            .env_clear()
            .env("HOME", home)
            .env("PATH", &path)
            .env("LLM_HARNESS_HOME", home)
            .env("NVM_DIR", home.join("nvm"))
            .arg(cmd);
        command
    };
    let install = |dir: &Path, version: &str| {
        program(
            dir,
            "node",
            &format!("if [ \"$1\" = --version ]; then echo v{version}; else command -v node; fi"),
        );
    };
    let old = nvm.join("v24.22.3/bin");
    let next = nvm.join("v26.13.1/bin");
    install(&path, "22.23.0");
    install(&old, "24.22.3");
    let check = |expected: &Path| {
        let output = run("dsh").arg("--version").output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            expected.join("node").to_str().unwrap()
        );
    };
    check(&old);
    fs::remove_dir_all(&old).unwrap();
    install(&next, "26.13.1");
    check(&next);
    install(&path, "24.22.4");
    check(&path);
    let forced = run("dsh")
        .env("LLM_HARNESS_NODE", next.join("node"))
        .arg("--version")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(forced.stdout).unwrap().trim(),
        next.join("node").to_str().unwrap()
    );
    // A version probe can succeed even though /usr/bin/env node would pick another binary.
    fs::copy(next.join("node"), next.join("node.old")).unwrap();
    let misnamed = run("dsh")
        .env("LLM_HARNESS_NODE", next.join("node.old"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(!misnamed.status.success());
    assert!(String::from_utf8_lossy(&misnamed.stderr).contains("LLM_HARNESS_NODE"));
    install(&path, "20.1.0");
    let output = run("dsh")
        .env("LLM_HARNESS_NODE", path.join("node"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("^24.22.3"));
    assert!(
        run("list")
            .env("LLM_HARNESS_NODE", "missing")
            .output()
            .unwrap()
            .status
            .success()
    );
    fs::create_dir_all(home.join("config")).unwrap();
    let ca = home.join("config/local-ca.pem");
    fs::write(&ca, "fixture").unwrap();
    program(
        &next,
        "npm",
        r#"if [ "$1" = --version ]; then echo 10; else echo "$NODE_EXTRA_CA_CERTS" > "$HOME/npm-ca"; command -v node > "$HOME/npm-used"; exit 1; fi"#,
    );
    let output = run("openclaude")
        .arg("acp-install")
        .env("LLM_HARNESS_NPM", next.join("npm"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(
        fs::read_to_string(home.join("npm-ca")).unwrap().trim(),
        ca.to_str().unwrap()
    );
    assert_eq!(
        fs::read_to_string(home.join("npm-used")).unwrap().trim(),
        next.join("node").to_str().unwrap()
    );
}
