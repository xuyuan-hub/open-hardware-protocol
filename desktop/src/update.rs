//! The installer stays in place. Cache only signed, platform-specific releases in
//! the user's private directory. The installed launcher also works offline.
use crate::{
    HOST, Local,
    connection::{Connections, DISTRIBUTION, Endpoint},
    host, relay,
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use semver::Version;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

const KEY: &str = include_str!("../update-key.b64");
const RESTART: i32 = 42;
const MANIFEST_LIMIT: usize = 8192;
const BINARY_LIMIT: usize = 16 * 1024 * 1024;
const EXE: &str = if cfg!(windows) {
    concat!(env!("CARGO_PKG_NAME"), ".exe")
} else {
    env!("CARGO_PKG_NAME")
};
const TARGET: &str = if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
    "windows-x64"
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    "linux-x64"
} else if cfg!(all(
    target_os = "macos",
    any(target_arch = "aarch64", target_arch = "x86_64")
)) {
    "macos"
} else {
    ""
};

fn stable(s: &str) -> Result<Version> {
    let v = Version::parse(s)?;
    ensure!(v.pre.is_empty() && v.build.is_empty() && v.to_string() == s);
    Ok(v)
}

struct Release {
    version: Version,
    ohp: Version,
    digest: String,
}

impl Release {
    fn signed(raw: &[u8], key: &str) -> Result<Self> {
        ensure!(raw.len() <= MANIFEST_LIMIT);
        let envelope: Value = serde_json::from_slice(raw)?;
        let decode = |name: &str| STANDARD.decode(envelope[name].as_str().unwrap_or(""));
        let payload = decode("signed")?;
        let public = STANDARD.decode(key.trim())?;
        let verifier = VerifyingKey::from_bytes(public.as_slice().try_into()?)?;
        verifier.verify_strict(&payload, &Signature::from_slice(&decode("signature")?)?)?;
        let data: Value = serde_json::from_slice(&payload)?;
        ensure!(data["product"] == env!("CARGO_PKG_NAME"));
        let digest = data["files"][TARGET].as_str().context("platform")?;
        ensure!(digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()));
        Ok(Self {
            version: stable(data["version"].as_str().context("version")?)?,
            ohp: stable(data["ohp"].as_str().context("OHP version")?)?,
            digest: digest.to_owned(),
        })
    }
    fn verify(&self, bytes: &[u8]) -> Result<()> {
        ensure!(!bytes.is_empty() && bytes.len() <= BINARY_LIMIT);
        ensure!(format!("{:x}", Sha256::digest(bytes)) == self.digest);
        Ok(())
    }
}

fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let info = path.symlink_metadata()?;
    ensure!(info.is_file() && info.len() <= limit as u64);
    Ok(fs::read(path)?)
}

fn cached(dir: &Path, key: &str) -> Result<Release> {
    ensure!(dir.symlink_metadata()?.is_dir() && !dir.join("failed").exists());
    let release = Release::signed(&read(&dir.join("release.json"), MANIFEST_LIMIT)?, key)?;
    ensure!(dir.file_name().and_then(|s| s.to_str()) == Some(release.version.to_string().as_str()));
    release.verify(&read(&dir.join(EXE), BINARY_LIMIT)?)?;
    Ok(release)
}

