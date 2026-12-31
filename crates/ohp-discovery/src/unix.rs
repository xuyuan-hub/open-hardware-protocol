use crate::{Device, identity::usb, run};
use anyhow::Result;
use std::{collections::HashMap, process::Command};

fn kind(class: u64, model: &str) -> Option<&'static str> {
    match class {
        14 => Some("camera"),
        2 | 10 => Some("serial"),
        255 if [
            "usb serial",
            "usb-serial",
            "usb uart",
            "usb to uart",
            "usb-uart",
            "ch340",
            "cp210",
            "ft232",
            "pl2303",
        ]
        .iter()
        .any(|v| model.to_ascii_lowercase().contains(v)) =>
        {
            Some("serial")
        }
        _ => None,
    }
}

struct Usb {
    id: String,
    serial: String,
    model: String,
    classes: Vec<u64>,
}
#[cfg(target_os = "linux")]
fn devices() -> Result<(Vec<Usb>, Vec<String>)> {
    use std::fs;
    let mut out = vec![];
    for entry in fs::read_dir("/sys/bus/usb/devices")?.flatten() {
        let dir = entry.path();
        let read = |k: &str| {
            fs::read_to_string(dir.join(k))
                .ok()
                .map(|s| s.trim().to_owned())
        };
        let hex = |k: &str| u16::from_str_radix(&read(k)?, 16).ok();
        let (Some(serial), Some(v), Some(p)) = (read("serial"), hex("idVendor"), hex("idProduct"))
        else {
            continue;
        };
        let Some(id) = usb(v, p, &serial) else {
            continue;
        };
        let mut classes = vec![];
        for sub in fs::read_dir(&dir)?.flatten() {
            if !sub.file_name().to_string_lossy().contains(':') {
                continue;
            }
            if let Ok(s) = fs::read_to_string(sub.path().join("bInterfaceClass"))
                && let Ok(i) = u64::from_str_radix(s.trim(), 16)
            {
                classes.push(i)
            }
        }
        out.push(Usb {
            id,
            serial,
            model: read("product").unwrap_or_default(),
            classes,
        })
    }
    Ok((out, Vec::new()))
}

#[cfg(target_os = "macos")]
fn devices() -> Result<(Vec<Usb>, Vec<String>)> {
    // Include interface properties, but do not dump unrelated driver subtrees.
    let bytes = run(Command::new("/usr/sbin/ioreg").args([
        "-a",
        "-r",
        "-c",
        "IOUSBHostDevice",
        "-l",
        "-d",
        "2",
    ]))?;
    mac_devices(&bytes)
}

