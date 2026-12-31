use open_hardware_protocol::{Gateway, mcp::Session};
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::Arc,
};

fn rpc(id: Value, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}
fn init(g: &Arc<Gateway>, version: &str) -> Session {
    let mut s = Session::default();
    let response = s
        .respond(
            g,
            &rpc(
                json!("hi"),
                "initialize",
                json!({"protocolVersion":version}),
            ),
        )
        .unwrap();
    assert_eq!(response["result"]["protocolVersion"], version);
    assert!(
        s.respond(
            g,
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .is_none()
    );
    s
}
fn example() -> Value {
    serde_json::from_str::<Value>(include_str!("../examples/calls.json")).unwrap()[0].clone()
}
#[test]
fn four_negotiated_versions_emit_matching_catalog_and_results() {
    let g = Gateway::simulated().unwrap();
    for version in ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"] {
        let mut s = init(&g, version);
        let structured = version >= "2025-06-18";
        let list = s
            .respond(&g, &rpc(json!(2), "tools/list", json!({})))
            .unwrap();
        let tool = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "label_print_v2")
            .unwrap();
        assert_eq!(tool.get("outputSchema").is_some(), structured);
        assert_eq!(tool.get("title").is_some(), structured);
        assert_eq!(tool.get("annotations").is_some(), version != "2024-11-05");
        let reply = s
            .respond(&g, &rpc(json!("call"), "tools/call", example()))
            .unwrap();
        let r = &reply["result"];
        let data: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(data["capability"], "label_print_v2");
        assert_eq!(r.get("structuredContent"), structured.then_some(&data));
        let notification =
            json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":6}});
        let batch = json!([
            notification,
            rpc(json!(33), "ping", json!({})),
            rpc(json!("a"), "ping", json!({}))
        ]);
        let answer = s.respond(&g, &batch).unwrap();
        if version == "2025-03-26" {
            assert_eq!(answer.as_array().unwrap().len(), 2);
            assert_eq!(answer[0]["id"], 33);
            assert_eq!(answer[1]["id"], "a");
            assert!(s.respond(&g, &json!([notification])).is_none());
        } else {
            assert_eq!(answer["error"]["code"], -32600);
        }
    }
}

#[test]
fn bad_envelopes_and_notifications_never_submit_actions() {
    let g = Gateway::simulated().unwrap();
    let mut s = init(&g, "2025-11-25");
    let args = example();
    for id in [Value::Null, json!({}), json!(true), json!([]), json!(1.5)] {
        let reply = s.respond(&g, &rpc(id, "tools/call", args.clone())).unwrap();
        assert_eq!(reply["error"]["code"], -32600);
        assert!(reply["id"].is_null());
    }
    assert!(
        s.respond(
            &g,
            &json!({"jsonrpc":"2.0","method":"tools/call","params":args})
        )
        .is_none()
    );
    assert_eq!(
        g.call(
            "get_device_job",
            &json!({"request_id":args["arguments"]["request_id"]})
        )
        .unwrap_err()
        .to_string(),
        "JOB_NOT_FOUND"
    );
}

#[test]
fn stdio_recovers_after_a_broken_frame() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_open-hardware"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"\xff\n{bad\n").unwrap();
    write!(input, "{}\r\n", rpc(json!(3), "ping", json!({}))).unwrap();
    drop(input);
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    let messages: Vec<Value> = String::from_utf8(result.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0]["error"]["code"], -32700);
    assert_eq!(messages[1]["error"]["code"], -32700);
    assert_eq!(messages[2], json!({"jsonrpc":"2.0","id":3,"result":{}}));
}

#[test]
fn same_uuid_with_different_case_is_one_action_even_concurrently() {
    let g = Gateway::simulated().unwrap();
    let mut a = example()["arguments"].clone();
    let id = a["request_id"].as_str().unwrap().to_owned();
    let lower = a.clone();
    a["request_id"] = id.to_ascii_uppercase().into();
    let replies = std::thread::scope(|scope| {
        let x = scope.spawn(|| g.call("label_print_v2", &a).unwrap());
        let y = scope.spawn(|| g.call("label_print_v2", &lower).unwrap());
        [x.join().unwrap(), y.join().unwrap()]
    });
    // A concurrent retry can see the first claim before its final receipt.
    let first = g.call("label_print_v2", &lower).unwrap();
    assert_eq!(first["state"], "submitted");
    for reply in replies {
        assert_eq!(reply["request_id"], id);
        assert!(reply["state"] == "running" || reply == first);
    }
    for key in [&a, &lower] {
        assert_eq!(
            g.call("get_device_job", &json!({"request_id":key["request_id"]}))
                .unwrap(),
            first
        );
    }
    a["params"]["codes"] = json!(["CHANGED"]);
    assert_eq!(
        g.call("label_print_v2", &a).unwrap_err().to_string(),
        "REQUEST_CONFLICT"
    );
}
