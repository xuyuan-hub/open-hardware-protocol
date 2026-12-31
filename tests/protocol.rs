use open_hardware_protocol::{Gateway, PROTOCOL, VERSION, catalog::Catalog, local, mcp::Session};
use serde_json::{Value, json};
use std::fs;
fn bench() -> Value {
    serde_json::from_str(include_str!("../examples/bench.json")).unwrap()
}
fn calls() -> Vec<Value> {
    serde_json::from_str(include_str!("../examples/calls.json")).unwrap()
}
fn label() -> Value {
    calls()[0]["arguments"].clone()
}
#[test]
fn all_examples() {
    let g = Gateway::simulated().unwrap();
    assert_eq!(
        (
            g.catalog.tools.len(),
            g.catalog.caps.len(),
            g.catalog.targets.len()
        ),
        (19, 15, 18)
    );
    for r in calls() {
        let out = g
            .call(r["name"].as_str().unwrap(), &r["arguments"])
            .unwrap();
        assert_eq!(out["simulation"], true);
        assert_eq!(out["capability"], r["name"]);
    }
    for id in g.catalog.targets.keys() {
        let status = g
            .call("read_device_status", &json!({"target_id":id}))
            .unwrap();
        assert_eq!(status["source"], "simulation");
    }
}
#[test]
fn handshake_and_discovery() {
    let g = Gateway::simulated().unwrap();
    let mut s = Session::default();
    let request = |method: &str, params: Value| json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
    let list = request("tools/list", json!({}));
    assert_eq!(s.respond(&g, &list).unwrap()["error"]["code"], -32002);
    let init = s
        .respond(
            &g,
            &request("initialize", json!({"protocolVersion":"2025-11-25"})),
        )
        .unwrap();
    assert_eq!(
        init["result"]["serverInfo"],
        json!({"name":"open-hardware-protocol","version":VERSION})
    );
    assert!(
        s.respond(
            &g,
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .is_none()
    );
    assert_eq!(
        s.respond(&g, &list).unwrap()["result"]["tools"]
            .as_array()
            .unwrap()
            .len(),
        19
    );
    let reply = s
        .respond(
            &g,
            &request(
                "tools/call",
                json!({"name":"discover_devices","arguments":{"capability":"print3d_control_v2"}}),
            ),
        )
        .unwrap();
    let catalog = &reply["result"]["structuredContent"];
    assert_eq!(catalog["protocol"], PROTOCOL);
    assert_eq!(catalog["targets"].as_array().unwrap().len(), 2);
}
#[test]
fn all_host_profiles_are_valid() {
    for raw in [
        include_str!("../examples/bench.json"),
        include_str!("../examples/bench-windows.json"),
        include_str!("../examples/bench-linux.json"),
        include_str!("../examples/station.json"),
        include_str!("../examples/iot.json"),
        include_str!("../examples/connected-devices.json"),
    ] {
        let cfg = serde_json::from_str(raw).unwrap();
        let c = Catalog::new(Some(&cfg), true).unwrap();
        assert!(!c.simulation);
        assert_eq!(c.targets.len(), cfg["devices"].as_array().unwrap().len());
        for t in c.targets.values() {
            let s = t.to_string();
            for private in [
                "endpoint",
                "_env",
                "EXAMPLE_",
                ".invalid",
                "start_rad",
                "yaw_rad",
                "DEMO1",
            ] {
                assert!(!s.contains(private));
            }
        }
    }
}
#[test]
fn current_contract_only() {
    let mut cfg = bench();
    cfg["protocol"] = "open-hardware-protocol/1.0".into();
    assert!(Catalog::new(Some(&cfg), true).is_err());
    let g = Gateway::simulated().unwrap();
    assert!(g.call("label_print_v1", &label()).is_err());
    let mut a = label();
    a["revision"] = json!(2);
    assert!(g.call("label_print_v2", &a).is_err());
    a = label();
    a["params"]["raw_command"] = json!("x");
    assert!(g.call("label_print_v2", &a).is_err());
    a = label();
    a["request_id"] = "bad".into();
    assert!(g.call("label_print_v2", &a).is_err());
}
#[test]
fn no_automatic_control() {
    let c = Catalog::new(Some(&bench()), false).unwrap();
    assert!(c.tools.iter().any(|t| t["name"] == "weight_read_v2"));
    assert!(
        c.tools
            .iter()
            .all(|t| t["annotations"]["readOnlyHint"] == true)
    );
    assert_eq!(
        c.validate_call("label_print_v2", &label())
            .unwrap_err()
            .to_string(),
        "CONTROL_DISABLED"
    );
}
#[test]
fn rejects_binding_conflicts() {
    for (i, k, v) in [
        (2, "printer_number", json!(1)),
        (2, "queue_env", json!("EXAMPLE_QUEUE_1")),
        (1, "via_pool", json!("absent")),
        (1, "media", json!("bad value")),
        (3, "port_env", json!("/dev/example")),
        (4, "scan_preset", json!("missing")),
        (3, "permit", json!(["tare"])),
        (5, "unknown", json!(true)),
    ] {
        let mut cfg = bench();
        cfg["devices"][i][k] = v;
        assert!(Catalog::new(Some(&cfg), true).is_err(), "{k}");
    }
}
#[test]
fn instance_limits() {
    let c = Catalog::new(Some(&bench()), true).unwrap();
    let mut a = label();
    a["target_id"] = "label-pool".into();
    c.validate_call("label_print_v2", &a).unwrap();
    a["params"]["codes"] = json!(vec!["COPY"; 51]);
    assert!(c.validate_call("label_print_v2", &a).is_err());
    let mut shot = calls()[3]["arguments"].clone();
    shot["target_id"] = "camera-1".into();
    shot["revision"] = 1.into();
    shot["params"] = json!({"preset":"standard","format":"png","exposure":{"mode":"auto"}});
    c.validate_call("camera_capture_v2", &shot).unwrap();
    shot["params"]["exposure"] = json!({"mode":"manual","time_us":30});
    assert!(c.validate_call("camera_capture_v2", &shot).is_err());
}
#[test]
fn exact_paper_and_idempotency() {
    let g = Gateway::simulated().unwrap();
    let mut a = label();
    let out = g.call("label_print_v2", &a).unwrap();
    assert_eq!(out["actual_device_id"], "sample-printer-01");
    assert_eq!(out["result"]["physical_output"], "unknown");
    assert_eq!(g.call("label_print_v2", &a).unwrap(), out);
    assert_eq!(
        g.call("get_device_job", &json!({"request_id":a["request_id"]}))
            .unwrap(),
        out
    );
    a["params"]["paper"] = json!({"width_mm":20,"feed_mm":30});
    assert_eq!(
        g.call("label_print_v2", &a).unwrap_err().to_string(),
        "REQUEST_CONFLICT"
    );
    a["request_id"] = uuid::Uuid::new_v4().to_string().into();
    let out = g.call("label_print_v2", &a).unwrap();
    assert_eq!(out["state"], "queued");
    assert!(out["actual_device_id"].is_null());
}
#[test]
fn real_queue_unassigned_persists_no_labels() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("host.json");
    fs::write(&file, bench().to_string()).unwrap();
    let mut a = label();
    a["target_id"] = "label-pool".into();
    a["params"] = json!({"paper":{"width_mm":20,"feed_mm":30},"codes":["PRIVATE-CONTENT-TEST"]});
    let rid = json!({"request_id":a["request_id"]});
    let g = Gateway::open(Some(&file), true).unwrap();
    g.call("label_print_v2", &a).unwrap();
    g.drain();
    drop(g);
    let g = Gateway::open(Some(&file), true).unwrap();
    assert_eq!(g.call("get_device_job", &rid).unwrap()["state"], "queued");
    g.call("label_print_v2", &a).unwrap();
    g.drain();
    drop(g);
    assert!(
        !String::from_utf8_lossy(&fs::read(file.with_extension("ohp2.sqlite3")).unwrap())
            .contains("PRIVATE-CONTENT-TEST")
    );
}
#[test]
fn label_document_dimensions_and_limits() {
    for (w, h) in [(30, 20), (20, 10), (25, 25)] {
        let p = json!({"paper":{"width_mm":w,"feed_mm":h},"codes":["OHP-TEST1","OHP-TEST1"]});
        let data = local::preview(&p).unwrap();
        let pdf = String::from_utf8_lossy(&data);
        assert!(pdf.contains(&format!(
            "/MediaBox [0 0 {:.6} {:.6}]",
            w as f64 * 72. / 25.4,
            h as f64 * 72. / 25.4
        )));
        assert!(pdf.contains("/Count 2 "));
    }
    let mut p = label()["params"].clone();
    p["layout"] = json!({"angle":-90,"gap":2.5,"qr":32});
    assert!(local::preview(&p).is_err());
}
