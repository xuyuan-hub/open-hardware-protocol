#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(all(unix, feature = "bundled-mcp"))]
mod gateway;
mod host;
use ohp_discovery::Inventory;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;
#[cfg(unix)]
#[path = "unix.rs"]
mod platform;

mod relay;
mod update;
use anyhow::{Context, Result, ensure};
use relay::{State, Status};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};
const HOST: &str = "127.0.0.1:18764";
const PAGE: &str = "https://tslab.sjtu.edu.cn/inventory/lab?tab=devices&detect=1";
const ORIGINS: [&str; 2] = ["https://tslab.sjtu.edu.cn", "https://scientex.cn"];

#[derive(Default)]
struct Local {
    selected: HashMap<String, (String, Instant)>,
    workers: HashMap<String, Status>,
}
impl Local {
    fn state(&self, id: &str) -> State {
        self.workers
            .get(id)
            .map(|v| v.lock().unwrap().clone())
            .unwrap_or_default()
    }
    #[cfg(test)]
    fn listing(&mut self, manual: bool, scan: Result<Inventory>) -> Value {
        self.discovery_reply(manual, scan.map(|items| (items, Vec::new())))
    }
    fn discovery_reply(&mut self, manual: bool, scan: Result<(Inventory, Vec<String>)>) -> Value {
        self.selected
            .retain(|_, (_, t)| t.elapsed() < Duration::from_secs(300));
        let mut reply = json!({"version":env!("CARGO_PKG_VERSION"),"ohpVersion":ohp_discovery::VERSION,"autoUpdate":true,"devices":[]});
        #[cfg(all(unix, feature = "bundled-mcp"))]
        {
            reply["managedGateway"] = json!(true);
        }
        let Ok((inventory, mut adapters)) = scan else {
            reply["issue"] = json!("scan_failed");
            return reply;
        };
        if inventory.identity_conflict {
            reply["issue"] = json!("identity_conflict");
        }
        let mut manual_usb = 0;
        let mut local_serial = Vec::new();
        let mut items = Vec::new();
        for device in inventory.devices {
            if device.manual_only() != manual {
                if !manual && device.usb_port.is_some() {
                    manual_usb += 1;
                }
                continue;
            }
            let mut entry = host::descriptor(&device);
            if let Some(key) = relay::selector(&device) {
                let token = relay::token();
                entry["token"] = json!(token);
                entry["connected"] = json!(matches!(self.state(&key), State::Connected));
                self.selected.insert(token, (key, Instant::now()));
            } else if device.kind != "serial" {
                continue;
            } else {
                entry["unavailable"] = json!(true);
            }
            if device.kind == "serial" {
                if let Some(port) = device.usb_port.as_deref() {
                    entry["serialPort"] = json!(port);
                }
                if device.hardware_id().is_none() {
                    if let Some(code) = device.usb_code {
                        // Both IOKit and the serial driver can report the same adapter.
                        // Consume one observation only, as two adapters can share a VID:PID.
                        if let Some(i) = adapters.iter().position(|item| *item == code) {
                            adapters.remove(i);
                        }
                        entry["usbId"] = json!(code);
                    }
                    local_serial.push(entry);
                    continue;
                }
            } else if let Some(port) = device.usb_port {
                entry["port"] = json!(port);
            }
            items.push(entry);
        }
        if !manual {
            for code in adapters {
                let model = ohp_discovery::Device::serial_model(&code, "USB 转串口");
                local_serial.push(json!({"kind":"serial","model":model,"usbId":code}));
            }
        }
        if !local_serial.is_empty() {
            reply["localSerial"] = json!(local_serial);
        }
        if manual_usb > 0 {
            reply["manualUsb"] = json!(manual_usb);
        }
        reply["devices"] = json!(items);
        reply
    }
    fn request(&mut self, path: &str, code: Option<&str>) -> Result<Value> {
        if matches!(path, "/v1/discover" | "/v1/printers") {
            ensure!(code.is_none());
            return Ok(self.discovery_reply(
                path == "/v1/printers",
                ohp_discovery::discover_with_local_serial(),
            ));
        }
        let token = path.strip_prefix("/v1/connect/").context("path")?;
        let (id, when) = self.selected.get(token).context("selection")?.clone();
        ensure!(when.elapsed() < Duration::from_secs(300));
        ensure!(ohp_discovery::Device::manual_queue(&id).is_some() == code.is_some());
        match self.state(&id) {
            State::Pending(ticket, t) if t.elapsed() < Duration::from_secs(600) => {
                return Ok(json!({"ticket":ticket}));
            }
            State::Connected | State::Pending(_, _) => anyhow::bail!("in use"),
            _ => (),
        }
        let dev = ohp_discovery::discover()?
            .devices
            .into_iter()
            .find(|d| relay::selector(d).as_deref() == Some(id.as_str()))
            .context("disconnected")?;
        let root = relay::directory()?;
        let (registration, ticket) = relay::request(&dev, code)?;
        let state = Status::default();
        *state.lock().unwrap() = match &ticket {
            Some(v) => State::Pending(v.clone(), Instant::now()),
            None => State::Connected,
        };
        self.workers.insert(id, state.clone());
        relay::spawn(&root, registration, state);
        Ok(match ticket {
            Some(v) => json!({"ticket":v}),
            None => json!({"paired":true}),
        })
    }
}

