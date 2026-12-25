use std::collections::BTreeMap;
use std::fs;

use harness_core::cloud::{CloudConfig, CloudMode, CloudPolicy};
use harness_core::config::EndpointConfig;
use harness_core::paths::HarnessPaths;
use opencode_harness::{build_env, configure, ensure_router_plugin};

#[test]
fn opencode2_isolates_xdg_home_and_honors_cloud_policy() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::from_root(tmp.path());
    let home = paths.harness_home("opencode");
    let plugin_dir = ensure_router_plugin(&paths).unwrap();
    let cfg_file = configure(&home, &plugin_dir, None).unwrap();

    assert!(cfg_file.starts_with(&home));
    let ep = EndpointConfig {
        name: "ollama".into(),
        base_url: "http://127.0.0.1:11434/v1".into(),
        ..Default::default()
    };

    let cloud = CloudPolicy::resolve(
        &CloudConfig {
            mode: CloudMode::Allowlist,
            providers: vec!["anthropic".into(), "openrouter".into()],
            ..Default::default()
        },
        None,
        &[],
    );
    let env = build_env(
        &BTreeMap::from([
            ("ANTHROPIC_API_KEY".into(), "sk-ant".into()),
            ("OPENAI_API_KEY".into(), "sk-oai".into()),
        ]),
        &home,
        &cfg_file,
        &ep,
        "local-no-key",
        &cloud,
        &paths,
        None,
    )
    .unwrap();

    assert_eq!(env["XDG_CONFIG_HOME"], home.join("config").display().to_string());
    assert!(env.contains_key("ANTHROPIC_API_KEY"));
    assert!(!env.contains_key("OPENAI_API_KEY"));
    let policy: serde_json::Value =
        serde_json::from_str(&env["OPENCODE_HARNESS_CLOUD_POLICY"]).unwrap();
    assert_eq!(policy["mode"], "allowlist");
    assert!(policy["allowed"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "anthropic"));

    let js = fs::read_to_string(plugin_dir.join("index.mjs")).unwrap();
    assert!(js.contains("OPENCODE_HARNESS_CLOUD_POLICY"));
    assert!(!js.contains(".runtime/credentials/gateway/client-key"));
}
