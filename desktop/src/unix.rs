use crate::host::{command, run};
use anyhow::{Result, ensure};
use ohp_discovery::Device;

pub const CONNECTION: &str = "CUPS";
pub fn open(url: &str) {
    let executable = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "/usr/bin/xdg-open"
    };
    let _ = command(executable).arg(url).spawn();
}
pub fn computer() -> String {
    String::from_utf8_lossy(&run(&mut command("/bin/hostname"), b"").unwrap_or_default())
        .trim()
        .chars()
        .take(64)
        .collect()
}
pub fn print(device: &Device, pdf: &[u8], rid: &str, width: f64, height: f64) -> Result<u32> {
    let size = format!(
        "Custom.{:.6}x{:.6}",
        width * 72. / 25.4,
        height * 72. / 25.4
    );
    let mut lp = command("/usr/bin/lp");
    lp.env("LC_ALL", "C").args([
        "-d",
        &device.queue,
        "-n",
        "1",
        "-t",
        &format!("Scientex {rid}"),
    ]);
    for opt in [
        &format!("media={size}"),
        &format!("PageSize={size}"),
        "orientation-requested=3",
        "print-scaling=none",
        "job-sheets=none,none",
        "number-up=1",
        "AutoRotate=0",
        "ImageRotateAngle=0",
    ] {
        lp.args(["-o", opt]);
    }
    let bytes = run(lp.arg("-"), pdf)?;
    let line = std::str::from_utf8(&bytes)?;
    let spool = line
        .strip_prefix(&format!("request id is {}-", device.queue))
        .and_then(|v| v.split_whitespace().next())
        .unwrap_or("")
        .parse::<u32>()?;
    ensure!(spool > 0);
    Ok(spool)
}
