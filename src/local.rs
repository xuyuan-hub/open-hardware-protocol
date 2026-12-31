//! Host-only operations. Neither native identifiers nor output paths are MCP parameters.
use crate::{catalog::validate, drivers};
use anyhow::{Result, bail, ensure};
use serde_json::Value;
use std::{
    io::{Read, Seek, Write},
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};
use wait_timeout::ChildExt;

pub(crate) fn run(command: &mut Command, input: &[u8], timeout: Duration) -> Result<Vec<u8>> {
    let mut data = tempfile::tempfile()?;
    data.write_all(input)?;
    data.rewind()?;
    let mut result = tempfile::tempfile()?;
    let mut child = command
        .env("LC_ALL", "C")
        .stdin(data)
        .stdout(result.try_clone()?)
        .stderr(Stdio::null())
        .spawn()?;
    match child.wait_timeout(timeout)? {
        Some(status) => ensure!(status.success(), "BACKEND_UNAVAILABLE"),
        None => {
            let _ = child.kill();
            let _ = child.wait();
            bail!("BACKEND_TIMEOUT");
        }
    }
    ensure!(
        result.metadata()?.len() <= 200_000_000,
        "BACKEND_RESPONSE_TOO_LARGE"
    );
    result.rewind()?;
    let mut bytes = vec![];
    result.read_to_end(&mut bytes)?;
    Ok(bytes)
}
pub(crate) fn python(code: &str) -> Command {
    let mut c = Command::new(if cfg!(windows) { "python" } else { "python3" });
    c.args(["-I", "-c", code]);
    c
}
pub fn camera_helper() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").ok_or_else(|| anyhow::anyhow!("HOME_UNAVAILABLE"))?;
    Ok(PathBuf::from(home).join(".open-hardware-protocol/uvc-v2"))
}
pub fn build_camera() -> Result<()> {
    ensure!(cfg!(target_os = "macos"), "MACOS_ONLY");
    let target = camera_helper()?;
    let dir = target.parent().unwrap();
    std::fs::create_dir_all(dir)?;
    let tmp = tempfile::tempdir_in(dir)?;
    let source = tmp.path().join("uvc.swift");
    let bin = tmp.path().join("uvc");
    std::fs::write(&source, include_bytes!("../native/uvc.swift"))?;
    ensure!(
        Command::new("/usr/bin/swiftc")
            .arg(source)
            .arg("-o")
            .arg(&bin)
            .status()?
            .success(),
        "COMPILATION_FAILED"
    );
    std::fs::rename(bin, target)?;
    Ok(())
}
pub fn list_cameras() -> Result<Value> {
    Ok(serde_json::from_slice(&run(
        Command::new(camera_helper()?).arg("list"),
        &[],
        Duration::from_secs(8),
    )?)?)
}
pub fn preview(params: &Value) -> Result<Vec<u8>> {
    let c: Value = serde_json::from_str(include_str!("../capabilities/label_print_v2.json"))?;
    validate(&c["inputSchema"], params)?;
    drivers::pdf::render(params, &Value::Null)
}
pub use ohp_discovery::identity::serial_ports;
pub fn queues() -> Result<String> {
    let printers = ohp_discovery::discover()?
        .devices
        .into_iter()
        .filter(|d| d.kind == "label_printer")
        .map(|d| d.queue)
        .collect::<Vec<_>>();
    Ok(printers.join("\n"))
}

/// Host-only inventory. This is not a network scan or an MCP catalog extension.
pub fn discover() -> Result<Value> {
    let (inventory, local_serial) = ohp_discovery::discover_with_local_serial()?;
    let devices: Vec<_> = inventory
        .devices
        .iter()
        .map(|d| {
            let mut entry = serde_json::json!({
                "kind":d.kind, "model":d.model, "hardware_id":d.hardware_id(),
                "queue":d.queue, "ready":d.ready, "port":d.usb_port
            });
            if let Some(code) = &d.usb_code {
                entry["usb_id"] = serde_json::json!(code);
            }
            entry
        })
        .collect();
    let mut result = serde_json::json!({
        "version":ohp_discovery::VERSION, "devices":devices, "identity_conflict":inventory.identity_conflict
    });
    if !local_serial.is_empty() {
        result["local_serial"] = serde_json::json!(local_serial);
    }
    Ok(result)
}
