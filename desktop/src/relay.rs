//! Per-device outbound relay. A rejected or detached registration cannot claim work.
use crate::{
    connection::Endpoint,
    host::{command, descriptor, run},
    platform,
};
use anyhow::{Context, Result, bail, ensure};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use ohp_discovery::Device;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

pub fn random(n: usize) -> Vec<u8> {
    let mut bytes = vec![0; n];
    getrandom::getrandom(&mut bytes).expect("OS random");
    bytes
}
pub fn token() -> String {
    URL_SAFE_NO_PAD.encode(random(24))
}
pub fn directory() -> Result<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) {
        "LOCALAPPDATA"
    } else {
        "HOME"
    })
    .context("home")?;
    let root = PathBuf::from(home).join(if cfg!(windows) {
        crate::DISTRIBUTION.windows_data.as_deref().unwrap_or("OHP")
    } else {
        crate::DISTRIBUTION.unix_data.as_deref().unwrap_or(".ohp")
    });
    fs::create_dir_all(&root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
    }
    Ok(root)
}
pub fn write(path: &Path, data: &Value) -> Result<()> {
    let tmp = path.with_extension(token());
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)?;
    f.write_all(&serde_json::to_vec(data)?)?;
    f.sync_all()?;
    drop(f);
    fs::rename(tmp, path)?;
    Ok(())
}

