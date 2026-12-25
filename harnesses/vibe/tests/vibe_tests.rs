use std::fs;

use harness_core::cloud::{CloudConfig, CloudMode, CloudPolicy};
use harness_core::config::{EndpointConfig, ModelDefaults};
use harness_core::discovery::ModelInfo;
use harness_core::paths::HarnessPaths;
use vibe_harness::{configure, native_selection};

#[test]
fn vibe_preserves_user_prefs_and_gates_mistral_cloud_by_policy() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::from_root(tmp.path());
    let home = paths.harness_home("vibe");
    fs::create_dir_all(&home).unwrap();
    fs::write(
        home.join("config.toml"),
        "enable_mcp = true\nenable_auto_approve = false\ncustom_user_flag = \"keep-me\"\n",
    )
    .unwrap();

    let m = ModelInfo::synthetic("devstral-local", &ModelDefaults::default(), &[]);
    let ep = EndpointConfig {
        name: "local".into(),
        base_url: "http://127.0.0.1:8080/v1".into(),
        ..Default::default()
    };

    let cfg_path = configure(
        &home,
        std::slice::from_ref(&m),
        Some("devstral-local"),
        &ep,
        &CloudPolicy::default(),
    )
    .unwrap();
    assert_eq!(native_selection(&home).as_deref(), Some("devstral-local"));
    let text = fs::read_to_string(&cfg_path).unwrap();
    assert!(text.contains("enable_mcp = true"));
    assert!(text.contains("enable_auto_approve = false"));
    assert!(text.contains("custom_user_flag = \"keep-me\""));
    assert!(text.contains("enable_model_catalog = false"));
    assert!(text.contains("enable_telemetry = false"));

    let cloud = CloudPolicy::resolve(
        &CloudConfig {
            mode: CloudMode::Allowlist,
            providers: vec!["mistral".into()],
            ..Default::default()
        },
        None,
        &[],
    );
    configure(&home, &[m], Some("devstral-local"), &ep, &cloud).unwrap();
    let text2 = fs::read_to_string(&cfg_path).unwrap();
    assert!(text2.contains("enable_model_catalog = true"));
    assert!(text2.contains("enable_mcp = true"));
    assert!(text2.contains("enable_telemetry = false"));
}
