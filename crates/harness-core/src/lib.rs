//! Shared cross-platform core for isolated, endpoint-agnostic LLM coding harnesses.

pub mod auth;
pub mod cloud;
pub mod config;
pub mod contract;
pub mod discovery;
pub mod fixture;
pub mod flags;
pub mod http_client;
pub mod installer;
pub mod node;
pub mod paths;
pub mod platform;
pub mod privacy;
pub mod reasoning;
mod updates;

use std::fmt;

#[derive(Debug)]
pub struct Error(pub String);

impl Error {
    pub fn msg(value: impl Into<String>) -> Self {
        Self(value.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self(err.to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(err: serde_json::Error) -> Self {
        Self(err.to_string())
    }
}

impl From<toml::de::Error> for Error {
    fn from(err: toml::de::Error) -> Self {
        Self(err.to_string())
    }
}

impl From<toml::ser::Error> for Error {
    fn from(err: toml::ser::Error) -> Self {
        Self(err.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Write a concise error message to stderr and return exit code 1.
pub fn run_main(f: impl FnOnce() -> Result<i32>) -> ! {
    match updates::run(f) {
        Ok(code) => std::process::exit(code),
        Err(err) => {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
    }
}
