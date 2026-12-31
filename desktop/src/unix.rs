use crate::host::{command, run};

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
