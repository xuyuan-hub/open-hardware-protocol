use crate::{Device, identity::usb};
use anyhow::{Context, Result, ensure};
use serde_json::Value;

#[cfg(windows)]
pub fn scan() -> Result<Vec<Device>> {
    let out = crate::run(
        std::process::Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("windows-discovery.ps1"),
            ]),
    )?;
    parse(&out)
}

fn identity(id: &str) -> Option<String> {
    let id = id.to_ascii_uppercase();
    let (vid_pid, sn) = id.strip_prefix("USB\\VID_")?.split_once('\\')?;
    let (a, b) = vid_pid.split_once("&PID_")?;
    usb(
        u16::from_str_radix(a, 16).ok()?,
        u16::from_str_radix(b, 16).ok()?,
        sn,
    )
}

fn parse(out: &[u8]) -> Result<Vec<Device>> {
    let rows: Vec<Value> = serde_json::from_slice(out)?;
    let mut devices = Vec::new();
    for row in rows {
        let ready = row["ready"].as_bool().context("missing device state")?;
        let kind = match row["kind"].as_str() {
            Some("label_printer") => "label_printer",
            Some("camera") => "camera",
            Some("serial") => "serial",
            _ => anyhow::bail!("unexpected device type"),
        };
        let queue = row["queue"].as_str().context("missing queue")?;
        ensure!(kind != "label_printer" || !queue.is_empty());
        // An empty PowerShell pipeline can become JSON null, even after a
        // [string] cast. Keep the queue available for manual pairing.
        let serial = row["port"].as_str().filter(|s| {
            kind == "serial"
                && s.strip_prefix("COM")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        });
        let mut dev = match row["id"].as_str().and_then(identity) {
            Some(key) => Device::new(
                key,
                kind,
                row["model"].as_str().unwrap_or(kind),
                queue,
                ready,
            ),
            None if kind == "label_printer" => Device::manual(queue, ready),
            None => {
                let Some(port) = serial else {
                    continue;
                };
                Device::new(
                    format!("port:{port}"),
                    "serial",
                    row["model"].as_str().unwrap_or("USB 串口"),
                    "",
                    ready,
                )
            }
        };
        dev.usb_port = serial.map(str::to_owned);
        if kind == "label_printer"
            && let Some(port) = row["port"].as_str()
        {
            let name = port.to_ascii_uppercase();
            if name
                .strip_prefix("USB")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
            {
                dev.usb_port = Some(name);
            }
        }
        devices.push(dev);
    }
    Ok(devices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Inventory;
    use serde_json::json;
    fn printer(port: &str, id: Option<&str>) -> Value {
        json!({"model":"Example Label Printer", "queue":format!("Printer-{port}"),
            "kind":"label_printer","ready":true,"id":id,"port":port})
    }
    #[test]
    fn windows_identity_matches_usb_and_stays_with_device() {
        let a = Some(r"USB\VID_ABCD&PID_0102\ZX-1902");
        let b = Some(r"USB\VID_ABCD&PID_0102\ZX-1903");
        let rows = json!([printer("USB002", b), printer("USB001", a)]);
        let found = Inventory::new(parse(rows.to_string().as_bytes()).unwrap());
        assert_eq!(found.devices.len(), 2);
        assert_eq!(
            found.printer("Printer-USB001").unwrap().id,
            usb(0xabcd, 0x0102, "ZX-1902").unwrap()
        );
        assert_ne!(found.devices[0].id, found.devices[1].id);
        let swapped = json!([printer("USB001", b), printer("USB002", a)]);
        let moved = Inventory::new(parse(swapped.to_string().as_bytes()).unwrap());
        assert_eq!(found.devices[0].id, moved.devices[1].id);
        assert_eq!(found.devices[0].usb_port.as_deref(), Some("USB001"));
    }
    #[test]
    fn missing_or_placeholder_serial_keeps_manual_queue_only() {
        let rows = json!([
            printer("USB001", None),
            printer("USB002", Some(r"USB\VID_ABCD&PID_0102\00000000"))
        ]);
        let found = Inventory::new(parse(rows.to_string().as_bytes()).unwrap());
        assert_eq!(found.devices.len(), 2);
        assert!(found.devices.iter().all(|p| p.hardware_id().is_none()));
        assert!(parse(b"bad output").is_err());
    }
    #[test]
    fn com_port_is_visible_without_a_manufacturer_serial() {
        let rows = json!([{"id":null,"kind":"serial","port":"COM5","ready":true,"model":"USB adapter","queue":""},
            {"id":null,"kind":"serial","port":"bad","ready":true,"model":"other","queue":""}]);
        let found = parse(rows.to_string().as_bytes()).unwrap();
        assert_eq!(found.len(), 1);
        assert!(found[0].hardware_id().is_none());
        assert_eq!(found[0].usb_port.as_deref(), Some("COM5"));
    }
    #[test]
    fn duplicate_hardware_never_wins_by_order() {
        let id = Some(r"USB\VID_ABCD&PID_0102\ZX-1902");
        let rows = json!([printer("USB001", id), printer("USB002", id)]);
        let found = Inventory::new(parse(rows.to_string().as_bytes()).unwrap());
        assert!(found.identity_conflict);
        assert!(found.devices.is_empty());
    }
}
