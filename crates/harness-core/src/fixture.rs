//! Built-in loopback OpenAI + Anthropic HTTP fixture server for install-time validation and tests.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{json, Value};

use crate::Result;

#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

#[derive(Debug, Clone)]
pub struct FixtureConfig {
    pub model_id: String,
    pub expected_bearer: Option<String>,
    /// Optional file path for Anthropic Read tool_use round-trip validation.
    pub anthropic_read_file: Option<String>,
    pub anthropic_read_marker: Option<String>,
    /// Optional extra models advertised on GET /v1/models.
    pub models_payload: Option<Value>,
    pub metadata: BTreeMap<String, Value>,
}

impl FixtureConfig {
    pub fn openai(model_id: impl Into<String>, expected_bearer: Option<String>) -> Self {
        Self {
            model_id: model_id.into(),
            expected_bearer,
            anthropic_read_file: None,
            anthropic_read_marker: None,
            models_payload: None,
            metadata: BTreeMap::new(),
        }
    }
}

pub struct FixtureServer {
    pub port: u16,
    stop: Arc<AtomicBool>,
    recorded: Arc<Mutex<Vec<RecordedRequest>>>,
    errors: Arc<Mutex<Vec<String>>>,
    thread: Option<JoinHandle<()>>,
}

impl FixtureServer {
    pub fn start(cfg: FixtureConfig) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;

        let stop = Arc::new(AtomicBool::new(false));
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let errors = Arc::new(Mutex::new(Vec::new()));

        let stop_c = Arc::clone(&stop);
        let rec_c = Arc::clone(&recorded);
        let err_c = Arc::clone(&errors);

        let thread = thread::spawn(move || {
            while !stop_c.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                        let _ = handle_connection(stream, &cfg, &rec_c, &err_c);
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            port,
            stop,
            recorded,
            errors,
            thread: Some(thread),
        })
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    pub fn root_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.recorded.lock().unwrap().clone()
    }

    pub fn errors(&self) -> Vec<String> {
        self.errors.lock().unwrap().clone()
    }
}

