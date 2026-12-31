//! The two Mac tools travel inside the signed desktop executable. Only the
//! desktop updater goes online. Switch both names together, never kill a session.
use crate::relay;
use anyhow::{Result, ensure};
use flate2::read::GzDecoder;
use std::{
    fs,
    io::{self, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink},
    path::Path,
    process::Command,
};

const TOOLS: [(&str, &[u8]); 2] = [
    (
        "open-hardware",
        include_bytes!(concat!(env!("OHP_MCP_DIR"), "/open-hardware.gz")),
    ),
    (
        "open-hardware-local",
        include_bytes!(concat!(env!("OHP_MCP_DIR"), "/open-hardware-local.gz")),
    ),
];

fn managed(name: &str) -> bool {
    name.strip_prefix(".mcp-").is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    })
}

fn matches(path: &Path, expected: &[u8]) -> bool {
    path.symlink_metadata().is_ok_and(|m| {
        m.is_file() && m.len() == expected.len() as u64 && m.permissions().mode() & 0o777 == 0o700
    }) && fs::read(path).is_ok_and(|data| data == expected)
}

fn cleanup(dir: &Path) {
    if dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        for (name, _) in TOOLS {
            let _ = fs::remove_file(dir.join(name));
        }
        let _ = fs::remove_dir(dir);
    }
}

pub fn activate(root: &Path) -> Result<()> {
    install(root, &TOOLS)
}

fn install(root: &Path, tools: &[(&str, &[u8]); 2]) -> Result<()> {
    let bin = root.join("bin");
    let old = match fs::read_link(&bin) {
        Ok(target) => {
            ensure!(target.to_str().is_some_and(managed), "unmanaged bin link");
            Some(root.join(target))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let mut files = Vec::new();
    for &(name, data) in tools {
        let mut bytes = Vec::new();
        GzDecoder::new(data).read_to_end(&mut bytes)?;
        files.push((name, bytes));
    }
    if let Some(dir) = &old
        && dir.symlink_metadata().is_ok_and(|m| m.is_dir())
        && files
            .iter()
            .all(|(name, bytes)| matches(&dir.join(name), bytes))
    {
        return Ok(());
    }

    let name = format!(".mcp-{}", relay::token());
    let stage = root.join(&name);
    let link = root.join(format!(".bin-{}", relay::token()));
    fs::create_dir(&stage)?;
    let prepare = || -> Result<()> {
        for (name, bytes) in &files {
            let path = stage.join(name);
            {
                let mut f = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o700)
                    .open(&path)?;
                f.write_all(bytes)?;
                f.sync_all()?;
            }
            let result = Command::new(&path).arg("--version").output()?;
            ensure!(
                result.status.success()
                    && String::from_utf8(result.stdout)?.trim()
                        == format!("open-hardware-protocol {}", ohp_discovery::VERSION),
                "wrong gateway version"
            );
        }
        let check = Command::new(stage.join("open-hardware"))
            .arg("--check")
            .output()?;
        ensure!(check.status.success(), "gateway check failed");
        symlink(&name, &link)?;
        fs::rename(&link, &bin)?;
        Ok(())
    };
    if let Err(e) = prepare() {
        let _ = fs::remove_file(&link);
        cleanup(&stage);
        return Err(e);
    }
    if let Some(dir) = old {
        cleanup(&dir);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_is_atomic_and_offline_repair_does_not_touch_registration() {
        let root = std::env::temp_dir().join(relay::token());
        fs::create_dir(&root).unwrap();
        let file = root.join("device.json");
        fs::write(&file, "untouched").unwrap();
        let bin = root.join("bin");
        let gateway = bin.join(TOOLS[0].0);
        let helper = bin.join(TOOLS[1].0);
        activate(&root).unwrap();
        let first = fs::read_link(&bin).unwrap();
        activate(&root).unwrap();
        assert_eq!(first, fs::read_link(&bin).unwrap());
        let mut bad = TOOLS;
        bad[1].1 = b"broken gzip stream";
        assert!(install(&root, &bad).is_err());
        assert_eq!(first, fs::read_link(&bin).unwrap());
        fs::write(&helper, b"damaged").unwrap();
        activate(&root).unwrap();
        assert_ne!(first, fs::read_link(&bin).unwrap());
        assert!(
            Command::new(&gateway)
                .arg("--check")
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(
            Command::new(&helper)
                .arg("--version")
                .output()
                .unwrap()
                .status
                .success()
        );
        assert_eq!(fs::read_to_string(file).unwrap(), "untouched");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn unrelated_directory_and_foreign_link_stay_put() {
        let root = std::env::temp_dir().join(relay::token());
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        assert!(activate(&root).is_err());
        fs::remove_dir(&bin).unwrap();
        symlink("../elsewhere", &bin).unwrap();
        assert!(activate(&root).is_err());
        assert_eq!(fs::read_link(bin).unwrap(), Path::new("../elsewhere"));
        fs::remove_dir_all(&root).unwrap();
    }
}
