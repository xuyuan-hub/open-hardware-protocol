//! Optional machine startup. System approval is requested only by the
//! interactive settings process. The device worker always runs as its owner.
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn launcher(root: &Path) -> PathBuf {
    root.join("startup")
        .join(if cfg!(windows) { "ohp.exe" } else { "ohp" })
}

pub fn enabled(root: &Path) -> bool {
    launcher(root).is_file() && platform::installed(root)
}

pub fn configure(root: &Path, on: bool) -> Result<()> {
    let exe = launcher(root);
    let existed = exe.is_file();
    if !on && !platform::installed(root) {
        return Ok(());
    }
    if on {
        if enabled(root) {
            return Ok(());
        }
        // A downloaded .app or the current signed update may move or expire.
        // Never point a boot job at Downloads or a disposable version directory.
        fs::create_dir_all(exe.parent().unwrap())?;
        let tmp = exe.with_extension(crate::relay::token());
        let stage = || -> Result<()> {
            fs::copy(std::env::current_exe()?, &tmp)?;
            fs::rename(&tmp, &exe)?;
            Ok(())
        };
        let result = stage();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result?;
    }
    let result = platform::configure(&exe, on);
    if on && !existed && result.is_err() && !platform::installed(root) {
        let _ = fs::remove_file(&exe);
        let _ = fs::remove_dir(exe.parent().unwrap());
    }
    // Disabling changes future boots only. A running supervisor must keep
    // its executable for the next worker restart, including a profile change.
    result
}

#[cfg(unix)]
mod platform {
    use super::*;
    use crate::host::{command, run};

    #[cfg(target_os = "macos")]
    const FILE: &str = "/Library/LaunchDaemons/org.openhardwareprotocol.desktop.plist";
    #[cfg(not(target_os = "macos"))]
    const FILE: &str = "/etc/systemd/system/ohp-desktop.service";