fn post(server: &Endpoint, auth: &Value, route: &str, payload: Value) -> Result<Value> {
    let agent = auth["agent"].as_str().context("agent")?;
    let key = auth["key"].as_str().context("key")?;
    ensure!(
        agent.len() == 30
            && agent.starts_with("relay-")
            && agent[6..].bytes().all(|b| b.is_ascii_hexdigit())
    );
    ensure!(
        key.len() == 43
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    );
    // Secrets and hardware identifiers stay off the process command line. No redirects.
    let config = format!(
        "header = \"Authorization: Bearer {key}\"\nheader = \"X-OHP-Station: {agent}\"\ndata = {}\n",
        serde_json::to_string(&payload.to_string())?
    );
    let output = run(
        command(crate::host::CURL).args([
            "-q",
            "-sS",
            "--max-time",
            "15",
            "--connect-timeout",
            "6",
            "--proto",
            "=https",
            "-H",
            "Content-Type: application/json",
            "-H",
            &format!("Origin: {}", server.origin()),
            "--config",
            "-",
            &server.url(route),
        ]),
        config.as_bytes(),
    )?;
    let reply: Value = serde_json::from_slice(&output)?;
    if reply["detail"] == "UNAUTHORIZED" {
        return Ok(json!({"detached":true}));
    }
    ensure!(reply.get("detail").is_none() && reply.is_object());
    Ok(reply)
}
fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.parse().ok())
}
fn size(v: &Value) -> Result<(f64, f64)> {
    let (w, h) = (
        number(&v["width_mm"]).context("width")?,
        number(&v["feed_mm"]).context("height")?,
    );
    ensure!(w > 0. && w <= 500. && h > 0. && h <= 500.);
    Ok((w, h))
}
fn matches(dev: &Device, auth: &Value) -> bool {
    let Ok((_w, _h)) = size(&auth["paper"]) else {
        return false;
    };
    if !dev.ready
        || dev.kind != "label_printer"
        || auth["uid"] != dev.id
        || auth["queue"] != dev.queue
    {
        return false;
    }
    #[cfg(windows)]
    if !platform::paper_ok(dev, _w, _h) {
        return false;
    }
    true
}
fn dispatch(auth: &Value, job: &Value) -> Result<Value> {
    let n = auth["number"].as_u64().context("number")?;
    let rid = job["id"].as_str().context("id")?;
    let mut receipt = json!({"queue":format!("label-{n}"),"claim":job["claim"],"status":"review",
        "detail":"请检查打印机、系统队列和实际出纸情况"});
    let attempt = || -> Result<u32> {
        ensure!(rid.len() == 36 && rid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'));
        let pdf = STANDARD.decode(job["pdf"].as_str().context("pdf")?)?;
        ensure!(
            pdf.starts_with(b"%PDF-") && job["digest"] == format!("{:x}", Sha256::digest(&pdf))
        );
        let (w, h) = size(&job["paper"])?;
        ensure!((w, h) == size(&auth["paper"])?);
        let dev = ohp_discovery::discover()?
            .devices
            .into_iter()
            .find(|d| matches(d, auth))
            .context("no printer")?;
        platform::print(&dev, &pdf, rid, w, h)
    };
    if let Ok(id) = attempt() {
        receipt = json!({"queue":format!("label-{n}"),"claim":job["claim"],"status":"submitted",
            "spool_job":format!("label-{n}-{id}")});
    }
    Ok(json!({"shared_job":rid,"receipt":receipt}))
}

#[derive(Clone, Default)]
pub enum State {
    #[default]
    Unknown,
    Pending(String, Instant),
    Connected,
    Ended,
}
pub type Status = Arc<Mutex<State>>;
// This selector never leaves the computer. A port is a connection, not a USB identity.
// Recheck the port, adapter and model on selection, after restarting and on every poll.
pub fn selector(device: &Device) -> Option<String> {
    if device.hardware_id().is_some() || device.manual_only() {
        return Some(device.id.clone());
    }
    let port = device.usb_port.as_deref()?;
    if device.kind != "serial"
        || !device.ready
        || port.is_empty()
        || device.id.strip_prefix("port:") != Some(port)
    {
        return None;
    }
    let data = json!([port, device.usb_code, device.model]).to_string();
    Some(format!("serial:{:x}", Sha256::digest(data.as_bytes())))
}

fn observed(uid: &str, attached: bool) -> Value {
    if uid.starts_with("serial:") {
        json!(attached)
    } else {
        json!(attached.then_some(uid))
    }
}

pub fn request(
    server: &Endpoint,
    device: &Device,
    code: Option<&str>,
) -> Result<(Value, Option<String>)> {
    ensure!(device.manual_only() == code.is_some());
    let uid = selector(device).context("missing port or device")?;
    let agent = format!(
        "relay-{:024x}",
        u128::from_le_bytes(random(16).try_into().unwrap()) >> 32
    );
    let mut host = platform::computer();
    if host.is_empty() {
        host = std::env::consts::OS.to_owned()
    }
    let mut auth = json!({"agent":agent,"key":URL_SAFE_NO_PAD.encode(random(32)),"uid":uid,
        "queue":device.queue,"kind":device.kind});
    if let Some(code) = code {
        let response = post(
            server,
            &auth,
            "register",
            json!({"connection_code":code, "computer":host, "connection":platform::CONNECTION}),
        )?;
        auth["number"] = json!(response["number"].as_u64().context("printer number")?);
        size(&response["paper"])?;
        auth["paper"] = response["paper"].clone();
        return Ok((auth, None));
    }
    let response = post(
        server,
        &auth,
        "register",
        json!({"computer":host,"connection":platform::CONNECTION,
        "enroll":false,"hardware_id":device.hardware_id(),"desktop_device":descriptor(device)}),
    )?;
    let ticket = response["ticket"].as_str().context("missing ticket")?;
    ensure!(ticket.len() == 32 && ticket.bytes().all(|b| b.is_ascii_hexdigit()));
    Ok((auth, Some(ticket.into())))
}
// Hold a shared guard from polling to saving the receipt. Updating requires exclusive access.
pub static ACTIVITY: std::sync::RwLock<()> = std::sync::RwLock::new(());
pub fn spawn(server: &Endpoint, root: &Path, mut auth: Value, status: Status) {
    let root = root.to_owned();
    let server = server.clone();
    thread::spawn(move || {
        let Ok(uid) = auth["uid"].as_str().context("no device").map(str::to_owned) else {
            return;
        };
        let stem = format!("{:x}", Sha256::digest(uid.as_bytes()));
        let file = root.join(format!("{stem}.json"));
        let receipt = root.join(format!("{stem}.receipt"));
        let start = Instant::now();
        let mut approved = auth.get("number").is_some() || auth.get("peripheral").is_some();
        let mut saved = approved && file.exists();
        loop {
            if !approved && start.elapsed() >= Duration::from_secs(600) {
                break;
            }
            let mut tick = || -> Result<bool> {
                if approved && !saved {
                    write(&file, &auth)?;
                    saved = true;
                    *status.lock().unwrap() = State::Connected;
                }
                if saved && receipt.exists() {
                    // Once handed to a driver, only retry the receipt, never the print.
                    let pending: Value = serde_json::from_slice(&fs::read(&receipt)?)?;
                    let result = post(&server, &auth, "receipt", pending)?;
                    ensure!(result["accepted"] == true);
                    fs::remove_file(&receipt)?;
                }
                let device = ohp_discovery::discover()
                    .ok()
                    .into_iter()
                    .flat_map(|scan| scan.devices)
                    .find(|d| {
                        auth["kind"] == d.kind
                            && auth["queue"] == d.queue
                            && selector(d).as_deref() == Some(uid.as_str())
                    });
                let seen = observed(&uid, device.is_some());
                if !approved {
                    let result = post(&server, &auth, "poll", json!({"identifying":seen}))?;
                    if result["detached"] == true {
                        return Ok(false);
                    }
                    if result["approved"] == true {
                        if let Some(number) = result["peripheral"].as_u64() {
                            ensure!(number > 0 && auth["kind"] != "label_printer");
                            auth["peripheral"] = json!(number)
                        } else if auth["kind"] != "label_printer" {
                            bail!("expected peripheral")
                        } else if result["number"].as_u64().is_some() {
                            auth["number"] = result["number"].clone();
                            auth["paper"] = result["paper"].clone();
                        } else {
                            return Ok(false);
                        } // Enrollment only. Original connection still active.
                        approved = true;
                    }
                } else if auth.get("peripheral").is_some() {
                    let result = post(&server, &auth, "poll", json!({"observed":seen}))?;
                    if result["detached"] == true {
                        return Ok(false);
                    }
                    ensure!(result["accepted"] == true);
                } else {
                    let online = device.as_ref().is_some_and(|d| matches(d, &auth));
                    let result = post(
                        &server,
                        &auth,
                        "poll",
                        json!({"shared_ready":online,"hardware_id":device.as_ref().and_then(Device::hardware_id)}),
                    )?;
                    if result["detached"] == true {
                        return Ok(false);
                    }
                    if result["job"].is_object() {
                        let message = dispatch(&auth, &result["job"])?;
                        write(&receipt, &message)?;
                    }
                }
                if approved && saved {
                    *status.lock().unwrap() = State::Connected
                }
                Ok(true)
            };
            let result = {
                let _busy = ACTIVITY.read().unwrap();
                tick()
            };
            match result {
                Ok(false) => break,
                Ok(true) => thread::sleep(Duration::from_secs(3)),
                Err(_) => thread::sleep(Duration::from_secs(6)),
            }
        }
        if saved && !receipt.exists() {
            let _ = fs::remove_file(file);
        }
        *status.lock().unwrap() = State::Ended;
    });
}
pub fn resume(server: &Endpoint, path: &Path) -> Result<(String, Status)> {
    let auth: Value = serde_json::from_slice(&fs::read(path)?)?;
    let uid = auth["uid"].as_str().context("missing id")?.to_owned();
    let manual = auth["kind"] == "label_printer"
        && Device::manual_queue(&uid).is_some_and(|q| auth["queue"] == q);
    let serial = auth["kind"] == "serial"
        && auth["queue"] == ""
        && auth["peripheral"].as_u64().is_some_and(|n| n > 0)
        && uid
            .strip_prefix("serial:")
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    if !manual && !serial && !ohp_discovery::identity::is_hardware_id(&uid) {
        bail!("invalid identity")
    }
    let state = Arc::new(Mutex::new(State::Connected));
    spawn(
        server,
        path.parent().context("parent")?,
        auth,
        state.clone(),
    );
    Ok((uid, state))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_status_is_local_to_the_selected_port() {
        let adapter = |port: &str| {
            let mut dev = Device::new(format!("port:{port}"), "serial", "USB adapter", "", true);
            dev.usb_port = Some(port.into());
            dev
        };
        let a = adapter("COM4");
        let b = adapter("COM5");
        let key = selector(&a).unwrap();
        assert_ne!(key, selector(&b).unwrap());
        assert_eq!(key, selector(&adapter("COM4")).unwrap());
        assert_eq!(observed(&key, true), json!(true));
        assert_eq!(observed(&key, false), json!(false));
        assert_eq!(observed("usb", true), json!("usb"));
        assert_eq!(observed("usb", false), Value::Null);
        assert!(a.hardware_id().is_none());
        assert!(!descriptor(&a).to_string().contains("COM"));
        assert!(selector(&Device::new(a.id.clone(), "serial", "no port", "", true)).is_none());
    }
}