fn fetch(file: &str, limit: usize) -> Result<Vec<u8>> {
    // Fixed HTTPS origin, no redirects, per-user curl configuration or credentials.
    let url = DISTRIBUTION.updates.as_deref().context("no update feed")?;
    let mut command = host::command(host::CURL);
    let mut child = command
        .args([
            "-q",
            "-fsS",
            "--connect-timeout",
            "6",
            "--max-time",
            "60",
            "--proto",
            "=https",
            "--max-filesize",
            &limit.to_string(),
            "-H",
            "Cache-Control: no-cache",
            &format!("{url}/{file}"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut data = vec![];
    let result = child
        .stdout
        .take()
        .unwrap()
        .take(limit as u64 + 1)
        .read_to_end(&mut data);
    ensure!(child.wait()?.success() && result? <= limit);
    Ok(data)
}

fn check(
    root: &Path,
    running: &Version,
    key: &str,
    download: impl Fn(&str, usize) -> Result<Vec<u8>>,
) -> Result<bool> {
    let manifest = download("stable.json", MANIFEST_LIMIT)?;
    let next = Release::signed(&manifest, key)?;
    if next.version <= *running {
        return Ok(false);
    }
    let dir = root.join(next.version.to_string());
    if dir.exists() {
        if dir.join("failed").exists() {
            return Ok(false);
        }
        if cached(&dir, key).is_ok() {
            return Ok(true);
        }
        // Power loss or damaged cache. Only remove the two files owned by this updater.
        ensure!(dir.symlink_metadata()?.is_dir());
        for file in [EXE, "release.json"] {
            if dir.join(file).exists() {
                fs::remove_file(dir.join(file))?;
            }
        }
        fs::remove_dir(&dir)?;
    }
    let path = format!("{}-{}-{TARGET}.bin", env!("CARGO_PKG_NAME"), next.version);
    let binary = download(&path, BINARY_LIMIT)?;
    next.verify(&binary)?;
    let tmp = root.join(format!(".stage-{}", relay::token()));
    fs::create_dir(&tmp)?;
    let staged = || -> Result<()> {
        for (name, bytes) in [(EXE, binary), ("release.json", manifest)] {
            let mut f = fs::File::create_new(tmp.join(name))?;
            f.write_all(&bytes)?;
            #[cfg(unix)]
            if name == EXE {
                use std::os::unix::fs::PermissionsExt;
                f.set_permissions(fs::Permissions::from_mode(0o700))?;
            }
            f.sync_all()?;
        }
        fs::rename(&tmp, &dir)?;
        Ok(())
    };
    if let Err(err) = staged() {
        let _ = fs::remove_dir_all(tmp);
        return Err(err);
    }
    Ok(true)
}

fn installed(root: &Path, base: &Version, key: &str) -> Vec<Release> {
    let mut entries = Vec::new();
    if let Ok(dirs) = fs::read_dir(root) {
        for d in dirs.flatten() {
            if let Ok(v) = stable(&d.file_name().to_string_lossy())
                && v > *base
                && let Ok(r) = cached(&d.path(), key)
            {
                entries.push(r);
            }
        }
    }
    entries.sort_by(|a, b| b.version.cmp(&a.version));
    entries
}

fn base() -> Version {
    stable(env!("CARGO_PKG_VERSION")).unwrap()
}

pub fn version(root: &Path) -> String {
    let (client, ohp) = installed(root, &base(), KEY)
        .into_iter()
        .next()
        .map(|r| (r.version.to_string(), r.ohp.to_string()))
        .unwrap_or_else(|| {
            (
                env!("CARGO_PKG_VERSION").into(),
                ohp_discovery::VERSION.into(),
            )
        });
    format!(
        "{} {client} · OHP {ohp}",
        DISTRIBUTION.name.as_deref().unwrap_or("OHP Desktop")
    )
}

// Test binding and the actual version before allowing a replacement to open
// credentials or claim work. No unready process can interrupt an active job.
fn start(path: &Path, version: &Version) -> Result<Child> {
    let mut child = Command::new(path)
        .arg("--worker")
        .arg(version.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut output = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut b = [0];
        let _ = tx.send(output.read_exact(&mut b).is_ok() && b == [b'R']);
    });
    if rx.recv_timeout(Duration::from_secs(12)) != Ok(true)
        || child.stdin.as_mut().unwrap().write_all(b"G").is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        bail!("client did not start");
    }
    Ok(child)
}

fn prune(root: &Path, releases: &[Release]) {
    // Keep the last working release and the original installer for fallback.
    for r in releases.iter().skip(2) {
        let old = root.join(r.version.to_string());
        let _ = fs::remove_file(old.join(EXE));
        let _ = fs::remove_file(old.join("release.json"));
        let _ = fs::remove_dir(old);
    }
}

pub fn launch(root: &Path, mut show: bool) -> Result<()> {
    fs::create_dir_all(root)?;
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("instance.lock"))?;
    if lock.try_lock().is_err() || TcpListener::bind(HOST).is_err() {
        if show {
            return crate::settings::open(root.parent().context("application directory")?);
        }
        return Ok(());
    }
    'launch: loop {
        let releases = installed(root, &base(), KEY);
        for candidate in releases.iter().map(Some).chain([None]) {
            let (path, version) = match candidate {
                Some(r) => (
                    root.join(r.version.to_string()).join(EXE),
                    r.version.clone(),
                ),
                None => (env::current_exe()?, base()),
            };
            match start(&path, &version) {
                Ok(mut child) => {
                    if show {
                        // The settings process belongs to the interactive user. Boot
                        // workers never open a browser, even when the service restarts.
                        let _ = Command::new(&path).arg("--settings").spawn();
                        show = false;
                    }
                    prune(root, &releases);
                    // Keep the parent pipe open while waiting. The worker stops on EOF.
                    let _parent = child.stdin.take();
                    let status = child.wait()?;
                    if status.code() == Some(RESTART) {
                        continue 'launch;
                    }
                    if status.success() || status.code().is_none() {
                        return Ok(());
                    }
                }
                Err(e) if candidate.is_none() => return Err(e),
                Err(_) => (),
            }
            ensure!(candidate.is_some(), "installed client exited");
            fs::write(root.join(version.to_string()).join("failed"), b"")?;
        }
        bail!("no working release");
    }
}

