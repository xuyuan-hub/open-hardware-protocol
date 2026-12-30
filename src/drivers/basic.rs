use super::Job;
use crate::{binding, text};
use anyhow::{Result, ensure};
use reqwest::{blocking::Client, redirect::Policy};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    time::Duration,
};
use url::Url;
const WAIT: Duration = Duration::from_secs(6);
pub(super) fn hostname(u: &Url) -> Result<&str> {
    let host = u
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("INVALID_ENDPOINT"))?;
    // URL serializes IPv6 with brackets. Socket resolution takes just the IP.
    Ok(host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host))
}
pub fn connect(u: &Url, default: u16) -> Result<TcpStream> {
    connect_with_timeout(u, default, WAIT)
}
pub(super) fn connect_with_timeout(u: &Url, default: u16, wait: Duration) -> Result<TcpStream> {
    let until = std::time::Instant::now() + wait;
    let addrs = (hostname(u)?, u.port().unwrap_or(default)).to_socket_addrs()?;
    for addr in addrs {
        let left = until.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            break;
        }
        if let Ok(sock) = TcpStream::connect_timeout(&addr, left) {
            sock.set_write_timeout(Some(left))?;
            sock.set_read_timeout(Some(left))?;
            return Ok(sock);
        }
    }
    anyhow::bail!("UNREACHABLE")
}
fn allowed(d: &Value, state: &str) -> Vec<String> {
    d["permit"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .filter(|cmd| {
            matches!(
                (*cmd, state),
                ("pause", "printing" | "PLAYING")
                    | ("resume", "paused")
                    | ("cancel", "printing" | "paused")
                    | ("stop", "PLAYING" | "PAUSED")
            )
        })
        .map(str::to_string)
        .collect()
}
/// One bounded pool. Controllers attach credentials and timeout per request.
pub(super) fn http_client() -> Result<&'static Client> {
    static CLIENT: std::sync::LazyLock<reqwest::Result<Client>> = std::sync::LazyLock::new(|| {
        Client::builder()
            .no_proxy()
            .retry(reqwest::retry::never())
            .redirect(Policy::none())
            .pool_max_idle_per_host(4)
            .timeout(WAIT)
            .build()
    });
    CLIENT
        .as_ref()
        .map_err(|_| anyhow::anyhow!("HTTP_UNAVAILABLE"))
}
pub fn http(d: &Value, job: Option<&mut Job>) -> Result<Value> {
    let client = http_client()?;
    let base = text(d, "endpoint")?;
    let base = base.trim_end_matches('/');
    let octo = d["driver"] == "octoprint";
    let auth = |req: reqwest::blocking::RequestBuilder| -> Result<_> {
        if d.get("key_env").is_some() {
            Ok(req.header("X-Api-Key", binding(d, "key_env")?))
        } else {
            Ok(req)
        }
    };
    let path = if octo {
        "/api/job"
    } else {
        "/printer/objects/query?print_stats=state"
    };
    let res = auth(client.get(format!("{base}{path}")))?.send()?;
    ensure!(res.status() == 200, "STATUS_UNAVAILABLE");
    let info: Value = serde_json::from_reader(res.take(1024 * 1024))?;
    let state = if octo {
        text(&info, "state")?
    } else {
        text(&info["result"]["status"]["print_stats"], "state")?
    }
    .to_lowercase();
    ensure!(
        matches!(
            state.as_str(),
            "printing"
                | "paused"
                | "operational"
                | "ready"
                | "standby"
                | "complete"
                | "cancelled"
                | "cancelling"
                | "pausing"
                | "resuming"
                | "starting"
                | "finishing"
        ),
        "NOT_READY"
    );
    let options = allowed(d, &state);
    let Some(job) = job else {
        return Ok(json!({"state":state,"commands":options}));
    };
    let cmd = text(&job.args["params"], "command")?;
    ensure!(options.contains(&cmd), "NOT_READY");
    let req = if octo {
        let body = if cmd == "cancel" {
            json!({"command":"cancel"})
        } else {
            json!({"command":"pause","action":cmd})
        };
        client.post(format!("{base}/api/job")).json(&body)
    } else {
        client.post(format!("{base}/printer/print/{cmd}"))
    };
    let req = auth(req)?;
    job.sent = true;
    let reply = req.send()?;
    if octo {
        ensure!(reply.status() == 204, "UNCONFIRMED");
    } else {
        ensure!(
            reply.status() == 200
                && serde_json::from_reader::<_, Value>(reply.take(65536))?["result"] == "ok",
            "UNCONFIRMED"
        );
    }
    Ok(json!({"command":cmd,"accepted":true}))
}
fn line(s: &mut BufReader<TcpStream>) -> Result<String> {
    let mut line = String::new();
    s.take(4096).read_line(&mut line)?;
    ensure!(line.ends_with('\n'), "INVALID_REPLY");
    Ok(line.trim().into())
}
pub fn dashboard(d: &Value, job: Option<&mut Job>) -> Result<Value> {
    let u = Url::parse(&text(d, "endpoint")?)?;
    let mut s = BufReader::new(connect(&u, 29999)?);
    ensure!(
        line(&mut s)?
            .to_lowercase()
            .starts_with("connected: universal robots dashboard server"),
        "UNEXPECTED_ENDPOINT"
    );
    s.get_mut().write_all(b"programState\n")?;
    let result = line(&mut s)?;
    let state = result.split_whitespace().next().unwrap_or("");
    ensure!(
        matches!(state, "PLAYING" | "PAUSED" | "STOPPED"),
        "NOT_READY"
    );
    let options = allowed(d, state);
    let Some(job) = job else {
        return Ok(json!({"state":state,"commands":options}));
    };
    let cmd = text(&job.args["params"], "command")?;
    ensure!(options.contains(&cmd), "NOT_READY");
    job.sent = true;
    writeln!(s.get_mut(), "{cmd}")?;
    ensure!(
        line(&mut s)?
            == if cmd == "pause" {
                "Pausing program"
            } else {
                "Stopped"
            },
        "UNCONFIRMED"
    );
    Ok(json!({"command":cmd,"accepted":true}))
}
