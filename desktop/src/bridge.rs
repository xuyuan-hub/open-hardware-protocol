//! An outbound connection grants access to one locally selected OHP target.
//! The platform never supplies a configuration, a program, or an OS device name.
use crate::{host, relay};
use anyhow::{Context, Result, ensure};
use ohp_discovery::Device;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub const PROTOCOL: &str = "open-hardware-protocol/2.0";

pub fn executable(root: &Path) -> PathBuf {
    #[cfg(windows)]
    return root
        .join("bin")
        .join(format!("open-hardware-{}.exe", ohp_discovery::VERSION));
    #[cfg(not(windows))]
    root.join("bin/open-hardware")
}
pub fn paper(v: &Value) -> Result<Value> {
    let size = |k: &str| {
        v[k].as_f64()
            .or_else(|| v[k].as_str()?.parse::<f64>().ok())
            .filter(|n| *n > 0. && *n <= 500.)
            .context("paper")
    };
    Ok(json!({"width_mm":size("width_mm")?,"feed_mm":size("feed_mm")?}))
}
fn device_config(auth: &Value, dev: &Device, access: &Value) -> Result<Option<(Value, String)>> {
    if dev.kind == "label_printer" {
        let mut cfg = json!({"driver":"pdf_printer","permit":["print"],"queue_env":"OHP_LOCAL_DEVICE","paper":paper(&auth["paper"])?});
        if let Some(id) = dev.hardware_id() {
            cfg["hardware_id"] = id.into();
        }
        return Ok(Some((cfg, dev.queue.clone())));
    }
    if access["agent"] != auth["agent"] || access["uid"] != auth["uid"] {
        return Ok(None);
    }
    if let Some(driver) = access.get("driver_config") {
        // Explicitly installed by the owner, never accepted by either HTTP API.
        ensure!(driver.is_object());
        return Ok(Some((
            driver.clone(),
            dev.usb_port.clone().unwrap_or_default(),
        )));
    }
    if dev.kind == "camera" && access["mode"] == "camera" {
        let source = access["source"].as_str().context("camera")?;
        let backend = if cfg!(windows) {
            "dshow"
        } else if cfg!(target_os = "macos") {
            "avfoundation"
        } else {
            "v4l2"
        };
        return Ok(Some((
            json!({"driver":"uvc","camera_env":"OHP_LOCAL_DEVICE","backend":backend,
            "permit":["capture","scan"],"presets":{"standard":{"width_px":1280,"height_px":720}},"scan_preset":"standard"}),
            source.into(),
        )));
    }
    if dev.kind != "serial" {
        return Ok(None);
    }
    let Some(port) = &dev.usb_port else {
        return Ok(None);
    };
    let cfg = match access["mode"].as_str() {
        Some(mode @ ("continuous" | "answer")) => {
            json!({"driver":"serial_scale","permit":["read"],"port_env":"OHP_LOCAL_DEVICE","baudrate":9600,"mode":mode,"timeout_ms":2500,"stable_samples":2})
        }
        Some("scanner") => {
            json!({"driver":"serial_scanner","permit":["scan"],"port_env":"OHP_LOCAL_DEVICE","baudrate":9600,"timeout_ms":10000})
        }
        _ => return Ok(None),
    };
    Ok(Some((cfg, port.clone())))
}

pub fn uncertain(call: &Value) -> Value {
    json!({"protocol":PROTOCOL,"id":call["id"],"error":{"code":"OUTCOME_UNKNOWN","recovery":"check_job"}})
}

