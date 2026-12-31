use crate::{Gateway, NAME, VERSION, public_error};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    io::{BufRead, Read, Write},
    sync::Arc,
};

const CURRENT: &str = "2025-11-25";

fn fail(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
#[derive(Default)]
pub struct Session {
    version: Option<&'static str>,
    ready: bool,
}
impl Session {
    pub fn respond(&mut self, g: &Arc<Gateway>, v: &Value) -> Option<Value> {
        // Only the March 2025 revision negotiated JSON-RPC batches.
        if let Some(items) = v.as_array() {
            if self.version != Some("2025-03-26") || items.is_empty() {
                return Some(fail(&Value::Null, -32600, "Invalid Request"));
            }
            let replies: Vec<_> = items
                .iter()
                .filter_map(|item| self.single(g, item))
                .collect();
            return (!replies.is_empty()).then_some(Value::Array(replies));
        }
        self.single(g, v)
    }
    fn structured(&self) -> bool {
        matches!(self.version, Some(CURRENT | "2025-06-18"))
    }
    fn single(&mut self, g: &Arc<Gateway>, v: &Value) -> Option<Value> {
        let id = &v["id"];
        if v["jsonrpc"] != "2.0"
            || !v["method"].is_string()
            || (v.get("id").is_some() && !id.is_string() && !id.is_i64() && !id.is_u64())
        {
            return Some(fail(&Value::Null, -32600, "Invalid Request"));
        }
        if v.get("params").is_some_and(|p| !p.is_object()) {
            return v.get("id").map(|id| fail(id, -32602, "Invalid params"));
        }
        if v.get("id").is_none() {
            if v["method"] == "notifications/initialized" && self.version.is_some() {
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
                if self.version.is_some() {
                    return Some(fail(id, -32600, "Already initialized"));
                }
                let version = [CURRENT, "2025-06-18", "2025-03-26", "2024-11-05"]
                    .into_iter()
                    .find(|v| *v == version)
                    .unwrap_or(CURRENT);
                self.version = Some(version);
                self.ready = false;
                json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},
                    "serverInfo":{"name":NAME,"version":VERSION}})
            }
            _ if !self.ready => return Some(fail(id, -32002, "Initialize first")),
            "tools/list" => {
                let mut tools = g.catalog.tools.clone();
                if !self.structured() {
                    for tool in &mut tools {
                        if let Some(t) = tool.as_object_mut() {
                            t.remove("outputSchema");
                            t.remove("title");
                            if self.version == Some("2024-11-05") {
                                t.remove("annotations");
                            }
                        }
                    }
                }
                json!({"tools":tools})
            }
            "tools/call" => {
                let Some(name) = p["name"].as_str() else {
                    return Some(fail(id, -32602, "Missing tool name"));
                };
                if !g.catalog.exposes(name) {
                    return Some(fail(id, -32602, "Unknown tool"));
                }
                let empty = json!({});
                match g.call(name, p.get("arguments").unwrap_or(&empty)) {
                    Ok(value) => {
                        let mut result = json!({"isError":false,"content":[{"type":"text","text":value.to_string()}]});
                        if self.structured() {
                            result["structuredContent"] = value;
                        }
                        result
                    }
                    Err(e) => {
                        let code = public_error(&e);
                        json!({"isError":true,"content":[{"type":"text","text":code}],"_meta":{"ohp/error":crate::exchange::error(&code)}})
                    }
                }
            }
            _ => return Some(fail(id, -32601, "Method not found")),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}
pub fn serve(g: &Arc<Gateway>) -> Result<()> {
    let result = serve_stream(g, std::io::stdin().lock(), std::io::stdout().lock());
    // EOF and a disconnected reader must both let in-flight jobs persist their receipts.
    g.drain();
    result
}
fn serve_stream(g: &Arc<Gateway>, mut input: impl BufRead, mut out: impl Write) -> Result<()> {
    let mut session = Session::default();
    // Allow a full, JSON-escaped 22,000-label request. Discard only the bad frame.
    const MAX_FRAME: u64 = 64 * 1024 * 1024;
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = input
            .by_ref()
            .take(MAX_FRAME + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        let reply = if n as u64 > MAX_FRAME {
            if !line.ends_with(b"\n") {
                input.skip_until(b'\n')?;
            }
            Some(fail(&Value::Null, -32600, "Message too large"))
        } else {
            match serde_json::from_slice(&line) {
                Ok(req) => session.respond(g, &req),
                Err(_) => Some(fail(&Value::Null, -32700, "Parse error")),
            }
        };
        if let Some(msg) = reply {
            serde_json::to_writer(&mut out, &msg)?;
            writeln!(out)?;
            out.flush()?;
        }
    }
    Ok(())
}
