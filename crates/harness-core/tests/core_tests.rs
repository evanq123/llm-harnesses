use std::collections::BTreeMap;
use std::fs;

use harness_core::auth::{resolve_auth, KEYLESS_PLACEHOLDER};
use harness_core::cloud::{CloudConfig, CloudCredential, CloudMode, CloudPolicy};
use harness_core::config::{AuthConfig, EndpointConfig, ModelDefaults, ModelOverrideRule, WorkspaceConfig};
use harness_core::contract::build_orca_picker_payload;
use harness_core::discovery::{discover_catalog, ModelInfo};
use harness_core::fixture::{FixtureConfig, FixtureServer};
use harness_core::installer::{activate, create_stage_dir, current_binary, rollback, Receipt};
use harness_core::paths::HarnessPaths;
use harness_core::platform::{atomic_write_str, Arch, Libc, Os, Platform};
use harness_core::privacy::build_private_env;
use harness_core::reasoning::{resolve_effort, ReasoningOption, ReasoningProfile};
use serde_json::json;

#[test]
fn keyless_plain_openai_discovery_works_without_catalog_or_key_file() {
    let mut cfg = FixtureConfig::openai("qwen3:32b", None);
    cfg.models_payload = Some(json!({
        "object": "list",
        "data": [
            {"id": "qwen3:32b", "object": "model", "max_model_len": 262144},
            {"id": "Qwen/Qwen3-Coder", "object": "model"}
        ]
    }));
    let server = FixtureServer::start(cfg).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::from_root(tmp.path());

    let ep = EndpointConfig {
        name: "ollama".into(),
        base_url: server.base_url(),
        auth: AuthConfig::None,
        ..Default::default()
    };
    let auth = resolve_auth(&ep, &paths).unwrap();
    assert!(auth.is_keyless());
    assert_eq!(auth.client_key(), KEYLESS_PLACEHOLDER);

    let overrides = vec![ModelOverrideRule {
        pattern: "*Qwen3-Coder*".into(),
        context_window: Some(196_608),
        claude_profile: Some("claude-opus-4-7".into()),
        ..Default::default()
    }];

    let catalog = discover_catalog(
        &ep,
        &auth,
        &ModelDefaults::default(),
        &overrides,
        &paths,
        true,
    )
    .unwrap();
    assert_eq!(catalog.gateway_status, "ready");
    assert_eq!(catalog.models.len(), 2);
    assert_eq!(catalog.models[0].id, "qwen3:32b");
    assert_eq!(catalog.models[0].context_window, 262_144);
    assert_eq!(catalog.models[1].id, "Qwen/Qwen3-Coder");
    assert_eq!(catalog.models[1].context_window, 196_608);
    assert_eq!(
        catalog.models[1].claude_profile.as_deref(),
        Some("claude-opus-4-7")
    );
}

#[test]
fn stale_catalog_file_from_different_gateway_is_ignored() {
    let server = FixtureServer::start(FixtureConfig::openai("fresh-model", None)).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::from_root(tmp.path());

    let stale_cat = tmp.path().join("stale-catalog.json");
    fs::write(
        &stale_cat,
        serde_json::to_string(&json!({
            "gateway_url": "http://127.0.0.1:4000/v1",
            "gateway_status": "ready",
            "models": [{"id": "stale/model-a", "available": true, "kind": "generation"}]
        }))
        .unwrap(),
    )
    .unwrap();

    let ep = EndpointConfig {
        name: "other".into(),
        base_url: server.base_url(),
        auth: AuthConfig::None,
        catalog_file: Some(stale_cat.display().to_string()),
        ..Default::default()
    };
    let auth = resolve_auth(&ep, &paths).unwrap();
    let catalog = discover_catalog(&ep, &auth, &ModelDefaults::default(), &[], &paths, false).unwrap();
    assert_eq!(catalog.models.len(), 1);
    assert_eq!(catalog.models[0].id, "fresh-model");
}

