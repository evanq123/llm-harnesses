//! Lightweight pure-Rust HTTPS/HTTP client (ureq + rustls, no redirects on API calls).

use std::time::Duration;

use serde_json::Value;

use crate::{Error, Result};

pub fn api_agent(timeout_secs: u64) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(timeout_secs.max(1)))
        .user_agent("llm-harnesses/0.2")
        .build()
}

pub fn download_agent(timeout_secs: u64) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .redirects(5)
        .timeout_connect(Duration::from_secs(30))
        .timeout_read(Duration::from_secs(timeout_secs.max(30)))
        .user_agent("llm-harnesses/0.2")
        .build()
}

pub fn get_json(url: &str, bearer: Option<&str>, timeout_secs: u64) -> Result<Value> {
    let agent = api_agent(timeout_secs);
    let mut req = agent.get(url).set("Accept", "application/json");
    if let Some(token) = bearer {
        req = req.set("Authorization", &format!("Bearer {token}"));
    }
    match req.call() {
        Ok(resp) => {
            let status = resp.status();
            if (300..400).contains(&status) {
                return Err(Error::msg(
                    "API redirects are refused; configure the final endpoint URL",
                ));
            }
            resp.into_json::<Value>()
                .map_err(|e| Error::msg(format!("Invalid JSON response from {url}: {e}")))
        }
        Err(ureq::Error::Status(code, _)) => Err(Error::msg(format!(
            "HTTP {code} from {}",
            host_label(url)
        ))),
        Err(ureq::Error::Transport(t)) => Err(Error::msg(format!(
            "Cannot reach API at {} ({})",
            host_label(url),
            t.kind()
        ))),
    }
}

pub fn get_text(url: &str, timeout_secs: u64) -> Result<String> {
    let agent = download_agent(timeout_secs);
    match agent.get(url).call() {
        Ok(resp) => resp
            .into_string()
            .map_err(|e| Error::msg(format!("Failed reading text from {}: {e}", host_label(url)))),
        Err(ureq::Error::Status(code, _)) => Err(Error::msg(format!(
            "HTTP {code} from {}",
            host_label(url)
        ))),
        Err(ureq::Error::Transport(t)) => Err(Error::msg(format!(
            "Cannot reach {} ({})",
            host_label(url),
            t.kind()
        ))),
    }
}

pub fn get_json_follow(url: &str, timeout_secs: u64) -> Result<Value> {
    let agent = download_agent(timeout_secs);
    match agent.get(url).set("Accept", "application/json").call() {
        Ok(resp) => resp
            .into_json::<Value>()
            .map_err(|e| Error::msg(format!("Invalid JSON from {}: {e}", host_label(url)))),
        Err(ureq::Error::Status(code, _)) => Err(Error::msg(format!(
            "HTTP {code} from {}",
            host_label(url)
        ))),
        Err(ureq::Error::Transport(t)) => Err(Error::msg(format!(
            "Cannot reach {} ({})",
            host_label(url),
            t.kind()
        ))),
    }
}

fn host_label(url: &str) -> &str {
    let without_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    without_scheme.split('/').next().unwrap_or(without_scheme)
}
