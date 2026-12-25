use std::fs;

use harness_core::cloud::CloudPolicy;
use harness_core::config::{EndpointConfig, ModelDefaults};
use harness_core::discovery::ModelInfo;
use harness_core::paths::HarnessPaths;
use qwencode_harness::{configure, native_selection};

#[test]
fn qwencode_applies_universal_timeouts_without_sparks_prefix_hack() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::from_root(tmp.path());
    let home = paths.harness_home("qwencode");

    let m = ModelInfo::synthetic("local-qwen-coder", &ModelDefaults::default(), &[]);
    let ep = EndpointConfig {
        name: "local".into(),
        base_url: "http://127.0.0.1:8080/v1".into(),
        disable_client_timeouts: true,
        ..Default::default()
    };
    configure(
        &home,
        &[m],
        Some("local-qwen-coder"),
        Some("high"),
        &ep,
        &CloudPolicy::default(),
        &paths,
    )
    .unwrap();
    assert_eq!(native_selection(&home).as_deref(), Some("local-qwen-coder"));

    let data: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(home.join("settings.json")).unwrap()).unwrap();
    let gen_cfg = &data["modelProviders"]["llm"][0]["generationConfig"];
    assert_eq!(gen_cfg["timeout"], 0);
    assert_eq!(gen_cfg["streamIdleTimeoutMs"], 0);
    assert_eq!(gen_cfg["reasoning"]["effort"], "high");
}