#[cfg(any(target_os = "macos", test))]
fn mac_devices(bytes: &[u8]) -> Result<(Vec<Usb>, Vec<String>)> {
    use plist::Value;
    let tree = Value::from_reader_xml(bytes)?;
    let mut stack: Vec<_> = tree.as_array().into_iter().flatten().collect();
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    let mut local_serial = vec![];
    while let Some(n) = stack.pop() {
        let Some(d) = n.as_dictionary() else { continue };
        // With -l an interface may repeat all of its parent's USB properties.
        if d.contains_key("bInterfaceClass") {
            continue;
        }
        if let Some(key) = d
            .get("IORegistryEntryID")
            .and_then(Value::as_unsigned_integer)
            && !seen.insert(key)
        {
            continue;
        }
        let children = d.get("IORegistryEntryChildren").and_then(Value::as_array);
        stack.extend(children.into_iter().flatten());
        let num = |k: &str| d.get(k)?.as_unsigned_integer()?.try_into().ok();
        let text = |k: &str| d.get(k).and_then(Value::as_string).unwrap_or("");
        let serial = text("USB Serial Number");
        let (Some(v), Some(p)) = (num("idVendor"), num("idProduct")) else {
            continue;
        };
        let classes: Vec<_> = children
            .into_iter()
            .flatten()
            .filter_map(|i| {
                i.as_dictionary()?
                    .get("bInterfaceClass")?
                    .as_unsigned_integer()
            })
            .collect();
        let model = text("USB Product Name");
        let Some(id) = usb(v, p, serial) else {
            if v != 0
                && !classes.contains(&7)
                && (classes.iter().any(|&i| kind(i, model) == Some("serial"))
                    || ((v, p) == (0x067b, 0x2303) && classes.contains(&255)))
            {
                local_serial.push(format!("{v:04x}:{p:04x}"));
            }
            continue;
        };
        out.push(Usb {
            id,
            serial: serial.into(),
            model: model.into(),
            classes,
        })
    }
    local_serial.sort_unstable();
    Ok((out, local_serial))
}
// Some adapters (including PL2303) have no usable USB serial number.
// Only expose callout nodes. A port is never a portable hardware ID.
type Adapter<'a> = (u16, u16, Option<&'a str>, Option<&'a str>);
fn unix_serial(path: &str, adapter: Option<Adapter<'_>>) -> Option<Device> {
    let port = path.strip_prefix("/dev/")?;
    if !(port.starts_with("cu.") || port.starts_with("ttyUSB") || port.starts_with("ttyACM")) {
        return None;
    }
    if port.len() > 100
        || !port
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return None;
    }
    let code =
        adapter.and_then(|(vid, pid, ..)| (vid != 0).then(|| format!("{vid:04x}:{pid:04x}")));
    let (id, model) = match adapter {
        Some((vid, pid, serial, model)) => {
            let description = Device::serial_model(
                code.as_deref().unwrap_or_default(),
                model.filter(|s| !s.trim().is_empty()).unwrap_or("USB 串口"),
            );
            (serial.and_then(|sn| usb(vid, pid, sn)), description)
        }
        // Some macOS drivers expose the port but no USB parent to IOKit.
        None if ["cu.usbserial", "cu.usbmodem", "ttyUSB", "ttyACM"]
            .iter()
            .any(|p| port.starts_with(p)) =>
        {
            (None, "USB 串口")
        }
        None => return None,
    };
    let mut device = Device::new(
        id.unwrap_or_else(|| format!("port:{path}")),
        "serial",
        model,
        "",
        true,
    );
    device.usb_port = Some(path.to_owned());
    device.usb_code = code;
    Some(device)
}

fn serial_devices() -> Result<Vec<Device>> {
    let mut devices = Vec::new();
    let ports = serialport::available_ports();
    for port in ports.as_deref().unwrap_or_default() {
        let adapter = match &port.port_type {
            serialport::SerialPortType::UsbPort(info) => Some((
                info.vid,
                info.pid,
                info.serial_number.as_deref(),
                info.product.as_deref(),
            )),
            _ => None,
        };
        if let Some(device) = unix_serial(&port.port_name, adapter) {
            devices.push(device);
        }
    }
    // Some drivers expose a device node without an IOKit USB parent.
    // Listing device names does not open, claim or change a port.
    for node in std::fs::read_dir("/dev")?.flatten() {
        let path = node.path();
        if let Some(path) = path.to_str()
            && let Some(device) = unix_serial(path, None)
            && !devices.iter().any(|d| d.usb_port.as_deref() == Some(path))
        {
            devices.push(device);
        }
    }
    if devices.is_empty() {
        ports?;
    }
    Ok(devices)
}

