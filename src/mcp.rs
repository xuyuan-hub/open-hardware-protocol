use crate::{Gateway, NAME, VERSION, public_error};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    io::{BufRead, Write},
    sync::Arc,
};

const CURRENT: &str = "2025-11-25";

fn fail(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
#[derive(Default)]
pub struct Session {
    initialized: bool,
    ready: bool,
}
impl Session {
    pub fn respond(&mut self, g: &Arc<Gateway>, v: &Value) -> Option<Value> {
        let id = &v["id"];
        if v["jsonrpc"] != "2.0" || !v["method"].is_string() {
            return Some(fail(id, -32600, "Invalid Request"));
        }
        if v.get("id").is_none() {
            if v["method"] == "notifications/initialized" && self.initialized {
                self.ready = true;
            }
            return None;
        }
        let p = &v["params"];
        let result = match v["method"].as_str().unwrap() {
            "ping" => json!({}),
            "initialize" => {
                let Some(version) = p["protocolVersion"].as_str() else {
                    return Some(fail(id, -32602, "Missing protocolVersion"));
                };
                let version = match version {
                    CURRENT | "2025-06-18" | "2025-03-26" | "2024-11-05" => version,
                    _ => CURRENT,
                };
                self.initialized = true;
                self.ready = false;
                json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},
                    "serverInfo":{"name":NAME,"version":VERSION}})
            }
            _ if !self.ready => return Some(fail(id, -32002, "Initialize first")),
            "tools/list" => json!({"tools":g.catalog.tools}),
            "tools/call" => {
                let Some(name) = p["name"].as_str() else {
                    return Some(fail(id, -32602, "Missing tool name"));
                };
                if !g.catalog.tools.iter().any(|t| t["name"] == name) {
                    return Some(fail(id, -32602, "Unknown tool"));
                }
                let empty = json!({});
                match g.call(name, p.get("arguments").unwrap_or(&empty)) {
                    Ok(value) => {
                        json!({"isError":false,"structuredContent":value,"content":[{"type":"text","text":value.to_string()}]})
                    }
                    Err(e) => {
                        json!({"isError":true,"content":[{"type":"text","text":public_error(&e)}]})
                    }
                }
            }
            _ => return Some(fail(id, -32601, "Method not found")),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}
pub fn serve(g: &Arc<Gateway>) -> Result<()> {
    let mut session = Session::default();
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        let reply = match serde_json::from_str(&line) {
            Ok(req) => session.respond(g, &req),
            Err(_) => Some(fail(&Value::Null, -32700, "Parse error")),
        };
        if let Some(msg) = reply {
            serde_json::to_writer(&mut out, &msg)?;
            writeln!(out)?;
            out.flush()?;
        }
    }
    g.drain();
    Ok(())
}
