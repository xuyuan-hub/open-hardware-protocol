use anyhow::{Result, ensure};
use ohp_discovery::Device;
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};

pub const CURL: &str = if cfg!(windows) {
    r"C:\Windows\System32\curl.exe"
} else {
    "/usr/bin/curl"
};

// Only these display fields belong to an application for registration.
pub fn descriptor(device: &Device) -> Value {
    json!({"kind":device.kind,"model":device.model})
}
pub fn command(path: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    c
}
pub fn run(command: &mut Command, input: &[u8]) -> Result<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let sent = child.stdin.take().unwrap().write_all(input);
    let output = child.wait_with_output()?;
    sent?;
    ensure!(output.status.success(), "system command failed");
    Ok(output.stdout)
}
