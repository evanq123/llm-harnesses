use std::collections::BTreeMap;
use std::fs;

use harness_core::cloud::CloudPolicy;
use harness_core::config::{EndpointConfig, ModelDefaults, WireApi};
use harness_core::discovery::ModelInfo;
use harness_core::paths::HarnessPaths;
use opencodex_harness::{build_env, configure, native_selection};

#[test]
fn opencodex_supports_chat_and_responses_wire_api_in_isolated_codex_home() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::from_root(tmp.path());
    let home = paths.harness_home("opencodex");

    let m = ModelInfo::synthetic("qwen3:32b", &ModelDefaults::default(), &[]);
    let ep = EndpointConfig {
        name: "ollama".into(),
        base_url: "http://127.0.0.1:11434/v1".into(),
        wire_api: WireApi::Chat,
        ..Default::default()
    };

    configure(&home, &[m], Some("qwen3:32b"), &ep, true).unwrap();
    assert_eq!(native_selection(&home).as_deref(), Some("qwen3:32b"));

    let toml_text = fs::read_to_string(home.join("config.toml")).unwrap();
    assert!(toml_text.contains(r#"wire_api = "chat""#));
    assert!(toml_text.contains("http://127.0.0.1:11434/v1"));
    assert!(toml_text.contains("opencodex_model_router"));
    assert!(!toml_text.contains("llm_harnesses.router_plugin"));

    let env = build_env(
        &BTreeMap::from([("OPENAI_API_KEY".into(), "leaked".into())]),
        &home,
        Some("local-no-key"),
        &CloudPolicy::default(),
        &paths,
    )
    .unwrap();
    assert_eq!(env["CODEX_HOME"], home.display().to_string());
    assert!(!env.contains_key("OPENAI_API_KEY"));
}
