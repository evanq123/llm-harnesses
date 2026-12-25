//! Native Rust stdio MCP server for OpenCodex model discovery (zero Python dependency).

use std::io::{self, BufRead, Write};

use harness_core::contract::LaunchContext;
use harness_core::Result;
use serde_json::{json, Value};

use crate::{configure, native_selection, HARNESS_NAME};

pub fn serve_mcp() -> Result<i32> {
    let tools = json!([
        {
            "name": "list_models",
            "description": "Discover available endpoint models and show the saved OpenCodex startup selection.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "refresh_models",
            "description": "Rediscover models from the configured endpoint.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        },
        {
            "name": "select_model",
            "description": "Save an available generation model for the next OpenCodex launch.",
            "inputSchema": {
                "type": "object",
                "properties": {"model": {"type": "string"}},
                "required": ["model"],
                "additionalProperties": false
            }
        }
    ]);

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(id) = req.get("id").cloned() else {
            continue;
        };
        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        let resp = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or("2024-11-05"),
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "opencodex-model-router", "version": env!("CARGO_PKG_VERSION")}
                }
            }),
            "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            "tools/list" => json!({"jsonrpc": "2.0", "id": id, "result": {"tools": tools}}),
            "tools/call" => {
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                match handle_tool(name, &arguments) {
                    Ok(data) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {"content": [{"type": "text", "text": data.to_string()}]}
                    }),
                    Err(err) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {"isError": true, "content": [{"type": "text", "text": err.to_string()}]}
                    }),
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": "Method not found"}
            }),
        };

        writeln!(stdout, "{resp}")?;
        stdout.flush()?;
    }
    Ok(0)
}

fn handle_tool(name: &str, args: &Value) -> Result<Value> {
    let ctx = LaunchContext::load(HARNESS_NAME, &[], false, false)?;
    let home = ctx.paths.harness_home(HARNESS_NAME);
    let cat = ctx.discover(true)?;
    let models = cat.generation_models();

    match name {
        "list_models" | "refresh_models" => {}
        "select_model" => {
            let requested = args
                .get("model")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| harness_core::Error::msg("select_model requires a model ID"))?;
            if !models.iter().any(|m| m.id == requested) {
                return Err(harness_core::Error::msg(format!(
                    "Model '{requested}' is not available on endpoint '{}'",
                    ctx.endpoint.name
                )));
            }
            configure(&home, &models, Some(requested), &ctx.endpoint, true)?;
        }
        other => {
            return Err(harness_core::Error::msg(format!("Unknown router tool: {other}")));
        }
    }

    Ok(json!({
        "selected_for_next_launch": native_selection(&home),
        "endpoint": ctx.endpoint.normalized_base_url(),
        "models": models.iter().map(|m| json!({
            "id": m.id,
            "name": m.name,
            "available": m.available,
            "context_window": m.context_window,
            "reasoning": m.reasoning
        })).collect::<Vec<_>>()
    }))
}