pub fn ready(expected: &str, _root: &Path) -> Result<()> {
    ensure!(expected == env!("CARGO_PKG_VERSION"));
    #[cfg(all(unix, feature = "bundled-mcp"))]
    crate::gateway::activate(_root)?;
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(b"R")?;
    stdout.flush()?;
    let mut go = [0];
    std::io::stdin().read_exact(&mut go)?;
    ensure!(go == [b'G']);
    thread::spawn(|| {
        let _ = std::io::stdin().read(&mut [0]);
        // The launcher was stopped. Finish any outstanding print before exiting.
        let _guard = relay::ACTIVITY.write().unwrap();
        std::process::exit(0);
    });
    Ok(())
}

fn idle(local: &Local, directory: &Path) -> Result<bool> {
    if local
        .selected
        .values()
        .any(|(_, t)| t.elapsed() < Duration::from_secs(300))
        || !switch_safe(local)
    {
        return Ok(false);
    }
    for entry in fs::read_dir(directory)? {
        if entry?
            .path()
            .extension()
            .is_some_and(|ext| ext == "receipt")
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn when_idle(directory: &Path, local: &Mutex<Local>, switch: impl FnOnce()) {
    if let Ok(_guard) = relay::ACTIVITY.try_write()
        && let Ok(state) = local.try_lock()
        && idle(&state, directory).unwrap_or(false)
    {
        switch();
    }
}

fn switch_safe(local: &Local) -> bool {
    local.workers.values().all(|state| {
        matches!(
            *state.lock().unwrap(),
            relay::State::Connected | relay::State::Ended
        )
    })
}

pub fn monitor(
    home: PathBuf,
    directory: PathBuf,
    server: Option<Endpoint>,
    local: Arc<Mutex<Local>>,
) {
    let root = home.join("updates");
    let settings = local.clone();
    let connected = server.is_some();
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(1));
            if Connections::load(&home).ok().and_then(|c| c.active) != server {
                // Pause the old server before the new one starts. Never switch
                // in the middle of polling, printing, saving or confirming a job.
                // A saved receipt stays in its own platform directory until return.
                let state = settings.lock().unwrap();
                if switch_safe(&state) {
                    let _guard = relay::ACTIVITY.write().unwrap();
                    std::process::exit(RESTART)
                }
            }
        }
    });
    if !connected || DISTRIBUTION.updates.is_none() {
        return;
    }
    thread::spawn(move || {
        loop {
            match check(&root, &base(), KEY, fetch) {
                Ok(true) => break,
                Ok(false) => thread::sleep(Duration::from_secs(6 * 3600)),
                Err(_) => thread::sleep(Duration::from_secs(30 * 60)),
            }
        }
        loop {
            when_idle(&directory, &local, || std::process::exit(RESTART));
            thread::sleep(Duration::from_secs(2));
        }
    });
}

#[cfg(test)]
mod tests;