pub struct Link {
    file: PathBuf,
    config: Value,
    binding: String,
    capabilities: Value,
}
impl Link {
    pub fn new(file: &Path) -> Self {
        Self {
            file: file.to_owned(),
            config: Value::Null,
            binding: String::new(),
            capabilities: json!([]),
        }
    }
    fn invoke(&self, flag: &str, input: &[u8]) -> Result<Value> {
        #[cfg(test)]
        let path = executable(self.file.parent().unwrap());
        #[cfg(not(test))]
        let path = executable(&relay::directory()?);
        let mut cmd = host::command(path);
        cmd.arg("--config")
            .arg(self.file.with_extension("station"))
            .args(["--enable-control", flag])
            .env("OHP_LOCAL_DEVICE", &self.binding);
        let raw = host::run(&mut cmd, input)?;
        Ok(serde_json::from_slice(&raw)?)
    }
    pub fn offer(
        &mut self,
        auth: &Value,
        device: Option<&Device>,
        observed: Value,
    ) -> Result<Value> {
        let target = if let Some(n) = auth["number"].as_u64() {
            format!("label-{n}")
        } else {
            format!("device-{}", auth["peripheral"].as_u64().context("number")?)
        };
        let mut offer = json!({"protocol":PROTOCOL,"target_id":target,"revision":1,"capabilities":[],"observed":observed});
        let Some(dev) = device.filter(|d| d.ready) else {
            return Ok(offer);
        };
        let access = match fs::read(self.file.with_extension("access")) {
            Ok(s) => serde_json::from_slice(&s)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Null,
            Err(e) => return Err(e.into()),
        };
        let Some((mut spec, binding)) = device_config(auth, dev, &access)? else {
            return Ok(offer);
        };
        let rev = access["revision"]
            .as_u64()
            .filter(|_| access["agent"] == auth["agent"])
            .unwrap_or(1);
        spec["title"] = json!(target);
        spec["target_id"] = json!(target);
        spec["station_id"] = auth["agent"].clone();
        spec["manufacturer"] = Value::Null;
        spec["model"] = Value::Null;
        spec["location"] = json!({"label":"USB"});
        spec["revision"] = rev.into();
        let cfg = json!({"protocol":PROTOCOL,"devices":[spec]});
        if self.config != cfg || self.binding != binding {
            self.binding = binding;
            self.config = Value::Null;
            relay::write(&self.file.with_extension("station"), &cfg)?;
            let catalog = self.invoke("--catalog", &[])?;
            ensure!(catalog["protocol"] == PROTOCOL);
            let bindings = catalog["targets"][&target]["bindings"]
                .as_array()
                .context("bindings")?;
            self.capabilities = Value::Array(
                bindings
                    .iter()
                    .map(|b| json!({"name":b["name"],"version":b["version"]}))
                    .collect(),
            );
            self.config = cfg;
        }
        offer["revision"] = rev.into();
        offer["capabilities"] = self.capabilities.clone();
        Ok(offer)
    }
    pub fn execute(&self, call: &Value) -> Result<Value> {
        let target = &self.config["devices"][0]["target_id"];
        ensure!(target.is_string() && call["protocol"] == PROTOCOL);
        let args = &call["arguments"];
        let name = call["name"].as_str().context("name")?;
        ensure!(
            matches!(
                name,
                "discover_devices" | "get_device_job" | "cancel_device_job"
            ) || (args["target_id"] == *target
                && (matches!(name, "describe_device" | "read_device_status")
                    || self
                        .capabilities
                        .as_array()
                        .is_some_and(|caps| caps.iter().any(|c| c["name"] == name))))
        );
        // A local permission change during the long poll takes effect before execution.
        let access = fs::read(self.file.with_extension("access"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        let spec = &self.config["devices"][0];
        ensure!(
            access
                .as_ref()
                .and_then(|a| a["revision"].as_u64())
                .unwrap_or(1)
                == spec["revision"].as_u64().unwrap()
        );
        let reply = self.invoke("--call", &serde_json::to_vec(call)?)?;
        ensure!(reply["protocol"] == PROTOCOL && reply["id"] == call["id"]);
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (Device, Value) {
        let mut d = Device::new("port:COM2".into(), "serial", "USB", "", true);
        d.usb_port = Some("COM2".into());
        let auth = json!({"kind":"serial","peripheral":5,"uid":relay::selector(&d),"agent":"relay-012301230123012301230123"});
        (d, auth)
    }
    #[test]
    fn access_is_local_and_specific_to_the_grant() {
        let (d, a) = fixture();
        assert!(device_config(&a, &d, &Value::Null).unwrap().is_none());
        let mut grant = json!({"uid":a["uid"],"agent":a["agent"],"mode":"answer"});
        assert_eq!(
            device_config(&a, &d, &grant).unwrap().unwrap().0["driver"],
            "serial_scale"
        );
        grant["agent"] = "wrong".into();
        assert!(device_config(&a, &d, &grant).unwrap().is_none());
    }
    #[cfg(all(unix, feature = "bundled-mcp"))]
    #[test]
    fn independent_platform_uses_bundled_gateway_without_real_hardware() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let root = std::env::temp_dir().join(relay::token());
        fs::create_dir(&root).unwrap();
        crate::gateway::activate(&root).unwrap();
        let (d, a) = fixture();
        let path = root.join("test");
        let mut link = Link::new(&path);
        let grant = json!({"uid":a["uid"],"agent":a["agent"],"mode":"continuous","revision":2});
        relay::write(&path.with_extension("access"), &grant).unwrap();
        let offer = link.offer(&a, Some(&d), json!(true)).unwrap();
        assert_eq!(offer["capabilities"][0]["name"], "weight_read_v2");
        assert!(!offer.to_string().contains("COM2"));
        let deadline = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
            + 20000;
        let mut msg = json!({"protocol":PROTOCOL,"id":"e9c60230-9a0d-42b8-91bd-20b43882b12e","deadline_ms":deadline,"name":"describe_device","arguments":{"target_id":"device-5"}});
        assert_eq!(
            link.execute(&msg).unwrap()["result"]["bindings"][0]["name"],
            "weight_read_v2"
        );
        msg["name"] = "weight_read_v2".into();
        msg["arguments"] =
            json!({"target_id":"device-5","revision":1,"params":{"max_age_ms":1000}});
        assert_eq!(
            link.execute(&msg).unwrap()["error"]["code"],
            "REVISION_CHANGED"
        );
        msg["arguments"]["target_id"] = "device-9".into();
        assert!(link.execute(&msg).is_err());
        assert_eq!(
            link.offer(&a, None, Value::Null).unwrap()["capabilities"],
            json!([])
        );
        fs::remove_dir_all(root).unwrap();
    }
}
