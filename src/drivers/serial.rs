use crate::{binding, now};
use anyhow::{Result, bail, ensure};
use regex::Regex;
use serde_json::{Value, json};
use serialport::SerialPort;
use std::time::{Duration, Instant};

pub fn units(frame: &str) -> Result<u64> {
    ensure!(frame.len() <= 64, "INVALID_FRAME");
    if frame.starts_with("OL,") {
        bail!("OVERLOAD")
    }
    if frame.starts_with("US,") {
        bail!("UNSTABLE")
    }
    static FRAME: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        Regex::new(r"^ST,(NT|GS|TR),([+-]) *([0-9]+)(?:\.([0-9]+))? *(kg|g)\r\n$").unwrap()
    });
    let m = FRAME
        .captures(frame)
        .ok_or_else(|| anyhow::anyhow!("INVALID_FRAME"))?;
    ensure!(&m[1] == "NT" && &m[2] == "+", "NOT_NET");
    let places = if &m[5] == "kg" { 7 } else { 4 };
    let fraction = m.get(4).map_or("", |m| m.as_str());
    ensure!(fraction.len() <= places, "PRECISION_UNSUPPORTED");
    let value = format!("{}{fraction:0<places$}", &m[3]).parse::<u64>()?;
    ensure!(value > 0, "WAIT_EMPTY");
    Ok(value)
}
pub fn port(d: &Value) -> Result<String> {
    let name = binding(d, "port_env")?;
    if cfg!(windows) {
        ensure!(
            Regex::new("(?i)^COM[1-9][0-9]*$")?.is_match(&name),
            "INVALID_PORT"
        );
    } else {
        ensure!(
            Regex::new(r"^/dev/(cu\.[^/]+|tty[^/]+|serial/by-(id|path)/[^/]+|pts/[0-9]+)$")?
                .is_match(&name)
                && std::fs::canonicalize(&name)?.starts_with("/dev/"),
            "INVALID_PORT"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileTypeExt;
            ensure!(
                std::fs::metadata(&name)?.file_type().is_char_device(),
                "INVALID_PORT"
            );
        }
    }
    Ok(name)
}
pub(super) fn open(d: &Value) -> Result<Box<dyn SerialPort>> {
    let name = port(d)?;
    // Darwin pseudo terminals lack IOSSIOSPEED. USB serial ports still use the configured rate.
    let speed = if cfg!(target_os = "macos") && Regex::new(r"^/dev/ttys[0-9]+$")?.is_match(&name) {
        0
    } else {
        d["baudrate"].as_u64().unwrap() as u32
    };
    let parity = match d["parity"].as_str() {
        Some("even") => serialport::Parity::Even,
        Some("odd") => serialport::Parity::Odd,
        _ => serialport::Parity::None,
    };
    let stop = if d["stop_bits"] == 2 {
        serialport::StopBits::Two
    } else {
        serialport::StopBits::One
    };
    let stream = serialport::new(name, speed)
        .parity(parity)
        .stop_bits(stop)
        .timeout(Duration::from_millis(d["timeout_ms"].as_u64().unwrap()))
        .open()
        .map_err(|_| anyhow::anyhow!("SERIAL_UNAVAILABLE"))?;
    stream.clear(serialport::ClearBuffer::Input)?;
    Ok(stream)
}
fn line(stream: &mut dyn SerialPort, deadline: Instant, limit: usize) -> Result<String> {
    let mut data = vec![];
    while data.len() < limit && Instant::now() < deadline {
        stream.set_timeout(
            deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(1)),
        )?;
        let mut b = [0u8];
        stream
            .read_exact(&mut b)
            .map_err(|_| anyhow::anyhow!("INCOMPLETE_FRAME"))?;
        data.push(b[0]);
        if b[0] == b'\n' && Instant::now() <= deadline {
            return Ok(String::from_utf8(data)?);
        }
    }
    bail!("INCOMPLETE_FRAME")
}
pub fn weight(d: &Value, p: &Value) -> Result<Value> {
    let mut stream = open(d)?;
    let timeout = Duration::from_millis(d["timeout_ms"].as_u64().unwrap());
    let mut prev = 0;
    let mut last = Instant::now();
    let mut stamp = String::new();
    for i in 0..d["stable_samples"].as_u64().unwrap() {
        if d["mode"] == "answer" {
            if i > 0 {
                std::thread::sleep(Duration::from_millis(200));
                stream.clear(serialport::ClearBuffer::Input)?;
            }
            stream.write_all(b"R")?;
        }
        let mut data = line(&mut *stream, Instant::now() + timeout, 64)?;
        if i == 0
            && d["mode"] == "continuous"
            && data.ends_with("\r\n")
            && !["ST,", "OL,", "US,"].iter().any(|s| data.starts_with(s))
        {
            data = line(&mut *stream, Instant::now() + timeout, 64)?;
        }
        last = Instant::now();
        stamp = now();
        let n = units(&data)?;
        ensure!(prev == 0 || prev == n, "UNSTABLE");
        prev = n;
    }
    drop(stream);
    ensure!(
        last.elapsed() <= Duration::from_millis(p["max_age_ms"].as_u64().unwrap_or(2000)),
        "SAMPLE_STALE"
    );
    Ok(
        json!({"reading_id":uuid::Uuid::new_v4().to_string(),"net_g":format!("{}.{:04}",prev/10000,prev%10000),"sampled_at":stamp,"stable":true}),
    )
}
pub fn scan(d: &Value, p: &Value) -> Result<Value> {
    let until = Instant::now() + Duration::from_millis(p["timeout_ms"].as_u64().unwrap_or(1000));
    let mut stream = open(d)?;
    let raw = line(&mut *stream, until, 1026)?;
    let code = raw.strip_suffix("\r\n").unwrap_or(&raw[..raw.len() - 1]);
    ensure!(
        (1..=256).contains(&code.chars().count()) && !code.chars().any(char::is_control),
        "INVALID_CODE"
    );
    Ok(json!({"code":code,"observed_at":now()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frames() {
        assert_eq!(units("ST,NT,+  12.3400 g\r\n").unwrap(), 123400);
        assert_eq!(units("ST,NT,+0.0123400kg\r\n").unwrap(), 123400);
        for s in [
            "US,NT,+1 g",
            "OL,NT,+2 g",
            "ST,NT,-2 g",
            "ST,TR,+1 g",
            "ST,GS,+1 g",
            "ST,NT,+0 g",
            "ST,NT,+0.12345 g",
        ] {
            assert!(units(&format!("{s}\r\n")).is_err());
        }
    }
}