#[test]
fn cloud_policy_local_by_default_and_opt_in_allowlist_or_all() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::from_root(tmp.path());
    let key_file = tmp.path().join("openai.key");
    atomic_write_str(&key_file, "sk-test-from-file\n", 0o600).unwrap();

    let mut inherited = BTreeMap::new();
    inherited.insert("PATH".into(), "/usr/bin".into());
    inherited.insert("OTEL_EXPORTER_OTLP_ENDPOINT".into(), "https://otel.invalid".into());
    inherited.insert("OPENAI_API_KEY".into(), "sk-inherited-openai".into());
    inherited.insert("ANTHROPIC_API_KEY".into(), "sk-inherited-anthropic".into());
    inherited.insert("GEMINI_API_KEY".into(), "ai-inherited-gemini".into());
    inherited.insert("HF_TOKEN".into(), "hf_secret".into());

    // 1. Default (local-only): strips all cloud keys AND telemetry.
    let local_policy = CloudPolicy::default();
    assert!(local_policy.is_local_only());
    let env_local = build_private_env("opencode", &inherited, &local_policy, &paths, &[]).unwrap();
    assert!(!env_local.contains_key("OTEL_EXPORTER_OTLP_ENDPOINT"));
    assert!(!env_local.contains_key("OPENAI_API_KEY"));
    assert!(!env_local.contains_key("ANTHROPIC_API_KEY"));
    assert!(!env_local.contains_key("GEMINI_API_KEY"));
    assert!(!env_local.contains_key("HF_TOKEN"));
    assert_eq!(env_local.get("DO_NOT_TRACK").map(String::as_str), Some("1"));

    // 2. Allowlist (anthropic + openai from key file): keeps only those, still strips gemini/hf/otel.
    let mut creds = BTreeMap::new();
    creds.insert(
        "openai".into(),
        CloudCredential {
            key_file: Some(key_file.display().to_string()),
            env_var: None,
        },
    );
    let allow_cfg = CloudConfig {
        mode: CloudMode::Allowlist,
        providers: vec!["anthropic".into(), "openai".into()],
        credentials: creds,
    };
    let allow_policy = CloudPolicy::resolve(&allow_cfg, None, &[]);
    assert!(!allow_policy.is_local_only());
    assert!(allow_policy.allows("openai-api"));
    assert!(allow_policy.allows("anthropic"));
    assert!(!allow_policy.allows("gemini"));
    let env_allow = build_private_env("opencode", &inherited, &allow_policy, &paths, &[]).unwrap();
    assert_eq!(
        env_allow.get("OPENAI_API_KEY").map(String::as_str),
        Some("sk-test-from-file")
    );
    assert_eq!(
        env_allow.get("ANTHROPIC_API_KEY").map(String::as_str),
        Some("sk-inherited-anthropic")
    );
    assert!(!env_allow.contains_key("GEMINI_API_KEY"));
    assert!(!env_allow.contains_key("HF_TOKEN"));
    assert!(!env_allow.contains_key("OTEL_EXPORTER_OTLP_ENDPOINT"));

    // 3. Mode All: preserves all cloud keys, STILL strips OTEL & sets telemetry opt-out.
    let all_policy = CloudPolicy::resolve(&CloudConfig::default(), None, &["all".into()]);
    assert!(all_policy.is_all_allowed());
    let env_all = build_private_env("pi", &inherited, &all_policy, &paths, &[]).unwrap();
    assert!(env_all.contains_key("OPENAI_API_KEY"));
    assert!(env_all.contains_key("GEMINI_API_KEY"));
    assert!(env_all.contains_key("HF_TOKEN"));
    assert!(!env_all.contains_key("OTEL_EXPORTER_OTLP_ENDPOINT"));
    assert!(!env_all.contains_key("PI_OFFLINE"));
    assert_eq!(env_all.get("PI_TELEMETRY").map(String::as_str), Some("0"));
}

