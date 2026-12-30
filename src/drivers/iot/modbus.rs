//! Read-only Modbus. Addresses, sizes and function codes are derived from the local profile.
use super::super::{basic, serial};
use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpStream,
    sync::atomic::{AtomicU16, Ordering},
    time::{Duration, Instant},
};
use url::Url;

#[derive(Deserialize, Copy, Clone)]
#[serde(rename_all = "lowercase")]
enum Table {
    Coil,
    Discrete,
    Holding,
    Input,
}
#[derive(Deserialize, Copy, Clone)]
#[serde(rename_all = "lowercase")]
enum Format {
    Bool,
    U16,
    I16,
    U32,
    I32,
    F32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Register {
    table: Table,
    address: u16,
    format: Format,
    #[serde(default)]
    swap_words: bool,
}
impl Register {
    fn width(&self) -> u16 {
        if matches!(self.format, Format::U32 | Format::I32 | Format::F32) {
            2
        } else {
            1
        }
    }
    fn function(&self) -> u8 {
        match self.table {
            Table::Coil => 1,
            Table::Discrete => 2,
            Table::Holding => 3,
            Table::Input => 4,
        }
    }
    pub fn validate(&self, boolean: bool) -> Result<()> {
        ensure!(
            matches!(self.format, Format::Bool) == boolean && (self.function() <= 2) == boolean,
            "INVALID_TABLE"
        );
        ensure!(
            (!self.swap_words || self.width() == 2)
                && self.address.checked_add(self.width() - 1).is_some(),
            "INVALID_REGISTER"
        );
        Ok(())
    }
    fn request(&self) -> [u8; 5] {
        let [hi, lo] = self.address.to_be_bytes();
        [self.function(), hi, lo, 0, self.width() as u8]
    }
    /// A PDU is function, length and data, or a two-byte exception.
    fn parse(&self, reply: &[u8]) -> Result<Value> {
        let func = self.function();
        if reply.len() == 2 && reply[0] == (func | 0x80) {
            bail!("MODBUS_EXCEPTION")
        }
        let size = if func <= 2 {
            1
        } else {
            2 * self.width() as usize
        };
        ensure!(
            reply.len() == 2 + size && reply[0] == func && reply[1] as usize == size,
            "INVALID_RESPONSE"
        );
        let data = &reply[2..];
        if func <= 2 {
            ensure!(data[0] <= 1, "INVALID_RESPONSE");
            return Ok(json!(data[0] == 1));
        }
        if size == 2 {
            let word = [data[0], data[1]];
            return Ok(if matches!(self.format, Format::I16) {
                json!(i16::from_be_bytes(word))
            } else {
                json!(u16::from_be_bytes(word))
            });
        }
        let mut bytes: [u8; 4] = data.try_into()?;
        if self.swap_words {
            bytes.rotate_left(2);
        }
        match self.format {
            Format::U32 => Ok(json!(u32::from_be_bytes(bytes))),
            Format::I32 => Ok(json!(i32::from_be_bytes(bytes))),
            Format::F32 => {
                let n = f32::from_be_bytes(bytes);
                ensure!(n.is_finite(), "VALUE_MISMATCH");
                Ok(json!(n))
            }
            _ => bail!("INVALID_REGISTER"),
        }
    }
}
fn remaining(deadline: Instant) -> Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| anyhow::anyhow!("TIMEOUT"))
}
fn tcp_read(stream: &mut TcpStream, buf: &mut [u8], end: Instant) -> Result<()> {
    let mut i = 0;
    while i < buf.len() {
        stream.set_read_timeout(Some(remaining(end)?))?;
        let n = stream
            .read(&mut buf[i..])
            .map_err(|_| anyhow::anyhow!("TIMEOUT"))?;
        ensure!(n != 0, "INCOMPLETE_FRAME");
        i += n;
    }
    Ok(())
}
pub(super) fn tcp(u: &Url, unit: u8, r: &Register, wait: Duration) -> Result<Value> {
    static NEXT: AtomicU16 = AtomicU16::new(1);
    let tx = NEXT.fetch_add(1, Ordering::Relaxed).to_be_bytes();
    let end = Instant::now() + wait;
    let mut conn = basic::connect_with_timeout(u, 502, wait)?;
    let mut frame = vec![tx[0], tx[1], 0, 0, 0, 6, unit];
    frame.extend(r.request());
    conn.set_write_timeout(Some(remaining(end)?))?;
    conn.write_all(&frame)?;
    let mut hdr = [0; 7];
    tcp_read(&mut conn, &mut hdr, end)?;
    ensure!(
        hdr[..4] == frame[..4] && hdr[6] == unit,
        "RESPONSE_MISMATCH"
    );
    let len = u16::from_be_bytes([hdr[4], hdr[5]]) as usize;
    ensure!((3..=7).contains(&len), "INVALID_RESPONSE");
    let mut pdu = [0; 6];
    tcp_read(&mut conn, &mut pdu[..len - 1], end)?;
    r.parse(&pdu[..len - 1])
}
fn crc(data: &[u8]) -> [u8; 2] {
    let mut sum = 0xffffu16;
    for &b in data {
        sum ^= u16::from(b);
        for _ in 0..8 {
            sum = if sum & 1 == 1 {
                (sum >> 1) ^ 0xa001
            } else {
                sum >> 1
            };
        }
    }
    sum.to_le_bytes()
}
fn serial_read(port: &mut dyn serialport::SerialPort, buf: &mut [u8], end: Instant) -> Result<()> {
    let mut i = 0;
    while i < buf.len() {
        port.set_timeout(remaining(end)?)?;
        let n = port
            .read(&mut buf[i..])
            .map_err(|_| anyhow::anyhow!("TIMEOUT"))?;
        ensure!(n != 0, "INCOMPLETE_FRAME");
        i += n;
    }
    Ok(())
}
pub(super) fn rtu(d: &Value, unit: u8, r: &Register, wait: Duration) -> Result<Value> {
    let end = Instant::now() + wait;
    let mut port = serial::open(d)?;
    // Allow a silent interval between serial frames. Never broadcast.
    let baud = d["baudrate"].as_u64().unwrap();
    let gap = if baud > 19200 {
        1750
    } else {
        42_000_000_u64.div_ceil(baud)
    };
    std::thread::sleep(Duration::from_micros(gap));
    ensure!(port.bytes_to_read()? == 0, "BUS_BUSY");
    let mut frame = vec![unit];
    frame.extend(r.request());
    frame.extend(crc(&frame));
    port.set_timeout(remaining(end)?)?;
    port.write_all(&frame)?;
    port.flush()?;
    let mut reply = [0; 9];
    serial_read(&mut *port, &mut reply[..3], end)?;
    ensure!(reply[0] == unit, "RESPONSE_MISMATCH");
    let len = if reply[1] & 0x80 != 0 {
        5
    } else {
        5 + usize::from(reply[2])
    };
    ensure!(len <= reply.len(), "INVALID_RESPONSE");
    serial_read(&mut *port, &mut reply[3..len], end)?;
    ensure!(crc(&reply[..len - 2]) == reply[len - 2..len], "INVALID_CRC");
    r.parse(&reply[1..len - 2])
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wire_formats() {
        assert_eq!(crc(&[1, 3, 0, 0, 0, 10]), [0xc5, 0xcd]);
        let mut reg = Register {
            table: Table::Holding,
            address: 4,
            format: Format::I16,
            swap_words: false,
        };
        assert_eq!(reg.parse(&[3, 2, 0xff, 0x9c]).unwrap(), -100);
        reg.format = Format::F32;
        reg.swap_words = true;
        assert_eq!(reg.parse(&[3, 4, 0, 0, 0x41, 0x48]).unwrap(), 12.5);
        assert!(reg.parse(&[3, 4, 0, 0, 0x7f, 0xc0]).is_err());
        assert_eq!(
            reg.parse(&[0x83, 2]).unwrap_err().to_string(),
            "MODBUS_EXCEPTION"
        );
        assert!(reg.parse(&[3, 2, 0, 0]).is_err());
        reg.table = Table::Coil;
        reg.format = Format::Bool;
        reg.swap_words = false;
        assert_eq!(reg.parse(&[1, 1, 1]).unwrap(), true);
        assert!(reg.parse(&[1, 1, 2]).is_err());
    }
}
