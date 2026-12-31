#![forbid(unsafe_code)]
//! Local, read-only hardware observations. No registration, transport or printing.
//! Queue names and USB port labels stay local. Only hardware_id() identifies a device.
pub mod identity;
#[cfg(unix)]
mod unix;
#[cfg(any(windows, test))]
mod windows;

use anyhow::{Result, ensure};
use std::{
    collections::HashMap,
    io::Read,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
#[derive(Clone)]
pub struct Device {
    pub id: String,
    pub kind: &'static str,
    pub model: String,
    pub queue: String,
    pub ready: bool,
    uri: Option<String>,
    // Only shown in the local chooser. Never part of a registration or identity.
    pub usb_port: Option<String>,
    /// Local USB vendor and product code (VID:PID). Never a device identity.
    pub usb_code: Option<String>,
}
impl Device {
    pub fn new(id: String, kind: &'static str, model: &str, queue: &str, ready: bool) -> Self {
        let model: String = model
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        Self {
            id,
            kind,
            model: if model.is_empty() { kind.into() } else { model },
            queue: queue.into(),
            ready,
            uri: None,
            usb_port: None,
            usb_code: None,
        }
    }
    /// Display a known adapter by model without inferring the connected instrument.
    pub fn serial_model<'a>(code: &str, fallback: &'a str) -> &'a str {
        if code == "067b:2303" {
            "PL2303 USB 转串口"
        } else {
            fallback
        }
    }
    // A local selector is not a hardware identity.
    pub fn manual(queue: &str, ready: bool) -> Self {
        Self::new(
            format!("local:{queue}"),
            "label_printer",
            queue,
            queue,
            ready,
        )
    }
    pub fn manual_queue(key: &str) -> Option<&str> {
        key.strip_prefix("local:").filter(|q| !q.is_empty())
    }
    pub fn manual_only(&self) -> bool {
        Self::manual_queue(&self.id).is_some()
    }

    pub fn hardware_id(&self) -> Option<&str> {
        identity::is_hardware_id(&self.id).then_some(&self.id)
    }
    pub fn matches_uri(&self, expected: &str) -> bool {
        self.uri.as_deref() == Some(expected)
    }
}

pub struct Inventory {
    pub devices: Vec<Device>,
    pub identity_conflict: bool,
}
impl Inventory {
    /// Exclude every occurrence of a duplicate. Never select a winner by enumeration order.
    pub fn new(mut all: Vec<Device>) -> Self {
        let mut counts = HashMap::new();
        for d in &all {
            *counts.entry(d.id.clone()).or_insert(0usize) += 1;
        }
        all.retain(|d| counts[&d.id] == 1);
        all.sort_by(|a, b| (&a.model, &a.usb_port).cmp(&(&b.model, &b.usb_port)));

        Self {
            devices: all,
            identity_conflict: counts.values().any(|n| *n > 1),
        }
    }
    pub fn printer(&self, queue: &str) -> Option<&Device> {
        let mut candidates = self
            .devices
            .iter()
            .filter(|d| d.kind == "label_printer" && d.queue == queue);
        let candidate = candidates.next()?;
        candidates.next().is_none().then_some(candidate)
    }
}

pub fn discover() -> Result<Inventory> {
    Ok(discover_with_local_serial()?.0)
}

/// Also report unidentifiable USB serial adapters as local diagnostics.
/// Each entry is a VID:PID, never a selector or a hardware identifier.
/// Two identical adapters may legitimately return the same string twice.
pub fn discover_with_local_serial() -> Result<(Inventory, Vec<String>)> {
    #[cfg(windows)]
    let (devices, local_serial) = (windows::scan()?, Vec::new());
    #[cfg(unix)]
    let (devices, local_serial) = unix::scan()?;
    Ok((Inventory::new(devices), local_serial))
}

// Drain output concurrently so long driver lists cannot fill a pipe and stall discovery.
fn run(command: &mut Command) -> Result<Vec<u8>> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut process = command
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut pipe = process.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut bytes = vec![];
        pipe.read_to_end(&mut bytes).map(|_| bytes)
    });
    // Do not install a process-wide SIGCHLD handler in the embedding application.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = process.try_wait()? {
            ensure!(status.success(), "BACKEND_UNAVAILABLE");
            if reader.is_finished() {
                break;
            }
        }
        if Instant::now() >= deadline {
            let _ = process.kill();
            let _ = process.wait();
            anyhow::bail!("BACKEND_TIMEOUT");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(reader
        .join()
        .map_err(|_| anyhow::anyhow!("BACKEND_UNAVAILABLE"))??)
}