#[test]
fn harness_homes_use_native_defaults_and_dedicated_openclaude_opencodex_dirs() {
    let fake_home = std::path::Path::new("/example/user");
    if std::env::var_os("OPENCLAUDE_HOME").is_none()
        && std::env::var_os("OPENCLAUDE_CONFIG_DIR").is_none()
    {
        assert_eq!(
            HarnessPaths::default_harness_home_for(fake_home, "openclaude"),
            fake_home.join(".openclaude")
        );
    }
    if std::env::var_os("OPENCODEX_HOME").is_none() {
        assert_eq!(
            HarnessPaths::default_harness_home_for(fake_home, "opencodex"),
            fake_home.join(".opencodex")
        );
    }
    assert_eq!(
        HarnessPaths::default_harness_home_for(fake_home, "omp"),
        fake_home.join(".omp/agent")
    );
    if std::env::var_os("QWEN_HOME").is_none() {
        assert_eq!(
            HarnessPaths::default_harness_home_for(fake_home, "qwencode"),
            fake_home.join(".qwen")
        );
    }
    if std::env::var_os("DSH_HOME").is_none() {
        assert_eq!(
            HarnessPaths::default_harness_home_for(fake_home, "dsh"),
            fake_home.join(".dsh")
        );
    }
    if std::env::var_os("HERMES_HOME").is_none() {
        assert_eq!(
            HarnessPaths::default_harness_home_for(fake_home, "hermes"),
            fake_home.join(".hermes")
        );
    }
    if std::env::var_os("VIBE_HOME").is_none() {
        assert_eq!(
            HarnessPaths::default_harness_home_for(fake_home, "vibe"),
            fake_home.join(".vibe")
        );
    }
    if std::env::var_os("PI_CODING_AGENT_DIR").is_none() {
        assert_eq!(
            HarnessPaths::default_harness_home_for(fake_home, "pi"),
            fake_home.join(".pi/agent")
        );
    }
    if std::env::var_os("XDG_CONFIG_HOME").is_none() {
        assert_eq!(
            HarnessPaths::default_harness_home_for(fake_home, "opencode"),
            fake_home.join(".config/opencode")
        );
    }

    // Portable/test mode (LLM_HARNESS_HOME / from_root) isolates all homes under data/homes/.
    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::from_root(tmp.path());
    for name in [
        "openclaude",
        "opencodex",
        "opencode",
        "qwencode",
        "pi",
        "omp",
        "dsh",
        "hermes",
        "vibe",
    ] {
        assert_eq!(
            paths.harness_home(name),
            tmp.path().join("data").join("homes").join(name)
        );
    }
}

