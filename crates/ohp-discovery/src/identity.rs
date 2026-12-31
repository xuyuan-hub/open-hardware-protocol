//! Identity is observed locally. Target names and workstation paths never participate.
use sha2::{Digest, Sha256};

pub fn is_hardware_id(key: &str) -> bool {
    key.strip_prefix("ohp:usb:v1:").is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    })
}

pub(crate) fn normalized_serial(serial: &str) -> Option<String> {
    let serial = serial.trim().to_ascii_uppercase();
    if !(4..=126).contains(&serial.len())
        || !serial
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'&' | b'\\' | b'/'))
        || serial.as_bytes().iter().all(|b| *b == serial.as_bytes()[0])
        || matches!(
            serial.as_str(),
            "NONE" | "NULL" | "UNKNOWN" | "DEFAULT" | "SERIAL" | "NOSERIAL" | "SERIALNUMBER"
        )
        || "0123456789ABCDEF".contains(&serial)
        || "1234567890".contains(&serial)
    {
        return None;
    }
    Some(serial)
}

/// Stable OHP identifier for a USB device with a manufacturer-assigned serial.
pub fn usb(vid: u16, pid: u16, serial: &str) -> Option<String> {
    if vid == 0 {
        return None;
    }
    let serial = normalized_serial(serial)?;
    let bytes = format!("ohp:usb:v1\0{vid:04x}:{pid:04x}\0{serial}");
    Some(format!("ohp:usb:v1:{:x}", Sha256::digest(bytes.as_bytes())))
}

#[cfg(feature = "serial-ports")]
pub fn serial_ports() -> anyhow::Result<Vec<String>> {
    Ok(serialport::available_ports()?
        .into_iter()
        .map(|p| p.port_name)
        .collect())
}

/// Match exactly one USB serial port, rejecting duplicated serial numbers.
#[cfg(feature = "serial-ports")]
pub fn port(name: &str) -> Option<String> {
    let ports: Vec<_> = serialport::available_ports()
        .ok()?
        .into_iter()
        .filter_map(|p| {
            let serialport::SerialPortType::UsbPort(info) = p.port_type else {
                return None;
            };
            Some((
                p.port_name,
                usb(info.vid, info.pid, info.serial_number.as_deref()?)?,
            ))
        })
        .collect();
    let (_, id) = ports.iter().find(|(candidate, _)| candidate == name)?;
    // macOS publishes both /dev/cu.X and /dev/tty.X for one USB function.
    let alias = |path: &str| {
        path.strip_prefix("/dev/cu.")
            .or_else(|| path.strip_prefix("/dev/tty."))
            .map(str::to_owned)
    };
    ports
        .iter()
        .all(|(path, other)| {
            other != id
                || path == name
                || (cfg!(target_os = "macos")
                    && alias(name).is_some()
                    && alias(name) == alias(path))
        })
        .then(|| id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_identity_is_portable_and_namespaced() {
        let id = usb(0xabcd, 0x0102, " zx-1902 ").unwrap();
        assert!(is_hardware_id(&id));
        assert!(!is_hardware_id("local:printer"));
        assert_eq!(
            id,
            "ohp:usb:v1:1de64a134a004be5606598dc1c0fa6a26844e9c53c3eed432d73d6dfeb5120b3"
        );
        assert_eq!(Some(&id), usb(0xabcd, 0x0102, "ZX-1902").as_ref());
        assert_ne!(Some(&id), usb(0xabcd, 0x0102, "ZX-1903").as_ref());
        assert_ne!(Some(&id), usb(0xabcd, 0x0201, "ZX-1902").as_ref());
        for serial in [
            "",
            "0000000",
            "5&421ac&0&2",
            "0123456789",
            "unknown",
            "zz\n23",
        ] {
            assert_eq!(usb(1, 2, serial), None);
        }
    }
}
