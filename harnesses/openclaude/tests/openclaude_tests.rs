use std::collections::BTreeMap;
use std::fs;

use harness_core::cloud::CloudPolicy;
use harness_core::config::{EndpointConfig, ModelDefaults, ModelOverrideRule};
use harness_core::discovery::ModelInfo;
use harness_core::paths::HarnessPaths;
use openclaude_harness::{build_env, configure, ensure_router_plugin, native_selection};

#[test]
fn openclaude_uses_isolated_home_and_generic_profiles_without_hardcoded_models() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::from_root(tmp.path());
    let home = paths.harness_home("openclaude");

    let overrides = vec![ModelOverrideRule {
        pattern: "custom-big-*".into(),
        claude_profile: Some("claude-opus-4-7".into()),
        context_window: Some(262_144),
        ..Default::default()
    }];
    let m1 = ModelInfo::synthetic("qwen3:32b", &ModelDefaults::default(), &overrides);
    let m2 = ModelInfo::synthetic("custom-big-model", &ModelDefaults::default(), &overrides);

    let ep = EndpointConfig {
        name: "ollama".into(),
        base_url: "http://127.0.0.1:11434/v1".into(),
        ..Default::default()
    };

    configure(&home, &[m1, m2], Some("qwen3:32b"), &ep).unwrap();
    assert_eq!(native_selection(&home).as_deref(), Some("qwen3:32b"));

    let settings: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(home.join("settings.json")).unwrap()).unwrap();
    let opts = settings["modelPicker"]["options"].as_array().unwrap();
    assert_eq!(opts[0]["model"], "qwen3:32b");
    assert_eq!(opts[0]["behavesAs"], "claude-sonnet-4-20250514");
    assert_eq!(opts[1]["behavesAs"], "claude-opus-4-7");

    let env = build_env(
        &BTreeMap::from([
            ("ANTHROPIC_API_KEY".into(), "leaked".into()),
            ("OTEL_EXPORTER_OTLP_ENDPOINT".into(), "http://bad".into()),
        ]),
        &home,
        Some(&ep),
        Some("qwen3:32b"),
        Some("local-no-key"),
        &CloudPolicy::default(),
        &paths,
    )
    .unwrap();
    assert_eq!(env["CLAUDE_CONFIG_DIR"], home.display().to_string());
    assert_eq!(env["ANTHROPIC_BASE_URL"], "http://127.0.0.1:11434");
    assert!(!env.contains_key("ANTHROPIC_API_KEY"));
    assert!(!env.contains_key("OTEL_EXPORTER_OTLP_ENDPOINT"));

    let plugin = ensure_router_plugin(&paths).unwrap();
    assert!(plugin.join("hooks/register.js").is_file());
    let js = fs::read_to_string(plugin.join("hooks/register.js")).unwrap();
    assert!(js.contains("OPENCLAUDE_HARNESS_BIN"));
    assert!(!js.contains("llm_harnesses.cli"));
}
