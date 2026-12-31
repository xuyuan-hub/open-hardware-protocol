//! The distribution may ship a default. A web page cannot alter the selected server.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Distribution {
    pub name: Option<String>,
    pub windows_data: Option<String>,
    pub unix_data: Option<String>,
    pub platform: Option<Endpoint>,
    aliases: Vec<String>,
    pub compat_header: Option<String>,
    legacy_registration: bool,
    pub updates: Option<String>,
}
pub static DISTRIBUTION: LazyLock<Distribution> = LazyLock::new(|| {
    let d: Distribution =
        serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/distribution.json")))
            .expect("distribution");
    if let Some(p) = &d.platform {
        p.validate().expect("default platform")
    }
    for origin in &d.aliases {
        assert!(check_origin(origin).is_ok())
    }
    d
});

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub page: String,
    pub api: String,
}

fn check_origin(origin: &str) -> Result<()> {
    let address = origin.strip_prefix("https://").context("HTTPS required")?;
    ensure!(address.len() <= 260 && address.is_ascii());
    if address.starts_with('[') {
        let (ip, rest) = address.split_once(']').context("IPv6")?;
        let addr = ip[1..].parse::<std::net::Ipv6Addr>()?;
        ensure!(ip == format!("[{addr}"));
        if !rest.is_empty() {
            port(rest.strip_prefix(':').context("port")?)?
        }
    } else {
        let domain = if let Some((host, p)) = address.split_once(':') {
            port(p)?;
            host
        } else {
            address
        };
        ensure!(domain.len() <= 253);
        for label in domain.split('.') {
            ensure!(
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            );
        }
        if domain
            .rsplit('.')
            .next()
            .unwrap()
            .bytes()
            .all(|b| b.is_ascii_digit())
        {
            domain.parse::<std::net::Ipv4Addr>()?;
        }
    }
    Ok(())
}
fn port(s: &str) -> Result<()> {
    let n = s.parse::<u16>()?;
    ensure!(n != 0 && n != 443 && n.to_string() == s);
    Ok(())
}
impl Endpoint {
    pub fn origin(&self) -> &str {
        let end = self
            .page
            .match_indices('/')
            .nth(2)
            .map(|(i, _)| i)
            .unwrap_or(self.page.len());
        &self.page[..end]
    }
    pub fn validate(&self) -> Result<()> {
        check_origin(self.origin())?;
        ensure!(
            self.page.len() <= 1024
                && self
                    .page
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b":/_.-?=&~[]".contains(&b))
        );
        ensure!(
            self.api.len() <= 256
                && self.api.starts_with('/')
                && self.api[1..]
                    .split('/')
                    .all(|s| !matches!(s, "" | "." | "..")
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b)))
        );
        Ok(())
    }
    fn same_service(&self, other: &Self) -> bool {
        self.origin() == other.origin() && self.api == other.api
    }
    fn packaged(&self) -> bool {
        DISTRIBUTION
            .platform
            .as_ref()
            .is_some_and(|p| self.same_service(p))
    }
    pub fn origins(&self) -> Vec<&str> {
        let mut list = vec![self.origin()];
        if self.packaged() {
            list.extend(DISTRIBUTION.aliases.iter().map(String::as_str));
        }
        list
    }
    pub fn directory(&self, root: &Path) -> PathBuf {
        if self.packaged() && DISTRIBUTION.legacy_registration {
            return root.to_owned();
        }
        let id = Sha256::digest(format!("{}{}", self.origin(), self.api));
        root.join("platforms").join(format!("{id:x}"))
    }
    pub fn url(&self, route: &str) -> String {
        format!("{}{}/{route}", self.origin(), self.api)
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Connections {
    pub active: Option<Endpoint>,
    pub saved: Vec<Endpoint>,
}
impl Default for Connections {
    fn default() -> Self {
        let active = DISTRIBUTION.platform.clone();
        Self {
            saved: active.iter().cloned().collect(),
            active,
        }
    }
}
impl Connections {
    pub fn load(root: &Path) -> Result<Self> {
        let raw = match fs::read(root.join("platforms.conf")) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            other => other?,
        };
        let state: Self = serde_json::from_slice(&raw)?;
        for endpoint in state.saved.iter().chain(&state.active) {
            endpoint.validate()?
        }
        Ok(state)
    }
    pub fn select(root: &Path, endpoint: Option<Endpoint>) -> Result<Self> {
        let mut cfg = Self::load(root)?;
        if let Some(next) = &endpoint {
            next.validate()?;
            if let Some(item) = cfg.saved.iter_mut().find(|p| p.same_service(next)) {
                *item = next.clone();
            } else {
                ensure!(cfg.saved.len() < 64);
                cfg.saved.push(next.clone())
            }
        }
        cfg.active = endpoint;
        crate::relay::write(&root.join("platforms.conf"), &serde_json::to_value(&cfg)?)?;
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    pub fn endpoint(host: &str) -> Endpoint {
        Endpoint {
            page: host.into(),
            api: "/api/ohp/v2".into(),
        }
    }
    #[test]
    fn endpoint_is_one_https_origin_and_a_path() {
        for url in [
            "https://bench.local",
            "https://192.168.1.21:8443/devices",
            "https://[::1]:4443",
            "https://lab.example/hardware?detect=1",
        ] {
            let p = endpoint(url);
            p.validate().unwrap();
            assert!(p.url("poll").ends_with("/api/ohp/v2/poll"));
        }
        for url in [
            "http://lab.local",
            "https://user@lab",
            "https://:777",
            "https://a:b",
            "https://one%2Etwo",
            "https://a#b",
            "https://bad\\\\x",
            "https://x:70000",
            "https://x:0",
            "https://x:443",
            "https://x\r\nX: 1",
            "https://[::1]/<script>",
        ] {
            assert!(endpoint(url).validate().is_err(), "{url}");
        }
        for bad in [
            "//server",
            "/x/../y",
            "/p?next=foo",
            "/{}",
            "/x/%2e%2e",
            "/v2/",
            "/",
        ] {
            let mut p = endpoint("https://example.org");
            p.api = bad.into();
            assert!(p.validate().is_err(), "{bad}");
        }
    }
    #[test]
    fn switching_preserves_private_registration_and_pending_receipt() {
        let root = std::env::temp_dir().join(crate::relay::token());
        let a = endpoint("https://a.example/devices");
        let b = endpoint("https://b.example/devices");
        let old = a.directory(&root);
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("device.json"), b"secret-a").unwrap();
        fs::write(old.join("device.receipt"), b"pending-a").unwrap();
        for p in [Some(a.clone()), Some(b.clone()), None, Some(a.clone())] {
            Connections::select(&root, p.clone()).unwrap();
            assert_eq!(Connections::load(&root).unwrap().active, p);
        }
        let mut renamed = a.clone();
        renamed.page.push_str("/new");
        let count = Connections::load(&root).unwrap().saved.len();
        let saved = Connections::select(&root, Some(renamed.clone()))
            .unwrap()
            .saved;
        assert_eq!(count, saved.len());
        assert_eq!(a.directory(&root), renamed.directory(&root));
        assert!(!b.directory(&root).exists());
        assert_eq!(fs::read(old.join("device.receipt")).unwrap(), b"pending-a");
        assert_eq!(fs::read(old.join("device.json")).unwrap(), b"secret-a");
        assert_eq!(b.origins(), ["https://b.example"]);
        let mut same_host = b.clone();
        same_host.api = "/other/api".into();
        assert_ne!(b.directory(&root), same_host.directory(&root));
        fs::write(root.join("platforms.conf"), b"invalid").unwrap();
        assert!(Connections::load(&root).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
