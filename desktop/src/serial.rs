//! The platform can open a chooser. Only the local, unframed page can submit it.
use crate::{Local, State, relay, settings};
use anyhow::{Context, Result, ensure};
use ohp_discovery::Inventory;
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};

pub fn valid_mode(mode: &str) -> bool {
    matches!(mode, "status" | "continuous" | "answer" | "scanner")
}

// One pending user choice, bound to the exact port, selection and grant revision.
// Do not expose the challenge, agent or permission file through the opener.
pub struct Prompt {
    challenge: String,
    snapshot: Value,
}

impl Local {
    pub fn serial_access(&mut self, path: &str, inventory: Inventory) -> Result<Value> {
        let server = self.server.as_ref().context("no platform")?;
        self.serial_at(path, inventory, &server.directory(&relay::directory()?))
    }

    fn serial_at(&mut self, path: &str, inventory: Inventory, dir: &Path) -> Result<Value> {
        let (token, choice) = path
            .split_once('/')
            .map_or((path, None), |(t, c)| (t, Some(c)));
        let (id, when) = self.selected.get(token).context("selection")?.clone();
        ensure!(when.elapsed() < Duration::from_secs(300));
        let dev = inventory
            .devices
            .into_iter()
            .find(|d| {
                d.kind == "serial" && d.ready && relay::selector(d).as_deref() == Some(id.as_str())
            })
            .context("disconnected")?;
        let port = dev
            .usb_port
            .as_deref()
            .filter(|s| !s.is_empty())
            .context("port")?;
        let mut current = Value::Null;
        let mut auth = Value::Null;
        match self.state(&id) {
            State::Pending(ticket, t)
                if choice.is_none() && t.elapsed() < Duration::from_secs(600) =>
            {
                return Ok(json!({"ticket":ticket}));
            }
            State::Pending(_, _) => anyhow::bail!("pending"),
            State::Connected => {
                auth = serde_json::from_slice(&fs::read(relay::registration(dir, &id))?)?;
                ensure!(
                    auth["kind"] == "serial"
                        && auth["uid"] == id
                        && auth["peripheral"].as_u64().is_some_and(|n| n > 0)
                );
                let agent = auth["agent"]
                    .as_str()
                    .filter(|a| relay::valid_agent(a))
                    .context("agent")?;
                match fs::read(dir.join(agent).with_extension("access")) {
                    Ok(bytes) => {
                        current = serde_json::from_slice(&bytes)?;
                        ensure!(
                            current["agent"] == agent
                                && current["uid"] == id
                                && current.get("driver_config").is_none()
                        );
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e.into()),
                }
            }
            State::Unknown | State::Ended => (),
        }
        let snapshot = json!([token, port, dev.model, auth["agent"], current]);
        let Some(choice) = choice else {
            let challenge = relay::token();
            let result = json!({"model":dev.model,"serialPort":port,"connected":!auth.is_null(),
                "mode":current["mode"].as_str().unwrap_or("status"),"challenge":challenge});
            self.serial_prompt = Some(Prompt {
                challenge,
                snapshot,
            });
            return Ok(result);
        };
        let (challenge, mode) = choice.split_once('/').context("mode")?;
        let prompt = self.serial_prompt.take().context("prompt")?;
        ensure!(challenge == prompt.challenge && snapshot == prompt.snapshot && valid_mode(mode));
        let mut result = if auth.is_null() {
            self.connect(id, &dev, None, Some(mode))?
        } else {
            settings::save_permission(dir, &auth, &json!({"mode":mode}), &current)?;
            json!({"updated":true})
        };
        result["serialMode"] = json!(mode);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ohp_discovery::Device;
    use std::time::Instant;

    const AGENT: &str = "relay-012301230123012301230123";
    fn serial(port: &str) -> Inventory {
        let mut d = Device::new(format!("port:{port}"), "serial", "USB adapter", "", true);
        d.usb_port = Some(port.into());
        Inventory::new(vec![d])
    }
    #[test]
    fn serial_choice_requires_approval_and_round_trips_without_repairing() {
        let dir = std::env::temp_dir().join(relay::token());
        fs::create_dir(&dir).unwrap();
        let mut local = Local::default();
        let listing = local.listing(false, Ok(serial("COM4")));
        let entry = &listing["localSerial"][0];
        assert_eq!(entry["serialAccess"], true);
        let token = entry["token"].as_str().unwrap();
        let uid = local.selected[token].0.clone();
        let file = relay::registration(&dir, &uid);
        let grant = dir.join(AGENT).with_extension("access");
        let first = local.serial_at(token, serial("COM4"), &dir).unwrap();
        assert_eq!(first["connected"], false);
        let choose =
            |v: &Value, mode: &str| format!("{token}/{}/{mode}", v["challenge"].as_str().unwrap());
        assert!(
            local
                .serial_at(&choose(&first, "continuous"), serial("COM5"), &dir)
                .is_err()
        );
        assert!(
            local
                .serial_at(&choose(&first, "camera"), serial("COM4"), &dir)
                .is_err()
        );
        let mut auth =
            json!({"agent":AGENT,"uid":uid,"kind":"serial","initial_access":{"mode":"answer"}});
        assert!(relay::persist_approved(&dir, &file, &mut auth).is_err());
        assert!(!file.exists() && !grant.exists());
        auth["peripheral"] = json!(12);
        relay::persist_approved(&dir, &file, &mut auth).unwrap();
        let saved = fs::read(&file).unwrap();
        assert!(auth.get("initial_access").is_none());
        let status = relay::Status::default();
        *status.lock().unwrap() = State::Connected;
        local.workers.insert(uid.clone(), status);
        let view = local.serial_at(token, serial("COM4"), &dir).unwrap();
        assert_eq!(view["mode"], "answer");
        assert!(!view.to_string().contains(AGENT));
        let path = choose(&view, "continuous");
        assert_eq!(
            local.serial_at(&path, serial("COM4"), &dir).unwrap(),
            json!({"updated":true,"serialMode":"continuous"})
        );
        assert!(local.serial_at(&path, serial("COM4"), &dir).is_err());
        let view = local.serial_at(token, serial("COM4"), &dir).unwrap();
        assert_eq!(view["mode"], "continuous");
        local
            .serial_at(&choose(&view, "status"), serial("COM4"), &dir)
            .unwrap();
        let data: Value = serde_json::from_slice(&fs::read(&grant).unwrap()).unwrap();
        assert_eq!(data["mode"], "status");
        assert_eq!(data["revision"], 4);
        assert_eq!(fs::read(&file).unwrap(), saved);
        let view = local.serial_at(token, serial("COM4"), &dir).unwrap();
        let mut custom = data.clone();
        custom["driver_config"] = json!({});
        relay::write(&grant, &custom).unwrap();
        assert!(
            local
                .serial_at(&choose(&view, "answer"), serial("COM4"), &dir)
                .is_err()
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&grant).unwrap()).unwrap(),
            custom
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn retry_only_returns_the_pending_ticket() {
        let mut local = Local::default();
        let listing = local.listing(false, Ok(serial("COM4")));
        let token = listing["localSerial"][0]["token"].as_str().unwrap();
        let status = relay::Status::default();
        let ticket = "f".repeat(32);
        *status.lock().unwrap() = State::Pending(ticket.clone(), Instant::now());
        local
            .workers
            .insert(local.selected[token].0.clone(), status);
        assert_eq!(
            local
                .serial_at(token, serial("COM4"), Path::new("."))
                .unwrap(),
            json!({"ticket":ticket})
        );
        local.selected.get_mut(token).unwrap().1 -= Duration::from_secs(301);
        assert!(
            local
                .serial_at(token, serial("COM4"), Path::new("."))
                .is_err()
        );
    }
}
