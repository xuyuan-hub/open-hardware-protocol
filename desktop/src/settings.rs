//! A short-lived local control panel, only when a person opens the app.
//! The permanent discovery bridge cannot configure a platform or install a service.
use crate::{
    connection::{Connections, DISTRIBUTION, Endpoint},
    platform, relay, service,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    time::{Duration, Instant},
};

const SESSION: Duration = Duration::from_secs(600);

pub fn save_permission(dir: &Path, auth: &Value, v: &Value, current: &Value) -> Result<Value> {
    let agent = auth["agent"].as_str().context("agent")?;
    ensure!(relay::valid_agent(agent) && current.get("driver_config").is_none());
    let mode = v["mode"].as_str().context("mode")?;
    ensure!(
        mode == "status"
            || (auth["kind"] == "serial" && crate::serial::valid_mode(mode))
            || (auth["kind"] == "camera"
                && mode == "camera"
                && v["source"].as_str().is_some_and(|s| !s.trim().is_empty()
                    && s.len() <= 256
                    && !s.contains(char::is_control)))
    );
    let revision = current["revision"]
        .as_u64()
        .unwrap_or(1)
        .checked_add(1)
        .context("revision")?;
    let next = json!({"agent":agent,"uid":auth["uid"],"revision":revision,"mode":mode,"source":v["source"]});
    relay::write(&dir.join(agent).with_extension("access"), &next)?;
    Ok(next)
}

fn permissions(
    root: &Path,
    active: Option<&Endpoint>,
    change: Option<&Value>,
) -> Result<Vec<Value>> {
    let mut entries = Vec::new();
    let Some(endpoint) = active else {
        ensure!(change.is_none());
        return Ok(entries);
    };
    let dir = endpoint.directory(root);
    if !dir.exists() {
        ensure!(change.is_none());
        return Ok(entries);
    }
    let mut saved = false;
    for file in fs::read_dir(&dir)?.flatten() {
        let path = file.path();
        if path.extension().is_none_or(|x| x != "json")
            || path.file_stem().is_none_or(|s| s.len() != 64)
        {
            continue;
        }
        let Some(auth) = fs::read(path)
            .ok()
            .and_then(|data| serde_json::from_slice::<Value>(&data).ok())
        else {
            continue;
        };
        let (Some(agent), Some(n)) = (auth["agent"].as_str(), auth["peripheral"].as_u64()) else {
            continue;
        };
        if !relay::valid_agent(agent) {
            continue;
        }
        let path = dir.join(agent).with_extension("access");
        let mut current: Value = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if current.get("driver_config").is_some() {
            continue;
        }
        if let Some(v) = change.filter(|v| v["agent"] == agent) {
            current = save_permission(&dir, &auth, v, &current)?;
            saved = true;
        }
        entries.push(json!({"agent":agent,"number":n,"kind":auth["kind"],"model":auth["model"],"mode":current["mode"],"source":current["source"]}));
    }
    ensure!(change.is_none() || saved);
    Ok(entries)
}

fn state(root: &Path) -> Result<Value> {
    let cfg = Connections::load(root)?;
    let running = fs::read(root.join("running.conf"))
        .ok()
        .and_then(|v| serde_json::from_slice::<Option<Endpoint>>(&v).ok());
    Ok(
        json!({"connections":cfg,"ready":running.as_ref()==Some(&cfg.active),
        "startup":service::enabled(root),"version":env!("CARGO_PKG_VERSION"),
        "permissions":permissions(root,cfg.active.as_ref(),None)?,"feed":DISTRIBUTION.updates.as_deref()}),
    )
}

fn request(root: &Path, input: &[u8]) -> Result<Value> {
    let v: Value = serde_json::from_slice(input)?;
    match v["action"].as_str() {
        Some("read") => (),
        Some("select") => {
            let selection = serde_json::from_value(v.get("platform").context("platform")?.clone())?;
            Connections::select(root, selection)?;
        }
        Some("access") => {
            let cfg = Connections::load(root)?;
            ensure!(serde_json::to_value(&cfg.active)? == v["platform"]);
            permissions(root, cfg.active.as_ref(), Some(&v))?;
        }
        Some("startup") => service::configure(root, v["enabled"].as_bool().context("enabled")?)?,
        _ => anyhow::bail!("unknown action"),
    }
    state(root)
}

fn handle(socket: &mut TcpStream, host: &str, key: &str, root: &Path) -> Result<()> {
    let timeout = Some(Duration::from_secs(3));
    socket.set_read_timeout(timeout)?;
    socket.set_write_timeout(timeout)?;
    let mut bytes = [0; 8192];
    let mut len = 0;
    let head = loop {
        let n = socket.read(&mut bytes[len..])?;
        ensure!(n != 0);
        len += n;
        if let Some(i) = bytes[..len].windows(4).position(|s| s == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let mut lines = std::str::from_utf8(&bytes[..head])?.lines();
    let path = lines.next().context("request")?;
    let mut headers = std::collections::HashMap::new();
    for line in lines.filter(|s| !s.is_empty()) {
        let (name, value) = line.split_once(':').context("header")?;
        ensure!(
            headers
                .insert(name.to_ascii_lowercase(), value.trim())
                .is_none()
        );
    }
    ensure!(headers.get("host") == Some(&host) && !headers.contains_key("transfer-encoding"));
    let length = headers
        .get("content-length")
        .copied()
        .unwrap_or("0")
        .parse::<usize>()?;
    ensure!(length <= 4096 && head + length <= bytes.len() && len <= head + length);
    let nonce = relay::token();
    let (kind, status, body) = match path {
        "GET / HTTP/1.1" if length == 0 => (
            "text/html",
            "200 OK",
            include_str!("settings.html").replace("NONCE", &nonce),
        ),
        "POST /settings HTTP/1.1"
            if headers.get("origin") == Some(&format!("http://{host}").as_str())
                && headers.get("x-ohp-session") == Some(&key)
                && headers.get("content-type") == Some(&"application/json") =>
        {
            socket.read_exact(&mut bytes[len..head + length])?;
            match request(root, &bytes[head..head + length]) {
                Ok(data) => ("application/json", "200 OK", data.to_string()),
                Err(_) => ("application/json", "400 Bad Request", "{}".to_owned()),
            }
        }
        _ => ("text/plain", "403 Forbidden", String::new()),
    };
    write!(
        socket,
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\nContent-Type: {kind}; charset=utf-8\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCross-Origin-Opener-Policy: same-origin\r\nContent-Security-Policy: default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'; connect-src 'self'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'\r\n\r\n{body}",
        body.len()
    )?;
    Ok(())
}

pub fn open(root: &Path) -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let host = listener.local_addr()?.to_string();
    let key = relay::token();
    listener.set_nonblocking(true)?;
    platform::open(&format!("http://{host}/#{key}"));
    let start = Instant::now();
    while start.elapsed() < SESSION {
        match listener.accept() {
            Ok((mut socket, _)) => {
                let _ = handle(&mut socket, &host, &key, root);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(80))
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
