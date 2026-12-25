use std::collections::BTreeMap;
use std::fs;
use std::process::Command;

use harness_core::cloud::CloudPolicy;
use harness_core::config::{EndpointConfig, ModelDefaults, ModelOverrideRule};
use harness_core::discovery::ModelInfo;
use harness_core::paths::HarnessPaths;
use harness_core::platform::which;
use openclaude_harness::{
    apply_acp_patches, build_env, configure, ensure_router_plugin, native_selection,
};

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

#[test]
fn openclaude_acp_patches_dedup_split_consolidated_assistant_messages() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("claude-agent-acp/dist");
    fs::create_dir_all(root.join("v1")).unwrap();
    fs::create_dir_all(root.join("v2")).unwrap();

    fs::write(
        root.join("session-titles.js"),
        r#"export function canTitle(query) { return typeof query.generateSessionTitle === "function"; }"#,
    )
    .unwrap();
    fs::write(
        root.join("session-config-options.js"),
        "export function air(clientCapabilities) { return clientSupportsAirCapability(clientCapabilities, AIR_RECOMMENDED_CONFIG_VALUE_CAPABILITY); }",
    )
    .unwrap();
    fs::write(
        root.join("session-effort.js"),
        "export function supportedEffortLevels(model) {\n    return model?.supportsEffort ? [...(model.supportedEffortLevels ?? [])] : [];\n}",
    )
    .unwrap();
    fs::write(
        root.join("v1/acp-agent.js"),
        concat!(
            "const attachUsageModel = (update) => {\n    return update;\n};\n",
            "const u = { used: totalTokens,\n                    size: session.contextWindowSize, };\n",
            "                            const streamed = streamedBlocksOf(message.parent_tool_use_id);\n",
            "                            content = unstreamedRemainder(message.message, streamed, currentStreamMessageId);\n",
            "                            streamed.length = 0;\n",
            "                            droppedStreams.delete(message.parent_tool_use_id ?? \"\");\n",
        ),
    )
    .unwrap();
    fs::write(
        root.join("v2/stream.js"),
        "        if (ownText)\n            this.streamedBlocks.length = 0;\n",
    )
    .unwrap();
    fs::write(
        root.join("streamed-text.js"),
        r#"export function unstreamedRemainder(message, streamedBlocks, streamedMessageId) {
    const delivered = streamedBlocks.filter((block) => block.heldSince === undefined);
    const kept = [];
    let streamPos = 0;
    for (const item of message.content) {
        if (item.type !== "text" && item.type !== "thinking") {
            kept.push(item);
            continue;
        }
        const block = item;
        const full = (item.type === "text" ? block.text : block.thinking) ?? "";
        // Empty assembled blocks carry nothing: drop them.
        if (full.length === 0)
            continue;
        // A streamed block of the same type whose text is a prefix of this one,
        // or that this one rewrites, was already delivered, at least partly.
        const streamed = delivered[streamPos];
        const extendsStreamed = streamed && full.startsWith(streamed.text);
        const sameMessage = message.id && message.id === streamedMessageId;
        if (streamed?.type === item.type && (extendsStreamed || sameMessage)) {
            streamPos++;
            const remainder = extendsStreamed ? full.slice(streamed.text.length) : "";
            if (remainder.length === 0)
                continue;
            kept.push({ ...item, [item.type === "text" ? "text" : "thinking"]: remainder });
            continue;
        }
        kept.push(item);
    }
    return kept;
}"#,
    )
    .unwrap();

    apply_acp_patches(tmp.path()).unwrap();

    let v1 = fs::read_to_string(root.join("v1/acp-agent.js")).unwrap();
    assert!(!v1.contains("streamed.length = 0;"));
    let v2 = fs::read_to_string(root.join("v2/stream.js")).unwrap();
    assert!(v2.contains("if (!ownText)\n            this.streamedBlocks.length = 0;"));

    if let Some(node) = which("node") {
        let patched_js = root.join("streamed-text.js");
        let check_script = r#"import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';

const { unstreamedRemainder } = await import(pathToFileURL(process.argv[1]).href);

// Case 1: fast held thinking + streamed text + split consolidated [thinking], [tool_use], [text]
const s1 = [
  { index: 0, type: 'thinking', text: 'Explore.', heldSince: 1 },
  { index: 1, type: 'text', text: 'Implementing Phase 6 & 7.' },
];
assert.deepEqual(
  unstreamedRemainder({ id: 'msg_1', content: [{ type: 'thinking', thinking: 'Explore.' }] }, s1, 'msg_1'),
  [{ type: 'thinking', thinking: 'Explore.' }]
);
assert.deepEqual(
  unstreamedRemainder({ id: 'msg_1', content: [{ type: 'tool_use', id: 't1', name: 'Read', input: {} }] }, s1, 'msg_1'),
  [{ type: 'tool_use', id: 't1', name: 'Read', input: {} }]
);
assert.deepEqual(
  unstreamedRemainder({ id: 'msg_1', content: [{ type: 'text', text: 'Implementing Phase 6 & 7.' }] }, s1, 'msg_1'),
  []
);
assert.equal(s1.length, 0);

// Case 2: delivered thinking + streamed text, out-of-order consolidated [text] before [thinking]
const s2 = [
  { index: 0, type: 'thinking', text: 'Long thought.' },
  { index: 1, type: 'text', text: 'Checking files.' },
];
assert.deepEqual(
  unstreamedRemainder({ id: 'msg_2', content: [{ type: 'text', text: 'Checking files.' }] }, s2, 'msg_2'),
  []
);
assert.deepEqual(
  unstreamedRemainder({ id: 'msg_2', content: [{ type: 'thinking', thinking: 'Long thought.' }] }, s2, 'msg_2'),
  []
);
assert.equal(s2.length, 0);

// Case 3: unstreamed fallback and partial remainder
const s3 = [{ index: 0, type: 'text', text: 'Hello ' }];
assert.deepEqual(
  unstreamedRemainder({ id: 'msg_3', content: [{ type: 'text', text: 'Hello world' }] }, s3, 'msg_3'),
  [{ type: 'text', text: 'world' }]
);
assert.equal(s3.length, 0);
assert.deepEqual(
  unstreamedRemainder({ id: 'msg_4', content: [{ type: 'text', text: 'Unstreamed.' }] }, s3, 'msg_3'),
  [{ type: 'text', text: 'Unstreamed.' }]
);
"#;
        let out = Command::new(node)
            .args(["--input-type=module", "-e", check_script, "--"])
            .arg(&patched_js)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "node verification failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