    #[cfg(any(target_os = "macos", test))]
    fn launchd(user: &str, home: &str, exe: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>org.openhardwareprotocol.desktop</string>
<key>UserName</key><string>{user}</string>
<key>EnvironmentVariables</key><dict><key>HOME</key><string>{home}</string></dict>
<key>ProgramArguments</key><array><string>{exe}</string><string>--background</string></array>
<key>RunAtLoad</key><true/>
<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
<key>ThrottleInterval</key><integer>15</integer>
</dict></plist>"#
        )
    }
    #[cfg(any(not(target_os = "macos"), test))]
    fn systemd(user: &str, home: &str, exe: &str) -> String {
        format!(
            r#"[Unit]
Description=OHP device service
After=local-fs.target
RequiresMountsFor="{home}"

[Service]
Type=simple
User={user}
Environment="HOME={home}"
ExecStart="{exe}" --background
Restart=on-failure
RestartSec=15
NoNewPrivileges=yes
UMask=0077

[Install]
WantedBy=multi-user.target
"#
        )
    }
    fn valid_path(s: &str) -> bool {
        s.starts_with('/')
            && s.chars()
                .all(|c| c.is_alphanumeric() || "/._- ".contains(c))
    }
    fn definition(exe: &Path) -> Result<String> {
        let username = String::from_utf8(run(command("/usr/bin/id").arg("-un"), b"")?)?;
        let user = username.trim();
        let home = std::env::var("HOME")?;
        let path = exe.to_str().context("path")?;
        ensure!(
            user != "root"
                && !user.is_empty()
                && !user.starts_with('-')
                && user
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
        );
        ensure!(valid_path(&home) && valid_path(path) && exe.starts_with(&home));
        #[cfg(target_os = "macos")]
        return Ok(launchd(user, &home, path));
        #[cfg(not(target_os = "macos"))]
        return Ok(systemd(user, &home, path));
    }
    pub fn installed(root: &Path) -> bool {
        let Ok(text) = fs::read_to_string(FILE) else {
            return false;
        };
        text.contains(launcher(root).to_string_lossy().as_ref())
            && (cfg!(target_os = "macos")
                || Path::new("/etc/systemd/system/multi-user.target.wants/ohp-desktop.service")
                    .exists())
    }
    pub fn configure(exe: &Path, on: bool) -> Result<()> {
        let contents = definition(exe)?;
        // No request body is interpolated. Only validated OS identity and paths.
        // Do not replace or remove another account's job, or run the app as root.
        let mut script = format!(
            "set -eu\numask 022\nfile='{FILE}'\ndata='{contents}'\ntest ! -L \"$file\"\nif test -e \"$file\"; then test \"$(cat \"$file\")\" = \"$(printf '%s' \"$data\")\"; fi\n"
        );
        if on {
            script.push_str(
                "if ! test -e \"$file\"; then (set -C; printf '%s' \"$data\" > \"$file\"); fi\n",
            );
            #[cfg(not(target_os = "macos"))]
            script.push_str(
                "/usr/bin/systemctl daemon-reload\n/usr/bin/systemctl enable ohp-desktop.service\n",
            );
        } else {
            #[cfg(not(target_os = "macos"))]
            script.push_str(
                "if test -e \"$file\"; then /usr/bin/systemctl disable ohp-desktop.service; fi\n",
            );
            script.push_str("if test -e \"$file\"; then /bin/rm \"$file\"; fi\n");
            #[cfg(not(target_os = "macos"))]
            script.push_str("/usr/bin/systemctl daemon-reload\n");
        }
        #[cfg(target_os = "macos")]
        let status = command("/usr/bin/osascript")
            .args([
                "-e",
                r#"on run argv
do shell script (item 1 of argv) with administrator privileges
end run"#,
                &script,
            ])
            .status()?;
        #[cfg(not(target_os = "macos"))]
        let status = command("/usr/bin/pkexec")
            .args(["/bin/sh", "-c", &script])
            .status()?;
        ensure!(status.success(), "system approval");
        Ok(())
    }
    #[cfg(test)]
    #[test]
    fn native_boot_files_are_headless_and_unprivileged() {
        let exe = "/home/Local User/.config/ohp";
        let daemon = launchd("demo", "/home/Local User", exe);
        let unit = systemd("demo", "/home/Local User", exe);
        for file in [&daemon, &unit] {
            assert!(file.contains("demo") && file.contains("--background") && file.contains(exe));
            assert!(!file.contains("root") && !file.contains("https://"));
        }
        assert!(daemon.contains("RunAtLoad") && unit.contains("multi-user.target"));
        assert!(valid_path("/Users/实验 室"));
        for bad in [
            "/home/a%u",
            "/home/a'",
            "/a&b",
            "$(id)",
            "/home/a\nUser=root",
        ] {
            assert!(!valid_path(bad))
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::host::{command, run};
    const SHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
    fn powershell(script: &str) -> Result<String> {
        Ok(String::from_utf8(run(
            command(SHELL).args(["-NoProfile", "-NonInteractive", "-Command", script]),
            b"",
        )?)?)
    }
    pub fn installed(root: &Path) -> bool {
        let expected = launcher(root);
        let Some(name) = expected.to_str() else {
            return false;
        };
        if !safe(name) {
            return false;
        }
        powershell(&format!("$t=Get-ScheduledTask -TaskPath '\\' -TaskName 'OHP Desktop' -ErrorAction SilentlyContinue; if ($t -and $t.Settings.Enabled -and $t.Actions.Execute -eq '{name}') {{ 'enabled' }}")).is_ok_and(|s|s.trim()=="enabled")
    }
    fn safe(name: &str) -> bool {
        name.chars()
            .all(|c| c.is_alphanumeric() || r":\._- ()".contains(c))
    }
    pub fn configure(exe: &Path, on: bool) -> Result<()> {
        let name = exe.to_str().context("path")?;
        ensure!(safe(name));
        let sid = powershell("[Security.Principal.WindowsIdentity]::GetCurrent().User.Value")?;
        let sid = sid.trim();
        ensure!(
            sid.starts_with("S-1-") && sid[1..].bytes().all(|c| c.is_ascii_digit() || c == b'-')
        );
        let action = if on { "enable" } else { "disable" };
        let script = include_str!("startup.ps1")
            .replace("@USER@", sid)
            .replace("@PATH@", name)
            .replace("@ACTION@", action);
        // Fixed task with least privilege, approved through the OS. No passwords.
        crate::platform::admin_task(&script)
    }
}
