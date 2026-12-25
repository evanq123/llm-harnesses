use std::collections::BTreeMap;
use std::fs;

use harness_core::cloud::{CloudConfig, CloudMode, CloudPolicy};
use harness_core::config::{EndpointConfig, ModelDefaults};
use harness_core::discovery::ModelInfo;
use harness_core::paths::HarnessPaths;
use pi_harness::{build_env, configure, native_selection, PI_PROVIDER};

#[test]
fn pi_isolates_home_embeds_extensions_and_respects_cloud_opt_in() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::from_root(tmp.path());
    let home = paths.harness_home("pi");

    let m = ModelInfo::synthetic("llama3.3", &ModelDefaults::default(), &[]);
    let ep = EndpointConfig {
        name: "local".into(),
        base_url: "http://127.0.0.1:8080/v1".into(),
        ..Default::default()
    };

    configure(&home, std::slice::from_ref(&m), &ep, &CloudPolicy::default(), &paths, true).unwrap();
    assert!(home.join("extensions/approve-for-me.ts").is_file());
    assert!(home.join("extensions/approve-for-me/config.json").is_file());
    assert_eq!(native_selection(&home).as_deref(), Some("llama3.3"));

    // Opting out of bundled extensions skips writing approve-for-me.ts.
    let home_no_ext = tmp.path().join("pi-no-ext");
    configure(
        &home_no_ext,
        std::slice::from_ref(&m),
        &ep,
        &CloudPolicy::default(),
        &paths,
        false,
    )
    .unwrap();
    assert!(!home_no_ext.join("extensions/approve-for-me.ts").exists());

    // Opt in to all cloud providers: PI_OFFLINE is omitted, cloud keys pass through.
    let all_cloud = CloudPolicy::resolve(
        &CloudConfig {
            mode: CloudMode::All,
            ..Default::default()
        },
        None,
        &[],
    );
    let env = build_env(
        &BTreeMap::from([("OPENAI_API_KEY".into(), "sk-test".into())]),
        &home,
        "local-no-key",
        &all_cloud,
        &paths,
    )
    .unwrap();
    assert_eq!(env["PI_CODING_AGENT_DIR"], home.display().to_string());
    assert!(env.contains_key("OPENAI_API_KEY"));
    assert!(!env.contains_key("PI_OFFLINE"));

    let models_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(home.join("models.json")).unwrap()).unwrap();
    assert!(models_json["providers"][PI_PROVIDER]["models"].is_array());
}