fn parse(request: &str) -> Result<(&str, &str, &str, Option<&str>)> {
    let mut lines = request.split("\r\n");
    let mut first = lines.next().context("request")?.split_ascii_whitespace();
    let method = first.next().context("method")?;
    let path = first.next().context("path")?;
    ensure!(
        matches!(method, "OPTIONS" | "POST" | "GET")
            && first.next() == Some("HTTP/1.1")
            && first.next().is_none()
    );
    ensure!(
        (method == "GET" && path == "/")
            || (method != "GET"
                && (matches!(path, "/v1/discover" | "/v1/printers")
                    || path
                        .strip_prefix("/v1/connect/")
                        .is_some_and(|v| v.len() == 32
                            && v.bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)))))
    );
    let mut fields = HashMap::new();
    for line in lines.take_while(|l| !l.is_empty()) {
        let (k, v) = line.split_once(':').context("header")?;
        ensure!(fields.insert(k.to_ascii_lowercase(), v.trim()).is_none());
    }
    ensure!(fields.get("host") == Some(&HOST));
    ensure!(
        !fields.contains_key("transfer-encoding")
            && fields.get("content-length").is_none_or(|s| *s == "0")
    );
    if method == "GET" {
        return Ok((method, path, "", None));
    }
    let origin = *fields.get("origin").context("origin")?;
    ensure!(ORIGINS.contains(&origin) || origin == "http://127.0.0.1:18764");
    if method == "POST" {
        ensure!(fields.get("x-scientex-ohp") == Some(&"1"))
    }
    let code = fields.get("x-ohp-pair").copied();
    if let Some(s) = code {
        ensure!(
            s.len() == 16
                && s.bytes().all(|ch| ch.is_ascii_hexdigit())
                && path.starts_with("/v1/connect/")
        );
    }
    Ok((method, path, origin, code))
}
fn handle(mut stream: TcpStream, local: &mut Local) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut bytes = [0; 8192];
    let mut len = 0;
    while !bytes[..len].ends_with(b"\r\n\r\n") {
        let read = stream.read(&mut bytes[len..])?;
        ensure!(read > 0);
        len += read;
    }
    let Ok((method, path, origin, code)) = parse(std::str::from_utf8(&bytes[..len])?) else {
        stream.write_all(
            b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        )?;
        return Ok(());
    };
    if method == "GET" {
        let nonce = relay::token();
        let body = include_str!("bridge.html").replace("NONCE", &nonce);
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Security-Policy: default-src 'none'; frame-ancestors 'none'; base-uri 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; connect-src 'self'\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: same-origin\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )?;
        return Ok(());
    }
    let (status, body) = if method == "OPTIONS" {
        ("204 No Content", String::new())
    } else {
        match local.request(path, code) {
            Ok(v) => ("200 OK", v.to_string()),
            Err(_) => ("409 Conflict", "{}".into()),
        }
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nAccess-Control-Allow-Origin: {origin}\r\nVary: Origin\r\nAccess-Control-Allow-Methods: POST\r\nAccess-Control-Allow-Headers: X-Scientex-OHP, X-OHP-Pair\r\nAccess-Control-Allow-Private-Network: true\r\nCache-Control: no-store\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )?;
    Ok(())
}

