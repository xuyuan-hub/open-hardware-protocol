#![cfg(unix)]
//! The real executable reads emulated devices on a private PTY.
use serde_json::{Value, json};
use serialport::{SerialPort, TTYPort};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    time::Duration,
};

fn gateway(
    path: &std::path::Path,
    env: &str,
    slave: &TTYPort,
) -> (std::process::Child, std::process::ChildStdin) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_open-hardware"))
        .arg("--config")
        .arg(path)
        .env(env, slave.name().unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for m in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    ] {
        writeln!(stdin, "{m}").unwrap();
    }
    (child, stdin)
}
#[test]
fn two_reply_frames_over_stdio() {
    let (mut master, slave) = TTYPort::pair().unwrap();
    master.set_timeout(Duration::from_secs(5)).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("bench.json");
    let mut cfg: Value = serde_json::from_str(include_str!("../examples/bench.json")).unwrap();
    cfg["devices"]
        .as_array_mut()
        .unwrap()
        .retain(|d| d["driver"] == "serial_scale");
    cfg["devices"][0]["mode"] = "answer".into();
    cfg["devices"][0]["timeout_ms"] = json!(2000);
    std::fs::write(&path, cfg.to_string()).unwrap();
    let (child, mut stdin) = gateway(&path, "EXAMPLE_SCALE", &slave);
    let m = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"weight_read_v2","arguments":{"target_id":"scale-1","revision":1,"params":{"max_age_ms":2000}}}});
    writeln!(stdin, "{m}").unwrap();
    drop(stdin);
    for _ in 0..2 {
        let mut request = [0];
        master.read_exact(&mut request).unwrap();
        assert_eq!(&request, b"R");
        master.write_all(b"ST,NT,+  12.3400 g\r\n").unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let lines = std::str::from_utf8(&output.stdout).unwrap();
    assert_eq!(lines.lines().count(), 2);
    let reply: Value = serde_json::from_str(lines.lines().last().unwrap()).unwrap();
    assert_eq!(
        reply["result"]["structuredContent"]["result"]["net_g"],
        "12.3400"
    );
}

#[test]
fn modbus_rtu_signed_temperature_and_corrupt_frame() {
    let (mut master, slave) = TTYPort::pair().unwrap();
    master.set_timeout(Duration::from_secs(5)).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("door.json");
    let mut cfg: Value = serde_json::from_str(include_str!("../examples/iot.json")).unwrap();
    cfg["devices"]
        .as_array_mut()
        .unwrap()
        .retain(|d| d["driver"] == "modbus_rtu");
    cfg["devices"][0]["parity"] = "none".into();
    std::fs::write(&path, cfg.to_string()).unwrap();
    let (child, mut stdin) = gateway(&path, "EXAMPLE_RS485", &slave);
    for id in [2, 3] {
        let msg = json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"telemetry_read_v2","arguments":{"target_id":"door-a","revision":1,"params":{"point":"temperature"}}}});
        writeln!(stdin, "{msg}").unwrap();
        let mut req = [0; 8];
        master.read_exact(&mut req).unwrap();
        assert_eq!(req, [7, 3, 0, 1, 0, 1, 213, 172]);
        let mut response = [7, 3, 2, 255, 211, 48, 41];
        if id == 3 {
            response[6] ^= 1;
        }
        master.write_all(&response).unwrap();
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let lines: Vec<Value> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(
        lines[1]["result"]["structuredContent"]["result"]["value"],
        -4.5
    );
    assert_eq!(lines[2]["result"]["isError"], true);
    assert!(lines[2].to_string().contains("INVALID_CRC"));
}