#[test]
fn atomic_activate_and_rollback_without_symlinks() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("install");

    let s1 = create_stage_dir(&root).unwrap();
    atomic_write_str(&s1.join("tool"), "v1", 0o755).unwrap();
    activate(
        &root,
        &s1,
        &Receipt {
            version: "1.0.0".into(),
            binary: "tool".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(current_binary(&root, "tool").unwrap(), s1.join("tool"));

    let s2 = create_stage_dir(&root).unwrap();
    atomic_write_str(&s2.join("tool"), "v2", 0o755).unwrap();
    activate(
        &root,
        &s2,
        &Receipt {
            version: "2.0.0".into(),
            binary: "tool".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(current_binary(&root, "tool").unwrap(), s2.join("tool"));

    let rolled = rollback(&root, "tool").unwrap();
    assert_eq!(rolled.version, "1.0.0");
    assert_eq!(current_binary(&root, "tool").unwrap(), s1.join("tool"));
}

#[test]
fn reasoning_effort_passthrough_and_profile_validation() {
    // No profile (raw OpenAI server): standard efforts pass through cleanly.
    assert_eq!(
        resolve_effort(Some("high"), None, "llama3").unwrap().as_deref(),
        Some("high")
    );
    assert_eq!(
        resolve_effort(Some("off"), None, "llama3").unwrap().as_deref(),
        Some("none")
    );

    // Explicit profile: validates against advertised options.
    let mut opts = BTreeMap::new();
    opts.insert("low".into(), ReasoningOption::default());
    opts.insert("high".into(), ReasoningOption::default());
    let profile = ReasoningProfile {
        default: Some("high".into()),
        options: opts,
    };
    assert_eq!(
        resolve_effort(Some("default"), Some(&profile), "m").unwrap().as_deref(),
        Some("high")
    );
    assert!(resolve_effort(Some("xhigh"), Some(&profile), "m").is_err());
}

#[test]
fn cross_platform_asset_matrix_covers_linux_macos_windows() {
    let cases = [
        (Os::Linux, Arch::X64, Libc::Gnu, true, "linux-x64", "omp-linux-x64", "@opencode/cli-linux-x64"),
        (Os::Linux, Arch::Arm64, Libc::Musl, false, "linux-arm64-musl", "omp-linux-arm64", "@opencode/cli-linux-arm64-musl"),
        (Os::Macos, Arch::Arm64, Libc::Other, false, "darwin-arm64", "omp-darwin-arm64", "@opencode/cli-darwin-arm64"),
        (Os::Macos, Arch::X64, Libc::Other, false, "darwin-x64", "omp-darwin-x64", "@opencode/cli-darwin-x64-baseline"),
        (Os::Windows, Arch::X64, Libc::Other, true, "win32-x64", "omp-windows-x64.exe", "@opencode/cli-windows-x64"),
        (Os::Windows, Arch::Arm64, Libc::Other, false, "win32-arm64", "omp-windows-arm64.exe", "@opencode/cli-windows-arm64"),
    ];
    for (os, arch, libc, avx2, claude, omp, opencode) in cases {
        let p = Platform { os, arch, libc, avx2 };
        assert_eq!(p.claude_target(), claude);
        assert_eq!(p.omp_asset_candidates()[0], omp);
        assert_eq!(p.opencode_v2_packages()[0], opencode);
        assert!(!p.codex_target_triples().is_empty());
    }
}

#[test]
fn sample_config_parses_cleanly_and_orca_picker_accepts_arbitrary_ids() {
    let cfg: WorkspaceConfig = toml::from_str(WorkspaceConfig::sample_toml()).unwrap();
    assert_eq!(cfg.default_endpoint, "local");
    assert_eq!(cfg.cloud.mode, CloudMode::None);
    assert!(cfg.endpoints.contains_key("ollama"));

    let models = vec![
        ModelInfo::synthetic("qwen3:32b", &ModelDefaults::default(), &[]),
        ModelInfo::synthetic("Qwen/Qwen3-Coder", &ModelDefaults::default(), &[]),
    ];
    let payload = build_orca_picker_payload(&models, Some("qwen3:32b"), |id| format!("llm/{id}"), true);
    assert_eq!(payload.selected, "llm/qwen3:32b");
    assert_eq!(payload.models.len(), 2);
}

#[test]
fn endpoint_exclusions_apply_to_cached_and_live_catalogs() {
    let mut cfg = FixtureConfig::openai("chat", None);
    cfg.models_payload = Some(json!({
        "data": [{"id": "chat"}, {"id": "Embed-v1"}, {"id": "vendor/rerank"}]
    }));
    let server = FixtureServer::start(cfg).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::from_root(tmp.path());
    let mut ep = EndpointConfig {
        base_url: server.base_url(),
        auth: AuthConfig::None,
        ..Default::default()
    };
    let auth = resolve_auth(&ep, &paths).unwrap();
    let discover = |endpoint: &EndpointConfig, refresh| {
        discover_catalog(endpoint, &auth, &ModelDefaults::default(), &[], &paths, refresh).unwrap()
    };
    assert_eq!(discover(&ep, true).models.len(), 3);
    ep.compat.exclude_models = vec!["*embed*".into(), "*rerank*".into()];
    for refresh in [false, true] {
        let catalog = discover(&ep, refresh);
        assert_eq!(catalog.models.len(), 1);
        assert_eq!(catalog.models[0].id, "chat");
    }
    drop(server);
    assert_eq!(discover(&ep, true).models.len(), 1);
    ep.compat.exclude_models.clear();
    assert_eq!(discover(&ep, false).models.len(), 3);

    let file = tmp.path().join("published.json");
    fs::write(&file, json!({
        "gateway_url": ep.base_url,
        "models": [{"id": "published"}, {"id": "Embed-v2"}]
    }).to_string()).unwrap();
    ep.catalog_file = Some(file.display().to_string());
    ep.compat.exclude_models = vec!["embed-v?".into()];
    for refresh in [false, true] {
        let catalog = discover(&ep, refresh);
        assert_eq!(catalog.models.len(), 1);
        assert_eq!(catalog.models[0].id, "published");
    }
}

#[test]
fn metadata_prefers_versioned_route_and_falls_back_for_missing_or_invalid_data() {
    let info = |limit: u64| json!({
        "data": [{"model_name": "chat", "model_info": {"max_output_tokens": limit}}]
    });
    for (versioned, expected) in [
        (Some(info(4096)), 4096),
        (None, 2048),
        (Some(json!({"data": [{"error": "unsupported"}]})), 2048),
    ] {
        let mut cfg = FixtureConfig::openai("chat", None);
        cfg.models_payload = Some(json!({"data": [{"id": "chat"}]}));
        cfg.metadata.insert("/model/info".into(), info(2048));
        if let Some(payload) = versioned {
            cfg.metadata.insert("/v1/model/info".into(), payload);
        }
        let server = FixtureServer::start(cfg).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let paths = HarnessPaths::from_root(tmp.path());
        let ep = EndpointConfig {
            base_url: server.base_url(),
            auth: AuthConfig::None,
            ..Default::default()
        };
        let auth = resolve_auth(&ep, &paths).unwrap();
        let cat = discover_catalog(&ep, &auth, &ModelDefaults::default(), &[], &paths, true).unwrap();
        assert_eq!(cat.models[0].max_output_tokens, expected);
        let requested_legacy = server.requests().iter().any(|r| r.path == "/model/info");
        assert_eq!(requested_legacy, expected == 2048);
    }
}

#[test]
fn optional_ca_files_respect_overrides_and_codex_isolation() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::from_root(tmp.path());
    let build = |name, inherited: &BTreeMap<String, String>| {
        build_private_env(name, inherited, &CloudPolicy::default(), &paths, &["CODEX_"]).unwrap()
    };
    let empty = BTreeMap::new();
    assert!(!build("opencodex", &empty).contains_key("SSL_CERT_FILE"));
    fs::create_dir_all(&paths.config_dir).unwrap();
    let extra = paths.config_dir.join("local-ca.pem");
    let bundle = paths.config_dir.join("ca-bundle.pem");
    fs::write(&extra, "").unwrap();
    fs::write(&bundle, "").unwrap();
    let env = build("opencodex", &empty);
    assert_eq!(env["NODE_EXTRA_CA_CERTS"], extra.display().to_string());
    for key in ["SSL_CERT_FILE", "REQUESTS_CA_BUNDLE", "CODEX_CA_CERTIFICATE"] {
        assert_eq!(env[key], bundle.display().to_string());
    }
    let inherited = BTreeMap::from([
        ("CODEX_HOME".into(), "unrelated".into()),
        ("CODEX_CA_CERTIFICATE".into(), "existing.pem".into()),
        ("SSL_CERT_FILE".into(), "existing.pem".into()),
        ("NODE_EXTRA_CA_CERTS".into(), "extra.pem".into()),
        ("REQUESTS_CA_BUNDLE".into(), "requests.pem".into()),
    ]);
    let env = build("opencodex", &inherited);
    assert_eq!(env["CODEX_CA_CERTIFICATE"], "existing.pem");
    assert_eq!(env["SSL_CERT_FILE"], "existing.pem");
    assert_eq!(env["NODE_EXTRA_CA_CERTS"], "extra.pem");
    assert_eq!(env["REQUESTS_CA_BUNDLE"], "requests.pem");
    assert!(!env.contains_key("CODEX_HOME"));
    assert!(!build("pi", &inherited).contains_key("CODEX_CA_CERTIFICATE"));
}
