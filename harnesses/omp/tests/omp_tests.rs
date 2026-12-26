use std::fs;

use harness_core::cloud::{CloudConfig, CloudMode, CloudPolicy};
use harness_core::config::{EndpointConfig, ModelDefaults};
use harness_core::discovery::ModelInfo;
use harness_core::paths::HarnessPaths;
use omp_harness::{configure, native_selection};

#[test]
fn omp_configures_isolated_home_and_toggles_offline_with_cloud_policy() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::from_root(tmp.path());
    let home = paths.harness_home("omp");
    let m = ModelInfo::synthetic("qwen3:32b", &ModelDefaults::default(), &[]);
    let ep = EndpointConfig {
        name: "ollama".into(),
        base_url: "http://127.0.0.1:11434/v1".into(),
        ..Default::default()
    };

    configure(&home, std::slice::from_ref(&m), Some("qwen3:32b"), &ep, &CloudPolicy::default()).unwrap();
    assert_eq!(native_selection(&home).as_deref(), Some("qwen3:32b"));
    let local_cfg = fs::read_to_string(home.join("config.yml")).unwrap();
    assert!(local_cfg.contains("offline: true"));

    let cloud = CloudPolicy::resolve(
        &CloudConfig {
            mode: CloudMode::Allowlist,
            providers: vec!["openai".into()],
            ..Default::default()
        },
        None,
        &[],
    );
    configure(&home, &[m], Some("qwen3:32b"), &ep, &cloud).unwrap();
    let cloud_cfg = fs::read_to_string(home.join("config.yml")).unwrap();
    assert!(cloud_cfg.contains("offline: false"));
}

#[test]
fn orca_picker_uses_the_catalog_without_an_omp_install_or_config_writes() {
    use serde_json::{Value, json};
    use std::process::Command;

    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::from_root(tmp.path());
    let home = paths.harness_home("omp");
    fs::create_dir_all(&paths.config_dir).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(paths.config_file(), r#"
[endpoints.local]
catalog_file = "models.json"
auth = { mode = "none" }
[endpoints.local.compat]
exclude_models = ["hidden-*"]
"#).unwrap();
    let saved = "modelRoles:\n  default: llm/vendor/b:off\n";
    fs::write(home.join("config.yml"), saved).unwrap();
    let picker = |models: Value| {
        fs::write(paths.config_dir.join("models.json"), json!({"models": models}).to_string()).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_omp"))
            .env_clear()
            .env("LLM_HARNESS_HOME", tmp.path())
            .arg("--orca-models-json")
            .output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let result = picker(json!([
        {"id":"a"}, {"id":"vendor/b"}, {"id":"hidden-x"},
        {"id":"offline","available":false}, {"id":"embed","kind":"embedding"}
    ]));
    assert_eq!(result["selected"], "llm/vendor/b");
    assert_eq!(result["models"].as_array().unwrap().len(), 2);
    assert_eq!(result["models"][0]["id"], "llm/a");
    assert_eq!(picker(json!([])), json!({"selected":"","models":[]}));
    assert_eq!(fs::read_to_string(home.join("config.yml")).unwrap(), saved);
    assert!(!home.join("models.yml").exists());
}
