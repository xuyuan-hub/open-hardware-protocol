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
pub fn serial_ports() -> Result<Vec<String>> {
    Ok(serialport::available_ports()?
        .into_iter()
        .map(|p| p.port_name)
        .collect())
}
pub fn queues() -> Result<String> {
    let data = if cfg!(windows) {
        run(
            &mut python("import win32print as w\nfor r in w.EnumPrinters(6): print(r[2])"),
            &[],
            Duration::from_secs(10),
        )?
    } else {
        run(
            Command::new("/usr/bin/lpstat").arg("-a"),
            &[],
            Duration::from_secs(6),
        )?
    };
    Ok(String::from_utf8_lossy(&data).into_owned())
}
