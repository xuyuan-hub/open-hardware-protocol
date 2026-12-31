//! A driver installed by the workstation owner. Only typed parameters cross this boundary.
use crate::{binding, local, text};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{path::PathBuf, process::Command, time::Duration};

fn program(d: &Value) -> Result<PathBuf> {
    let path = PathBuf::from(binding(d, "program_env")?);
    ensure!(path.is_absolute() && path.is_file(), "ADAPTER_UNAVAILABLE");
    Ok(path)
}

pub fn probe(d: &Value) -> Result<Value> {
    program(d)?;
    Ok(json!({"reason":"NOT_VERIFIED"}))
}

pub fn invoke(d: &Value, name: &str, p: &Value, request: Option<&str>) -> Result<Value> {
    ensure!(d["capability"]["name"] == name, "NOT_BOUND");
    let mut cmd = Command::new(program(d)?);
    let input = json!({"protocol":crate::PROTOCOL,"target_id":text(d,"target_id")?,
        "revision":d["revision"],"name":name,"request_id":request,"params":p});
    let bytes = local::run(
        &mut cmd,
        &serde_json::to_vec(&input)?,
        Duration::from_millis(d["timeout_ms"].as_u64().unwrap()),
    )?;
    ensure!(bytes.len() <= 65536, "BACKEND_RESPONSE_TOO_LARGE");
    // Gateway::call validates the entire output against the registered schema.
    Ok(serde_json::from_slice(&bytes)?)
}