fn main() -> Result<()> {
    let arg = std::env::args().nth(1);
    let root = relay::directory()?;
    let updates = root.join("updates");
    match arg.as_deref() {
        Some("--version") => {
            println!("{}", update::version(&updates));
            return Ok(());
        }
        Some("--worker") => (),
        other => return update::launch(&updates, other != Some("--background")),
    }
    let listener = TcpListener::bind(HOST)?;
    let entries = std::fs::read_dir(&root)?;
    update::ready(&std::env::args().nth(2).context("version")?, &root)?;
    let mut local = Local::default();
    for f in entries.flatten() {
        if f.path().extension().is_some_and(|ext| ext == "json")
            && let Ok((key, state)) = relay::resume(&f.path())
        {
            local.workers.insert(key, state);
        }
    }
    let local = std::sync::Arc::new(std::sync::Mutex::new(local));
    update::monitor(root, local.clone());
    for stream in listener.incoming().flatten() {
        let _ = handle(stream, &mut local.lock().unwrap());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ohp_discovery::{Device, identity};
    fn printer(port: &str, serial: &str) -> Device {
        let mut d = Device::new(
            identity::usb(0xabcd, 0x0102, serial).unwrap(),
            "label_printer",
            "Deli DL-320 PRO",
            &format!("Deli-{port}"),
            true,
        );
        d.usb_port = Some(port.to_owned());
        d
    }
    #[test]
    fn local_selection_is_private_and_uses_ohp_identity() {
        let mut local = Local::default();
        let devices = vec![printer("USB002", "ZX-1903"), printer("USB001", "ZX-1902")];
        assert!(
            devices
                .iter()
                .all(|d| host::descriptor(d).get("port").is_none())
        );
        let reply = local.listing(false, Ok(Inventory::new(devices.clone())));
        assert_eq!(reply["ohpVersion"], ohp_discovery::VERSION);
        assert_eq!(reply["devices"].as_array().unwrap().len(), 2);
        for (i, (port, serial)) in [("USB001", "ZX-1902"), ("USB002", "ZX-1903")]
            .iter()
            .enumerate()
        {
            let d = &reply["devices"][i];
            assert_eq!(d["port"], *port);
            assert_eq!(d["connected"], false);
            let id = identity::usb(0xabcd, 0x0102, serial).unwrap();
            assert_eq!(local.selected[d["token"].as_str().unwrap()].0, id);
            assert!(!reply.to_string().contains(&id));
        }
        assert_eq!(
            local.listing(true, Ok(Inventory::new(devices)))["devices"],
            json!([])
        );
    }
    #[test]
    fn manual_serial_selection_rechecks_adapter_and_port() {
        let mut local = Local::default();
        let mut port = Device::new(
            "port:/dev/cu.usbserial-140".into(),
            "serial",
            "PL2303",
            "",
            true,
        );
        port.usb_port = Some("/dev/cu.usbserial-140".into());
        let reply = local.listing(false, Ok(Inventory::new(vec![port.clone()])));
        assert_eq!(
            reply["localSerial"][0]["serialPort"],
            "/dev/cu.usbserial-140"
        );
        let token = reply["localSerial"][0]["token"].as_str().unwrap();
        assert_eq!(reply["localSerial"][0]["connected"], false);
        let key = local.selected[token].0.clone();
        assert!(key.starts_with("serial:") && !key.contains("usbserial"));
        assert!(
            local
                .request(&format!("/v1/connect/{token}"), Some("0123456789ABCDEF"))
                .is_err()
        );
        local.workers.insert(
            key.clone(),
            std::sync::Arc::new(std::sync::Mutex::new(State::Connected)),
        );
        let next = local.listing(false, Ok(Inventory::new(vec![port.clone()])));
        assert_eq!(next["localSerial"][0]["connected"], true);
        let mut other = port.clone();
        other.model = "Another USB adapter".into();
        assert_ne!(relay::selector(&other), Some(key.clone()));
        other = port.clone();
        other.usb_code = Some("1234:5678".into());
        assert_ne!(relay::selector(&other), Some(key));
        other.ready = false;
        assert!(relay::selector(&other).is_none());
        assert_eq!(reply["devices"], json!([]));
        let manual = local.listing(true, Ok(Inventory::new(vec![port.clone()])));
        assert_eq!(manual["devices"], json!([]));
        assert!(manual.get("localSerial").is_none());
        port.id = identity::usb(0x067b, 0x2303, "ZX-1902").unwrap();
        let found = local.listing(false, Ok(Inventory::new(vec![port])));
        assert!(found["devices"][0]["token"].is_string());
        assert_eq!(found["devices"][0]["serialPort"], "/dev/cu.usbserial-140");
        assert!(found.get("localSerial").is_none());
    }

    #[test]
    fn usb_observation_alone_is_not_a_selectable_port() {
        let mut local = Local::default();
        let sample = || Ok((Inventory::new(vec![]), vec!["067b:2303".into()]));
        let reply = local.discovery_reply(false, sample());
        assert_eq!(
            reply["localSerial"],
            json!([{"kind":"serial","model":"PL2303 USB 转串口","usbId":"067b:2303"}])
        );
        assert_eq!(reply["devices"], json!([]));
        assert!(reply.get("manualUsb").is_none());
        let printers = local.discovery_reply(true, sample());
        assert!(printers.get("localSerial").is_none());
        assert_eq!(printers["devices"], json!([]));
        assert!(local.selected.is_empty());
    }

    #[test]
    fn one_diagnostic_per_adapter_even_with_matching_port_and_identical_models() {
        let mut local = Local::default();
        let mut port = Device::new(
            "port:/dev/cu.usbserial-140".into(),
            "serial",
            "PL2303 USB 转串口",
            "",
            true,
        );
        port.usb_port = Some("/dev/cu.usbserial-140".into());
        port.usb_code = Some("067b:2303".into());
        for n in [1, 2] {
            let result = local.discovery_reply(
                false,
                Ok((
                    Inventory::new(vec![port.clone()]),
                    vec!["067b:2303".into(); n],
                )),
            );
            let list = result["localSerial"].as_array().unwrap();
            assert_eq!(list.len(), n);
            assert_eq!(list[0]["serialPort"], "/dev/cu.usbserial-140");
            assert!(list.iter().all(|p| p["usbId"] == "067b:2303"));
            if n == 2 {
                assert!(list[1].get("serialPort").is_none());
                assert!(list[1].get("token").is_none());
            }
            assert!(list[0]["token"].is_string());
            assert_eq!(local.selected.len(), n);
        }
    }
    #[test]
    fn manual_queue_is_only_returned_to_the_pairing_dialog() {
        let mut local = Local::default();
        let mut queue = Device::manual("Deli", true);
        queue.usb_port = Some("USB001".into());
        let reply = local.listing(false, Ok(Inventory::new(vec![queue.clone()])));
        assert_eq!(reply["manualUsb"], 1);
        assert_eq!(reply["devices"], json!([]));
        let manual = local.listing(true, Ok(Inventory::new(vec![queue])));
        assert_eq!(manual["devices"][0]["model"], "Deli");
    }
    #[test]
    fn duplicate_ids_or_failed_scan_cannot_look_like_empty_success() {
        let mut local = Local::default();
        let scan = Inventory::new(vec![
            printer("USB001", "ZX-1902"),
            printer("USB002", "ZX-1902"),
        ]);
        let reply = local.listing(false, Ok(scan));
        assert_eq!(reply["issue"], "identity_conflict");
        assert_eq!(reply["devices"], json!([]));
        let failed = local.listing(false, Err(anyhow::anyhow!("backend error")));
        assert_eq!(failed["issue"], "scan_failed");
        assert!(
            local
                .listing(false, Ok(Inventory::new(vec![])))
                .get("issue")
                .is_none()
        );
        assert!(local.selected.is_empty());
    }
    #[test]
    fn pending_selection_is_idempotent_until_the_token_expires() {
        let mut local = Local::default();
        let printer = printer("USB001", "ZX-1902");
        let id = printer.id.clone();
        let reply = local.listing(false, Ok(Inventory::new(vec![printer])));
        let token = reply["devices"][0]["token"].as_str().unwrap();
        let path = format!("/v1/connect/{token}");
        let ticket = "a".repeat(32);
        let state = Status::default();
        *state.lock().unwrap() = State::Pending(ticket.clone(), Instant::now());
        local.workers.insert(id, state);

        // Repeated clicks return the pending request without a second registration.
        assert_eq!(
            local.request(&path, None).unwrap(),
            json!({"ticket":ticket})
        );
        assert!(local.request(&path, Some("0123456789ABCDEF")).is_err());
        local.selected.get_mut(token).unwrap().1 -= Duration::from_secs(301);
        assert!(local.request(&path, None).is_err());
    }

    #[test]
    fn local_cors_and_no_untrusted_sites() {
        let text = format!(
            "POST /v1/discover HTTP/1.1\r\nHost: {HOST}\r\nOrigin: {}\r\nX-Scientex-OHP: 1\r\n\r\n",
            ORIGINS[0]
        );
        assert!(parse(&text).is_ok());
        let pair = text.replace(
            "X-Scientex-OHP: 1",
            "X-Scientex-OHP: 1\r\nX-OHP-Pair: 0123456789ABCDEF",
        );
        assert!(parse(&pair).is_err());
        let command = pair.replace("discover", &format!("connect/{}", relay::token()));
        assert!(parse(&command).is_ok());
        assert!(parse(&command.replace("ABCDEF", "!")).is_err());
        assert!(parse(&format!("GET / HTTP/1.1\r\nHost: {HOST}\r\n\r\n")).is_ok());
        assert!(parse(&text.replace(ORIGINS[0], "http://127.0.0.1:18764")).is_ok());
        assert!(parse(&text.replace("/v1/discover", "/")).is_err());
        for wrong in [
            text.replace("POST", "GET"),
            text.replace(HOST, "another.example"),
            text.replace("OHP: 1", "OHP: 0"),
            text.replace(ORIGINS[0], "null"),
            text.replace(ORIGINS[0], "https://tslab.sjtu.edu.cn.example.org"),
        ] {
            assert!(parse(&wrong).is_err())
        }
        assert!(
            Local::default()
                .request("/v1/connect/invalid", None)
                .is_err()
        )
    }
}
