use harness_core::cloud::{CloudConfig, CloudMode, CloudPolicy};
use harness_core::config::{EndpointConfig, ModelDefaults};
use harness_core::discovery::ModelInfo;
use harness_core::paths::HarnessPaths;
use hermes_harness::{configure, native_selection};

#[test]
fn hermes_is_local_by_default_and_gates_cloud_providers_by_policy() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::from_root(tmp.path());
    let home = paths.harness_home("hermes");

    let m = ModelInfo::synthetic("local-model", &ModelDefaults::default(), &[]);
    let ep = EndpointConfig {
        name: "local".into(),
        base_url: "http://127.0.0.1:8080/v1".into(),
        ..Default::default()
    };

    // Cloud provider rejected by default.
    let err = configure(
        &home,
        std::slice::from_ref(&m),
        Some("openai:gpt-4.1"),
        None,
        None,
        &ep,
        &CloudPolicy::default(),
    );
    assert!(err.is_err());

    // Local model succeeds by default.
    configure(
        &home,
        std::slice::from_ref(&m),
        Some("local-model"),
        None,
        None,
        &ep,
        &CloudPolicy::default(),
    )
    .unwrap();
    assert_eq!(native_selection(&home).as_deref(), Some("local-model"));

    // Opt-in allowlist unlocks openai cleanly without hardcoded lists.
    let cloud = CloudPolicy::resolve(
        &CloudConfig {
            mode: CloudMode::Allowlist,
            providers: vec!["openai".into()],
            ..Default::default()
        },
        None,
        &[],
    );
    configure(
        &home,
        &[m],
        Some("openai:gpt-4.1"),
        None,
        None,
        &ep,
        &cloud,
    )
    .unwrap();
    assert_eq!(native_selection(&home).as_deref(), Some("openai-api:gpt-4.1"));
}