impl Drop for FixtureServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    cfg: &FixtureConfig,
    recorded: &Arc<Mutex<Vec<RecordedRequest>>>,
    errors: &Arc<Mutex<Vec<String>>>,
) -> Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return Ok(());
    }
    let method = parts[0].to_string();
    let raw_path = parts[1].to_string();
    let path = raw_path.split('?').next().unwrap_or(&raw_path).to_string();

    let mut headers = BTreeMap::new();
    let mut content_length: usize = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if kl == "content-length" {
                content_length = val.parse().unwrap_or(0);
            }
            headers.insert(kl, val);
        }
    }

    let mut body_bytes = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body_bytes)?;
    }
    let body: Value = if body_bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body_bytes).unwrap_or(Value::Null)
    };

    if let Some(ref expected) = cfg.expected_bearer {
        let auth_hdr = headers.get("authorization").map(|s| s.as_str());
        let expected_hdr = format!("Bearer {expected}");
        if auth_hdr != Some(expected_hdr.as_str()) {
            errors
                .lock()
                .unwrap()
                .push(format!("Auth mismatch on {method} {path}"));
            write_json_response(
                &mut stream,
                401,
                &json!({"error": {"type": "authentication_error", "message": "fixture auth"}}),
            )?;
            return Ok(());
        }
    }

    if method == "GET" && path == "/v1/models" {
        let payload = cfg.models_payload.clone().unwrap_or_else(|| {
            json!({
                "object": "list",
                "data": [{
                    "id": cfg.model_id,
                    "object": "model",
                    "display_name": cfg.model_id,
                    "context_window": 131072,
                    "max_output_tokens": 16384
                }]
            })
        });
        write_json_response(&mut stream, 200, &payload)?;
        return Ok(());
    }

    if method == "POST" && path == "/v1/messages/count_tokens" {
        write_json_response(&mut stream, 200, &json!({"input_tokens": 100}))?;
        return Ok(());
    }

    recorded.lock().unwrap().push(RecordedRequest {
        method: method.clone(),
        path: path.clone(),
        headers,
        body: body.clone(),
    });

    if method == "GET" && let Some(payload) = cfg.metadata.get(&path) {
        return write_json_response(&mut stream, 200, payload);
    }

    if method == "POST" && path == "/v1/chat/completions" {
        let model = body
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or(&cfg.model_id);
        if body.get("stream").and_then(|v| v.as_bool()).unwrap_or(false) {
            let chunk1 = json!({
                "id": "chatcmpl-fixture",
                "object": "chat.completion.chunk",
                "created": 1700000000,
                "model": model,
                "choices": [{"index": 0, "delta": {"role": "assistant", "content": "OK"}, "finish_reason": null}],
                "usage": {"prompt_tokens": 10, "completion_tokens": 1, "total_tokens": 11}
            });
            let chunk2 = json!({
                "id": "chatcmpl-fixture",
                "object": "chat.completion.chunk",
                "created": 1700000000,
                "model": model,
                "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 10, "completion_tokens": 1, "total_tokens": 11}
            });
            write_sse_chunks(&mut stream, &[
                format!("data: {chunk1}\n\n"),
                format!("data: {chunk2}\n\n"),
                "data: [DONE]\n\n".to_string(),
            ])?;
        } else {
            let payload = json!({
                "id": "chatcmpl-fixture",
                "object": "chat.completion",
                "created": 1700000000,
                "model": model,
                "choices": [{"index": 0, "message": {"role": "assistant", "content": "OK"}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 10, "completion_tokens": 1, "total_tokens": 11}
            });
            write_json_response(&mut stream, 200, &payload)?;
        }
        return Ok(());
    }

    if method == "POST" && path == "/v1/messages" {
        let model = body
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or(&cfg.model_id);
        let done = match (&cfg.anthropic_read_file, &cfg.anthropic_read_marker) {
            (Some(_), Some(marker)) => body
                .get("messages")
                .and_then(|v| v.as_array())
                .map(|msgs| {
                    msgs.iter().any(|m| {
                        m.get("content")
                            .and_then(|c| c.as_array())
                            .map(|blocks| {
                                blocks.iter().any(|b| {
                                    b.get("type").and_then(|t| t.as_str()) == Some("tool_result")
                                        && !b.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false)
                                        && b.to_string().contains(marker)
                                })
                            })
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false),
            _ => true,
        };

        let (block, stop_reason, start_block, delta) = if done {
            (
                json!({"type": "text", "text": "OK"}),
                "end_turn",
                json!({"type": "text", "text": ""}),
                json!({"type": "text_delta", "text": "OK"}),
            )
        } else {
            let file_path = cfg.anthropic_read_file.as_deref().unwrap_or("");
            let input = json!({"file_path": file_path});
            (
                json!({"type": "tool_use", "id": "toolu_fixture", "name": "Read", "input": input}),
                "tool_use",
                json!({"type": "tool_use", "id": "toolu_fixture", "name": "Read", "input": {}}),
                json!({"type": "input_json_delta", "partial_json": input.to_string()}),
            )
        };

        let message = json!({
            "id": "msg_fixture",
            "type": "message",
            "role": "assistant",
            "model": model,
            "content": [block],
            "stop_reason": stop_reason,
            "stop_sequence": null,
            "usage": {"input_tokens": 100, "output_tokens": 10}
        });

        if !body.get("stream").and_then(|v| v.as_bool()).unwrap_or(false) {
            write_json_response(&mut stream, 200, &message)?;
            return Ok(());
        }

        let start_msg = json!({
            "id": "msg_fixture",
            "type": "message",
            "role": "assistant",
            "model": model,
            "content": [],
            "stop_reason": null,
            "stop_sequence": null,
            "usage": {"input_tokens": 100, "output_tokens": 10}
        });
        let events = [
            ("message_start", json!({"type": "message_start", "message": start_msg})),
            ("content_block_start", json!({"type": "content_block_start", "index": 0, "content_block": start_block})),
            ("content_block_delta", json!({"type": "content_block_delta", "index": 0, "delta": delta})),
            ("content_block_stop", json!({"type": "content_block_stop", "index": 0})),
            ("message_delta", json!({"type": "message_delta", "delta": {"stop_reason": stop_reason, "stop_sequence": null}, "usage": {"output_tokens": 10}})),
            ("message_stop", json!({"type": "message_stop"})),
        ];
        let chunks: Vec<String> = events
            .iter()
            .map(|(ty, ev)| format!("event: {ty}\ndata: {ev}\n\n"))
            .collect();
        write_sse_chunks(&mut stream, &chunks)?;
        return Ok(());
    }

    write_json_response(&mut stream, 404, &json!({"error": "not found"}))?;
    Ok(())
}

fn write_json_response(stream: &mut TcpStream, status: u16, body: &Value) -> Result<()> {
    let data = serde_json::to_vec(body)?;
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "Error",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        data.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(&data)?;
    stream.flush()?;
    Ok(())
}

fn write_sse_chunks(stream: &mut TcpStream, chunks: &[String]) -> Result<()> {
    let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
    stream.write_all(header.as_bytes())?;
    for chunk in chunks {
        stream.write_all(chunk.as_bytes())?;
    }
    stream.flush()?;
    Ok(())
}
