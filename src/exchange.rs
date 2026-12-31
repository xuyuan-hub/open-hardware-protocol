//! Transport-independent OHP calls. No platform or network credentials here.
use crate::{Gateway, PROTOCOL, public_error};
use anyhow::{Result, ensure};
use chrono::Utc;
use serde_json::{Value, json};
use std::sync::Arc;

pub fn error(code: &str) -> Value {
    let recovery = match code {
        "REVISION_CHANGED" | "NOT_BOUND" | "NOT_FOUND" | "UNKNOWN_TOOL" => "rediscover",
        "PROTOCOL_MISMATCH" => "negotiate",
        "BACKEND_TIMEOUT" | "OUTCOME_UNKNOWN" | "DEVICE_HELD" | "JOURNAL_WRITE_FAILED" => {
            "check_job"
        }
        "UNSTABLE" | "WAIT_EMPTY" | "SAMPLE_STALE" | "QUEUE_NOT_READY" => "check_device",
        _ => "stop",
    };
    json!({"code":code,"recovery":recovery})
}

fn execute(g: &Arc<Gateway>, call: &Value) -> Result<Value> {
    ensure!(call["protocol"] == PROTOCOL, "PROTOCOL_MISMATCH");
    crate::catalog::validate(
        &serde_json::from_str(include_str!("../schemas/call.schema.json"))?,
        call,
    )?;
    let now = Utc::now().timestamp_millis();
    let until = call["deadline_ms"]
        .as_i64()
        .ok_or_else(|| anyhow::anyhow!("INVALID_ARGUMENT"))?;
    ensure!(until > now, "EXPIRED");
    ensure!(until <= now + 300000, "INVALID_DEADLINE");
    let name = crate::text(call, "name")?;
    let args = &call["arguments"];
    let value = g.call(&name, args)?;
    if g.catalog.caps.contains_key(&name) && value["state"] == "running" && !g.catalog.simulation {
        g.drain();
        return g.call("get_device_job", &json!({"request_id":args["request_id"]}));
    }
    Ok(value)
}

pub fn reply(g: &Arc<Gateway>, call: &Value) -> Value {
    let mut packet = json!({"protocol":PROTOCOL,"id":call["id"].as_str().filter(|s|s.len()<=36)});
    match execute(g, call) {
        Ok(v) => packet["result"] = v,
        Err(e) => packet["error"] = error(&public_error(&e)),
    }
    packet
}
