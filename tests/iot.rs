//! Exercise the real gateway over private loopback sockets. No hardware or credentials.
mod support;
use open_hardware_protocol::{Gateway, PROTOCOL, catalog::Catalog};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::Arc,
    thread,
    time::Duration,
};
use support::{packet, publish};

fn config() -> Value {
    serde_json::from_str(include_str!("../examples/iot.json")).unwrap()
}
fn read(target: &str, point: &str) -> Value {
    json!({"target_id":target,"revision":1,"params":{"point":point}})
}
fn write(target: &str, property: &str, value: Value) -> Value {
    json!({"target_id":target,"revision":1,"request_id":uuid::Uuid::new_v4().to_string(),"params":{"property":property,"value":value}})
}
#[test]
fn discovery_and_private_bindings() {
    let g = Gateway::simulated().unwrap();
    let search = json!({"capability":"telemetry_read_v2","device_type":"light","location":"操作台","station_id":"demo-hub"});
    let hits = g.call("discover_devices", &search).unwrap();
    assert_eq!(hits["targets"].as_array().unwrap().len(), 1);
    assert_eq!(hits["targets"][0]["target_id"], "work-light");
    let mut miss = search.clone();
    miss["location"] = "配电间".into();
    assert_eq!(
        g.call("discover_devices", &miss).unwrap()["targets"],
        json!([])
    );
    let d = g
        .call("describe_device", &json!({"target_id":"room-climate"}))
        .unwrap();
    assert_eq!(
        d["bindings"][0]["facts"]["points"]["temperature"]["unit"],
        "°C"
    );
    assert_eq!(
        d["bindings"][1]["facts"]["properties"]["brightness"]["valueSchema"]["maximum"],
        100
    );
    for dev in &config()["devices"].as_array().unwrap()[..] {
        let entry = g
            .catalog
            .describe(dev["target_id"].as_str().unwrap())
            .unwrap()
            .to_string();
        for token in [
            "EXAMPLE_",
            ".invalid",
            "demo/light",
            "temperature_tenths",
            "port_env",
            "unit_id",
            "command_topic",
            "swap_words",
        ] {
            assert!(!entry.contains(token), "leaked {token}");
        }
    }
    let sample = g
        .call("telemetry_read_v2", &read("room-climate", "temperature"))
        .unwrap();
    assert_eq!(sample["result"]["value"], 23.5);
    assert!(
        g.call("telemetry_read_v2", &read("room-climate", "power"))
            .is_err()
    );
}
#[test]
fn per_device_value_schema_and_permits() {
    let mut cfg = config();
    let ok = write("room-climate", "brightness", json!(35));
    let set = "property_set_v2";
    let ro = Catalog::new(Some(&cfg), false).unwrap();
    assert_eq!(
        ro.validate_call(set, &ok).unwrap_err().to_string(),
        "CONTROL_DISABLED"
    );
    let c = Catalog::new(Some(&cfg), true).unwrap();
    c.validate_call(set, &ok).unwrap();
    for n in [json!(101), json!(-1), json!(1.5), json!("35"), json!(true)] {
        assert!(
            c.validate_call(set, &write("room-climate", "brightness", n))
                .is_err()
        );
    }
    for args in [
        write("work-light", "power", json!("TOGGLE")),
        write("meter-a", "power", json!(true)),
        write("work-light", "brightness", json!(35)),
    ] {
        assert!(c.validate_call(set, &args).is_err());
    }
    cfg["devices"][0]["permit"] = json!(["read"]);
    assert!(
        Catalog::new(Some(&cfg), true)
            .unwrap()
            .validate_call(set, &ok)
            .is_err()
    );
}
#[test]
fn invalid_wire_profiles_rejected_at_registration() {
    for (pointer, value) in [
        (
            "/devices/0/write_endpoint",
            json!("https://other.example.invalid/set"),
        ),
        (
            "/devices/0/endpoint",
            json!("https://x.example.invalid/s?key=bad"),
        ),
        ("/devices/0/points/temperature/pointer", json!("/~2")),
        ("/devices/0/properties/brightness/minimum", json!(105)),
        ("/devices/1/topic", json!("room/#")),
        ("/devices/1/command_topic", json!("demo/light/state")),
        ("/devices/1/properties/power/choices", json!([])),
        ("/devices/2/permit", json!(["read", "set"])),
        ("/devices/2/points/energy/register/address", json!(65535)),
        ("/devices/3/unit_id", json!(0)),
        ("/devices/3/points/open/register/table", json!("holding")),
    ] {
        let mut cfg = config();
        *cfg.pointer_mut(pointer).unwrap() = value;
        assert!(
            Catalog::new(Some(&cfg), true).is_err(),
            "accepted {pointer}"
        );
    }
}
#[test]
fn bus_sharing_requires_unique_unit_and_same_serial_parameters() {
    let mut cfg = config();
    let mut extra = cfg["devices"][3].clone();
    extra["target_id"] = "door-b".into();
    cfg["devices"].as_array_mut().unwrap().push(extra);
    assert!(Catalog::new(Some(&cfg), true).is_err());
    cfg["devices"][4]["unit_id"] = json!(8);
    assert!(Catalog::new(Some(&cfg), true).is_ok());
    cfg["devices"][4]["baudrate"] = json!(19200);
    assert!(Catalog::new(Some(&cfg), true).is_err());
    let mut cfg = config();
    let mut light = cfg["devices"][1].clone();
    light["target_id"] = "second-light".into();
    light["endpoint"] = "mqtts://broker.example.invalid/".into();
    light["command_topic"] = "demo/light2/set".into();
    cfg["devices"].as_array_mut().unwrap().push(light);
    assert!(Catalog::new(Some(&cfg), true).is_err());
    cfg["devices"][4]["topic"] = "demo/light2/state".into();
    assert!(Catalog::new(Some(&cfg), true).is_ok());
}
fn setup(index: usize, scheme: &str) -> (TcpListener, tempfile::TempDir, Arc<Gateway>) {
    use_loopback(config()["devices"][index].clone(), scheme)
}
fn use_loopback(mut device: Value, scheme: &str) -> (TcpListener, tempfile::TempDir, Arc<Gateway>) {
    let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let base = format!("{scheme}://{}", server.local_addr().unwrap());
    for key in ["endpoint", "write_endpoint"] {
        if let Some(url) = device[key].as_str() {
            let path = url::Url::parse(url).unwrap();
            device[key] = format!("{base}{}", path.path()).into();
        }
    }
    device
        .as_object_mut()
        .unwrap()
        .retain(|k, _| !k.ends_with("_env"));
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("host.json");
    std::fs::write(
        &path,
        json!({"protocol":PROTOCOL,"devices":[device]}).to_string(),
    )
    .unwrap();
    let g = Gateway::open(Some(&path), true).unwrap();
    (server, temp, g)
}
fn accept(server: &TcpListener) -> TcpStream {
    let conn = server.accept().unwrap().0;
    conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    conn
}
fn job(g: &Arc<Gateway>, args: &Value) -> Value {
    g.call("property_set_v2", args).unwrap();
    g.drain();
    g.call("get_device_job", &json!({"request_id":args["request_id"]}))
        .unwrap()
}
fn request(server: &TcpListener, method: &str) -> (TcpStream, String, Vec<u8>) {
    let mut s = BufReader::new(accept(server));
    let mut headers = String::new();
    let mut len = 0;
    loop {
        let mut line = String::new();
        assert_ne!(s.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(n) = lower.strip_prefix("content-length:") {
            len = n.trim().parse::<usize>().unwrap();
        }
        if headers.is_empty() {
            assert!(line.starts_with(method), "request line {line}");
        }
        headers.push_str(&lower);
    }
    let mut body = vec![0; len];
    s.read_exact(&mut body).unwrap();
    (s.into_inner(), headers, body)
}
#[test]
fn http_reads_one_mapped_value_and_writes_once() {
    let (server, _tmp, g) = setup(0, "http");
    let args = write("room-climate", "brightness", json!(35));
    let key = args["request_id"].as_str().unwrap().to_string();
    let worker = thread::spawn(move || {
        let (mut s, _, _) = request(&server, "GET /status ");
        let body = r#"{"sensors":{"temperature_tenths":235},"unrelated":"private"}"#;
        write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        drop(s);
        let (mut s, h, b) = request(&server, "POST /indicator ");
        assert!(h.contains(&format!("idempotency-key: {key}\r\n")));
        assert_eq!(
            serde_json::from_slice::<Value>(&b).unwrap(),
            json!({"led":35})
        );
        s.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            .unwrap();
    });
    let out = g
        .call("telemetry_read_v2", &read("room-climate", "temperature"))
        .unwrap();
    assert_eq!(out["result"]["value"], 23.5);
    assert_eq!(out["result"]["unit"], "°C");
    assert!(!out.to_string().contains("private"));
    let out = job(&g, &args);
    assert_eq!(out["state"], "submitted");
    assert_eq!(out["result"]["confirmed"], false);
    assert_eq!(out["evidence"], "http_accepted");
    worker.join().unwrap();
    assert_eq!(g.call("property_set_v2", &args).unwrap(), out);
}
#[test]
fn http_does_not_follow_redirects_or_repeat_uncertain_writes() {
    let (server, _tmp, g) = setup(0, "http");
    let worker = thread::spawn(move || {
        let (mut s, _, _) = request(&server, "GET /status ");
        s.write_all(b"HTTP/1.1 302 Found\r\nContent-Length: 0\r\nLocation: /secret\r\nConnection: close\r\n\r\n").unwrap();
        drop(s);
        let _ = request(&server, "POST /indicator ");
    });
    assert!(
        g.call("telemetry_read_v2", &read("room-climate", "temperature"))
            .is_err()
    );
    let args = write("room-climate", "brightness", json!(23));
    let out = job(&g, &args);
    assert_eq!(out["state"], "review");
    worker.join().unwrap();
    assert_eq!(g.call("property_set_v2", &args).unwrap(), out);
}
#[test]
fn modbus_tcp_checks_transaction_length_and_unit() {
    let (server, _tmp, g) = setup(2, "tcp");
    let worker = thread::spawn(move || {
        for i in 0..4 {
            let mut stream = accept(&server);
            let mut req = [0; 12];
            stream.read_exact(&mut req).unwrap();
            assert_eq!(&req[2..], &[0, 0, 0, 6, 1, 4, 0, 0, 0, 1]);
            let mut reply = [req[0], req[1], 0, 0, 0, 5, 1, 4, 2, 0x09, 1];
            match i {
                1 => reply[1] ^= 1,
                2 => reply[5] = 8,
                3 => reply[6] = 2,
                _ => (),
            }
            stream.write_all(&reply).unwrap();
        }
    });
    let query = || g.call("telemetry_read_v2", &read("meter-a", "voltage"));
    let out = query().unwrap();
    assert_eq!(out["result"]["value"], 230.5);
    assert_eq!(out["evidence"], "modbus_tcp_response");
    for _ in 0..3 {
        assert!(query().is_err());
    }
    worker.join().unwrap();
}
fn broker(server: &TcpListener) -> TcpStream {
    let mut s = accept(server);
    assert_eq!(packet(&mut s).0, 0x10);
    s.write_all(&[0x20, 2, 0, 0]).unwrap();
    s
}
#[test]
fn mqtt_skips_retained_and_requires_matching_qos1_ack() {
    let (server, _tmp, g) = setup(1, "mqtt");
    let worker = thread::spawn(move || {
        let mut s = broker(&server);
        let (kind, sub) = packet(&mut s);
        assert_eq!(kind, 0x82);
        assert_eq!(&sub[4..sub.len() - 1], b"demo/light/state");
        assert_eq!(sub.last(), Some(&0));
        s.write_all(&[0x90, 3, sub[0], sub[1], 0]).unwrap();
        publish(&mut s, b"demo/light/state", true, &json!({"state":"ON"}));
        publish(&mut s, b"demo/light/state", false, &json!({"state":"OFF"}));
        drop(s);
        for ack in [true, false] {
            let mut s = broker(&server);
            let (kind, data) = packet(&mut s);
            assert_eq!(kind, 0x32);
            let n = usize::from(u16::from_be_bytes([data[0], data[1]])) + 2;
            assert_eq!(&data[2..n], b"demo/light/set");
            assert_eq!(
                serde_json::from_slice::<Value>(&data[n + 2..]).unwrap(),
                json!({"state":"ON"})
            );
            let id = if ack { data[n + 1] } else { data[n + 1] ^ 1 };
            s.write_all(&[0x40, 2, data[n], id]).unwrap();
        }
    });
    let out = g
        .call("telemetry_read_v2", &read("work-light", "power"))
        .unwrap();
    assert_eq!(out["result"]["value"], "OFF");
    let action = || job(&g, &write("work-light", "power", json!("ON")));
    let out = action();
    assert_eq!(out["state"], "submitted");
    assert_eq!(out["evidence"], "mqtt_puback");
    assert_eq!(action()["state"], "review");
    worker.join().unwrap();
}

#[test]
fn shelly_status_and_zigbee2mqtt_profiles() {
    let devices: Value =
        serde_json::from_str(include_str!("../examples/connected-devices.json")).unwrap();
    let d = &devices["devices"];
    let (server, _tmp, g) = use_loopback(d[0].clone(), "http");
    let worker = thread::spawn(move || {
        let (mut s, _, _) = request(&server, "GET /rpc/Shelly.GetStatus ");
        let body = r#"{"switch:0":{"apower":8.75,"output":true,"voltage":231.7}}"#;
        write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    let out = g
        .call("telemetry_read_v2", &read("plug-meter", "active_power"))
        .unwrap();
    assert_eq!(out["result"]["value"], 8.75);
    assert_eq!(out["result"]["unit"], "W");
    worker.join().unwrap();

    let (server, _tmp, g) = use_loopback(d[1].clone(), "mqtt");
    let worker = thread::spawn(move || {
        let mut s = broker(&server);
        let (kind, sub) = packet(&mut s);
        assert_eq!(kind, 0x82);
        assert_eq!(&sub[4..sub.len() - 1], b"zigbee2mqtt/hall-climate");
        s.write_all(&[0x90, 3, sub[0], sub[1], 0]).unwrap();
        publish(
            &mut s,
            b"zigbee2mqtt/hall-climate",
            false,
            &json!({"temperature":21.5,"humidity":54}),
        );
    });
    let out = g
        .call("telemetry_read_v2", &read("hall-climate", "humidity"))
        .unwrap();
    assert_eq!(out["result"]["value"], 54.0);
    worker.join().unwrap();

    let (server, _tmp, g) = use_loopback(d[2].clone(), "mqtt");
    for arg in [
        write("desk-lamp", "brightness", json!(255)),
        write("desk-lamp", "brightness", json!("ON")),
        write("desk-lamp", "power", json!(1)),
    ] {
        assert!(g.call("property_set_v2", &arg).is_err());
    }
    let worker = thread::spawn(move || {
        let mut s = broker(&server);
        let (kind, data) = packet(&mut s);
        assert_eq!(kind, 0x32);
        let n = usize::from(u16::from_be_bytes([data[0], data[1]])) + 2;
        assert_eq!(&data[2..n], b"zigbee2mqtt/desk-lamp/set");
        assert_eq!(
            serde_json::from_slice::<Value>(&data[n + 2..]).unwrap(),
            json!({"brightness":254})
        );
        s.write_all(&[0x40, 2, data[n], data[n + 1]]).unwrap();
    });
    let out = job(&g, &write("desk-lamp", "brightness", json!(254)));
    assert_eq!(out["state"], "submitted");
    worker.join().unwrap();
}

#[test]
fn hundred_meters_share_one_tcp_gateway() {
    let mut cfg = config();
    let template = cfg["devices"][2].clone();
    cfg["devices"] = Value::Array(
        (1..=100)
            .map(|n| {
                let mut d = template.clone();
                d["target_id"] = format!("meter-{n}").into();
                d["unit_id"] = json!(n);
                d["location"]["room"] = format!("zone-{}", (n - 1) / 10).into();
                d
            })
            .collect(),
    );
    let c = Catalog::new(Some(&cfg), false).unwrap();
    let hits = c.discover(&json!({"location":"zone-9","device_type":"power_meter"}));
    assert_eq!(hits["targets"].as_array().unwrap().len(), 10);
    assert_eq!(c.tools.len(), 5);
    for n in 1..=100 {
        let id = format!("meter-{n}");
        assert_eq!(c.device(&id).unwrap()["unit_id"], n);
        c.validate_call("telemetry_read_v2", &read(&id, "energy"))
            .unwrap();
    }
}
#[test]
fn probe_records_only_the_checked_point() {
    let (server, _tmp, g) = setup(0, "http");
    let worker = thread::spawn(move || {
        let (mut s, _, _) = request(&server, "GET /status ");
        let body = r#"{"led":43,"private":"debug"}"#;
        write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    let status = g
        .call("read_device_status", &json!({"target_id":"room-climate"}))
        .unwrap();
    assert_eq!(status["online"], true);
    assert_eq!(status["details"]["checked_point"], "brightness");
    assert_eq!(status["details"]["write_verified"], false);
    assert!(!status.to_string().contains("debug"));
    worker.join().unwrap();
}
