#![cfg(unix)]
//! The real executable reads an emulated scale on a private PTY.
use serde_json::{Value, json};
use serialport::{SerialPort, TTYPort};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    time::Duration,
};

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
    let mut child = Command::new(env!("CARGO_BIN_EXE_open-hardware"))
        .arg("--config")
        .arg(path)
        .env("EXAMPLE_SCALE", slave.name().unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for m in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"weight_read_v2","arguments":{"target_id":"scale-1","revision":1,"params":{"max_age_ms":2000}}}}),
    ] {
        writeln!(stdin, "{m}").unwrap();
    }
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