fn decode(raw: &str) -> Option<String> {
    let mut iter = raw.bytes();
    let mut bytes = vec![];
    while let Some(b) = iter.next() {
        bytes.push(match b {
            b'%' => {
                u8::from_str_radix(std::str::from_utf8(&[iter.next()?, iter.next()?]).ok()?, 16)
                    .ok()?
            }
            b'+' => b' ',
            _ => b,
        })
    }
    String::from_utf8(bytes).ok()
}
fn printer(queue: &str, uri: &str, options: &str, connected: &[Usb]) -> Option<Device> {
    let opt: HashMap<_, _> = shlex::split(options)?
        .into_iter()
        .filter_map(|s| {
            s.split_once('=')
                .map(|(k, v)| (k.to_string(), v.to_string()))
        })
        .collect();
    let get = |key: &str| opt.get(key).map(String::as_str).unwrap_or("");
    if get("device-uri") != uri {
        return None;
    }
    let ready = matches!(get("printer-state"), "3" | "4")
        && get("printer-is-accepting-jobs") == "true"
        && ![
            "offline",
            "media-empty",
            "media-needed",
            "cover-open",
            "door-open",
            "paused",
            "media-jam",
        ]
        .iter()
        .any(|s| get("printer-state-reasons").contains(s));
    if !uri.starts_with("usb://") {
        return Some(Device::manual(queue, ready));
    }
    let mut serials = uri
        .split_once('?')
        .map_or("", |v| v.1)
        .split('&')
        .filter_map(|p| p.strip_prefix("serial="));
    let Some(serial) = serials.next() else {
        return Some(Device::manual(queue, ready));
    };
    let sn = decode(serial)?;
    if serials.next().is_some() {
        return None;
    }
    if crate::identity::normalized_serial(&sn).is_none() {
        return Some(Device::manual(queue, ready));
    }
    let mut candidates = connected
        .iter()
        .filter(|d| d.serial.trim().eq_ignore_ascii_case(sn.trim()));
    let dev = candidates.next()?;
    if candidates.next().is_some() {
        return None;
    }
    let model = if get("printer-make-and-model").is_empty() {
        &dev.model
    } else {
        get("printer-make-and-model")
    };
    Some(Device::new(
        dev.id.clone(),
        "label_printer",
        model,
        queue,
        ready,
    ))
}
pub fn scan() -> Result<(Vec<Device>, Vec<String>)> {
    let ports = serial_devices();
    let (attached, local_serial) = match devices() {
        Ok(usb) => usb,
        Err(_) if ports.as_ref().is_ok_and(|ports| !ports.is_empty()) => Default::default(),
        Err(e) => return Err(e),
    };
    let mut out = vec![];
    let queues = run(Command::new("/usr/bin/lpstat").arg("-v")).unwrap_or_default();
    for line in String::from_utf8_lossy(&queues).lines() {
        let Some((queue, uri)) = line
            .strip_prefix("device for ")
            .and_then(|v| v.split_once(": "))
        else {
            continue;
        };
        if ![
            "usb://",
            "ipp://",
            "ipps://",
            "dnssd://",
            "socket://",
            "lpd://",
        ]
        .iter()
        .any(|proto| uri.starts_with(proto))
            || queue.is_empty()
            || !queue
                .bytes()
                .all(|v| v.is_ascii_alphanumeric() || b"._-".contains(&v))
        {
            continue;
        }
        let Ok(bytes) = run(Command::new("/usr/bin/lpoptions").args(["-p", queue])) else {
            continue;
        };
        if let Some(mut device) = printer(queue, uri, &String::from_utf8_lossy(&bytes), &attached) {
            device.uri = Some(uri.to_owned());
            out.push(device)
        }
    }
    let ports = match ports {
        Ok(ports) => ports,
        Err(_) if !attached.is_empty() || !out.is_empty() || !local_serial.is_empty() => Vec::new(),
        Err(e) => return Err(e),
    };
    for dev in attached {
        if dev.classes.contains(&7) {
            continue;
        }
        if let Some(k) = dev.classes.iter().find_map(|&i| kind(i, &dev.model)) {
            if k == "serial" && ports.iter().any(|port| port.id == dev.id) {
                continue;
            }
            out.push(Device::new(dev.id, k, &dev.model, "", true))
        }
    }
    out.extend(ports);
    Ok((out, local_serial))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mac_serial_diagnostics_are_per_adapter_not_per_interface() {
        let adapter = |key: u64, class: u8, serial: &str| {
            format!(
                r#"<dict>
            <key>IORegistryEntryID</key><integer>{key}</integer>
            <key>idVendor</key><integer>1659</integer>
            <key>idProduct</key><integer>8963</integer>
            <key>USB Product Name</key><string>USB-Serial Controller D</string>
            {serial}
            <key>IORegistryEntryChildren</key><array><dict>
                <key>bInterfaceClass</key><integer>{class}</integer>
                <key>idVendor</key><integer>1659</integer>
                <key>idProduct</key><integer>8963</integer>
                {serial}
            </dict></array>
        </dict>"#
            )
        };
        let fixture = [
            adapter(1, 255, ""),
            adapter(1, 255, ""),
            adapter(
                2,
                255,
                "<key>USB Serial Number</key><string>00000000</string>",
            ),
            adapter(
                3,
                255,
                "<key>USB Serial Number</key><string>ZX-1902</string>",
            ),
            adapter(4, 7, ""),
            adapter(5, 3, ""),
        ]
        .join("");
        let xml = format!(r#"<plist version="1.0"><array>{fixture}</array></plist>"#);
        let (identified, local_serial) = mac_devices(xml.as_bytes()).unwrap();
        assert_eq!(local_serial, ["067b:2303", "067b:2303"]);
        assert_eq!(identified.len(), 1);
        assert_eq!(identified[0].id, usb(0x067b, 0x2303, "ZX-1902").unwrap());
        assert_eq!(identified[0].classes, [255]);
    }

    #[test]
    fn mac_callout_is_visible_without_inventing_a_usb_identity() {
        let port = "/dev/cu.usbserial-140";
        for sn in [None, Some(""), Some("000000")] {
            let d = unix_serial(port, Some((0x067b, 0x2303, sn, None))).unwrap();
            assert_eq!(d.kind, "serial");
            assert!(d.model.contains("PL2303"));
            assert_eq!(d.usb_code.as_deref(), Some("067b:2303"));
            assert_eq!(d.usb_port.as_deref(), Some(port));
            assert!(d.hardware_id().is_none());
            assert!(!d.manual_only());
        }
        assert!(unix_serial(port, None).unwrap().hardware_id().is_none());
        for other in [
            "/dev/tty.usbserial-140",
            "/dev/cu.Bluetooth-Incoming-Port",
            "/dev/cu.usbserial/../x",
        ] {
            assert!(unix_serial(other, None).is_none());
        }
        let usb = Some((0x067b, 0x2303, Some("ZX-1902"), None));
        let a = unix_serial(port, usb).unwrap();
        let b = unix_serial("/dev/cu.usbserial-210", usb).unwrap();
        assert!(a.hardware_id().is_some());
        assert_eq!(a.hardware_id(), b.hardware_id());
        assert!(unix_serial("/dev/tty.usbserial-140", usb).is_none());
    }

    #[test]
    fn serial_adapters_are_discovered_by_port_independently_of_model_and_serial_number() {
        for path in ["/dev/ttyACM1", "/dev/ttyUSB2", "/dev/cu.vendor-interface"] {
            let d = unix_serial(path, Some((1, 3, None, Some("Other adapter")))).unwrap();
            assert_eq!(d.model, "Other adapter");
            assert_eq!(d.usb_port.as_deref(), Some(path));
            assert!(d.hardware_id().is_none());
        }
        assert!(unix_serial("/dev/cu.Bluetooth-Incoming-Port", None).is_none());
    }
    #[test]
    fn queues_without_serial_require_pairing() {
        let uri = "usb://example";
        let p = printer(
            "queue",
            uri,
            "device-uri=usb://example printer-state=3 printer-is-accepting-jobs=true",
            &[],
        )
        .unwrap();
        assert!(p.manual_only() && p.ready);
    }
    #[test]
    fn cups_binds_to_physical_device_not_driver_or_queue() {
        let uri = "usb://sample?serial=ZX%2D1902";
        let options = format!("device-uri={uri} printer-is-accepting-jobs=true printer-state=3");
        let dev = || Usb {
            id: usb(0xabcd, 0x102, "ZX-1902").unwrap(),
            serial: "ZX-1902".into(),
            model: "DL".into(),
            classes: vec![7],
        };
        assert!(printer("q", uri, &options, &[]).is_none());
        assert!(printer("q", uri, &options, &[dev(), dev()]).is_none());
        assert_eq!(
            printer("q", uri, &options, &[dev()]).unwrap().id,
            printer("new", uri, &options, &[dev()]).unwrap().id
        );
        assert!(
            !printer(
                "q",
                uri,
                &format!("{options} printer-state-reasons=offline"),
                &[dev()]
            )
            .unwrap()
            .ready
        );
    }
}
