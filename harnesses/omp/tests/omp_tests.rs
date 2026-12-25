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
