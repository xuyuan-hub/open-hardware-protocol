//! Install the exact signed release's gateway alongside other running versions.
use anyhow::{Result, ensure};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};
pub fn activate(root: &Path) -> Result<()> {
    let path = crate::bridge::executable(root);
    fs::create_dir_all(path.parent().unwrap())?;
    let bytes = include_bytes!(concat!(env!("OHP_MCP_DIR"), "/open-hardware.gz"));
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(&bytes[..]).read_to_end(&mut data)?;
    if fs::read(&path).is_ok_and(|b| b == data) {
        return Ok(());
    }
    let tmp = path.with_extension(crate::relay::token());
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)?;
    f.write_all(&data)?;
    f.sync_all()?;
    drop(f);
    fs::rename(tmp, &path)?;
    let reply = crate::host::command(path).arg("--version").output()?;
    ensure!(
        reply.status.success()
            && String::from_utf8(reply.stdout)?.trim()
                == format!("open-hardware-protocol {}", ohp_discovery::VERSION)
    );
    Ok(())
}
