#![forbid(unsafe_code)]
//! Open Hardware Protocol. A local gateway with an offline simulator.
pub mod catalog;
mod drivers;
pub mod exchange;
mod gateway;
pub use ohp_discovery::{self as discovery, identity};
mod journal;
pub mod local;
pub mod mcp;
mod simulation;
mod station;

use anyhow::{Result, ensure};
use chrono::{SecondsFormat, Utc};
pub use gateway::Gateway;
use serde_json::Value;

pub const PROTOCOL: &str = "open-hardware-protocol/2.0";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const NAME: &str = env!("CARGO_PKG_NAME");

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
fn text(v: &Value, key: &str) -> Result<String> {
    v[key]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("INVALID_ARGUMENT"))
}
fn binding(d: &Value, field: &str) -> Result<String> {
    let key = text(d, field)?;
    let value = std::env::var(key).map_err(|_| anyhow::anyhow!("BINDING_MISSING"))?;
    ensure!(!value.is_empty(), "BINDING_MISSING");
    Ok(value)
}

/// Never send host paths, controller responses or credentials to an MCP client.
pub fn public_error(error: &anyhow::Error) -> String {
    let code = error.to_string();
    if !code.is_empty()
        && code.len() <= 64
        && code
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b == b'_' || b.is_ascii_digit())
    {
        code
    } else {
        "ADAPTER_ERROR".into()
    }
}
