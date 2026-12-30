//! Actual transports against in-process doubles on ephemeral loopback ports.
use open_hardware_protocol::{Gateway, PROTOCOL};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
};
use tungstenite::{Message, accept};

fn setup(
    kind: &str,
    scheme: &str,
) -> (
    TcpListener,
    tempfile::TempDir,
    std::sync::Arc<Gateway>,
    String,
) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let cfg: Value = serde_json::from_str(include_str!("../examples/station.json")).unwrap();
    let mut d = cfg["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["driver"] == kind)
        .unwrap()
        .clone();
    d["endpoint"] = format!("{scheme}://{}", listener.local_addr().unwrap()).into();
    d.as_object_mut()
        .unwrap()
        .retain(|k, _| !k.ends_with("_env"));
    let id = d["target_id"].as_str().unwrap().to_string();
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("station.json");
    std::fs::write(
        &file,
        json!({"protocol":PROTOCOL,"devices":[d]}).to_string(),
    )
    .unwrap();
    let g = Gateway::open(Some(&file), true).unwrap();
    (listener, tmp, g, id)
}
fn call(id: &str, p: Value) -> Value {
    json!({"target_id":id,"revision":1,"request_id":uuid::Uuid::new_v4().to_string(),"params":p})
}
fn done(g: &std::sync::Arc<Gateway>, a: &Value) -> Value {
    g.drain();
    g.call("get_device_job", &json!({"request_id":a["request_id"]}))
        .unwrap()
}
fn http(kind: &str, disconnect: bool) {
    let (server, tmp, g, id) = setup(kind, "http");
    let octo = kind == "octoprint";
    let worker = thread::spawn(move || {
        for method in ["GET", "POST"] {
            let mut stream = BufReader::new(server.accept().unwrap().0);
            let mut line = String::new();
            stream.read_line(&mut line).unwrap();
            let path = if octo {
                "/api/job"
            } else if method == "GET" {
                "/printer/objects/query?print_stats=state"
            } else {
                "/printer/print/resume"
            };
            assert!(line.starts_with(&format!("{method} {path} ")));
            let mut size = 0;
            loop {
                let mut s = String::new();
                assert_ne!(stream.read_line(&mut s).unwrap(), 0);
                if s == "\r\n" {
                    break;
                }
                if let Some(n) = s.to_ascii_lowercase().strip_prefix("content-length:") {
                    size = n.trim().parse::<usize>().unwrap();
                }
            }
            if method == "POST" && octo {
                let mut bytes = vec![0; size];
                stream.read_exact(&mut bytes).unwrap();
                assert_eq!(
                    serde_json::from_slice::<Value>(&bytes).unwrap(),
                    json!({"command":"pause","action":"pause"})
                );
            }
            if method == "POST" && disconnect {
                break;
            }
            let (status, body) = match (method, octo) {
                ("GET", true) => ("200 OK", r#"{"state":"Printing"}"#),
                ("GET", false) => (
                    "200 OK",
                    r#"{"result":{"status":{"print_stats":{"state":"paused"}}}}"#,
                ),
                (_, true) => ("204 No Content", ""),
                _ => ("200 OK", r#"{"result":"ok"}"#),
            };
            write!(
                stream.get_mut(),
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let a = call(&id, json!({"command":if octo{"pause"}else{"resume"}}));
    g.call("print3d_control_v2", &a).unwrap();
    let out = done(&g, &a);
    worker.join().unwrap();
    assert_eq!(
        out["state"],
        if disconnect { "review" } else { "submitted" }
    );
    drop(g);
    let g = Gateway::open(Some(&tmp.path().join("station.json")), true).unwrap();
    assert_eq!(g.call("print3d_control_v2", &a).unwrap(), out);
    if disconnect {
        let next = call(&id, a["params"].clone());
        assert_eq!(
            g.call("print3d_control_v2", &next).unwrap_err().to_string(),
            "DEVICE_HELD"
        );
        g.release_held(a["request_id"].as_str().unwrap()).unwrap();
        assert_eq!(g.call("print3d_control_v2", &a).unwrap()["state"], "review");
    }
}
#[test]
fn octoprint_ack_and_replay() {
    http("octoprint", false);
}
#[test]
fn moonraker_ack_and_replay() {
    http("moonraker", false);
}
#[test]
fn ambiguous_ack_blocks_replay() {
    http("octoprint", true);
}

#[test]
fn dashboard_pause() {
    let (server, _tmp, g, id) = setup("ur_dashboard", "tcp");
    let worker = thread::spawn(move || {
        let mut s = BufReader::new(server.accept().unwrap().0);
        writeln!(s.get_mut(), "Connected: Universal Robots Dashboard Server").unwrap();
        for (cmd, reply) in [("programState", "PLAYING"), ("pause", "Pausing program")] {
            let mut line = String::new();
            s.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), cmd);
            writeln!(s.get_mut(), "{reply}").unwrap();
        }
    });
    let a = call(&id, json!({"command":"pause"}));
    g.call("arm_program_v2", &a).unwrap();
    assert_eq!(done(&g, &a)["state"], "submitted");
    worker.join().unwrap();
}

fn ros(arm: bool, bad_start: bool, cancel: bool) {
    let (server, _tmp, g, id) = setup(if arm { "ros_arm" } else { "nav2" }, "ws");
    let (sent, got) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        let mut ws = accept(server.accept().unwrap().0).unwrap();
        loop {
            let msg = ws.read().unwrap();
            let req: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            let mut reply = json!({"id":req["id"]});
            match req["op"].as_str().unwrap() {
                "call_service" => {
                    reply["op"] = "service_response".into();
                    reply["service"] = req["service"].clone();
                    reply["result"] = true.into();
                    reply["values"] = if req["service"] == "/rosapi/action_servers" {
                        json!({"action_servers":["/navigate_to_pose","/joint_trajectory_controller/follow_joint_trajectory"]})
                    } else {
                        json!({"type":if arm{"control_msgs/action/FollowJointTrajectory"}else{"nav2_msgs/action/NavigateToPose"}})
                    };
                }
                "subscribe" => {
                    let now = chrono::Utc::now();
                    reply["op"] = "publish".into();
                    reply["topic"] = req["topic"].clone();
                    reply["msg"] = json!({"header":{"stamp":{"sec":now.timestamp(),"nanosec":now.timestamp_subsec_nanos()}},"name":["joint_2","joint_1"],"position":[if bad_start{0.3}else{0.0},0.0]});
                }
                "unsubscribe" => continue,
                "send_action_goal" | "cancel_action_goal" => {
                    assert!(!bad_start);
                    if req["op"] == "send_action_goal" {
                        if arm {
                            assert_eq!(
                                req["args"]["trajectory"]["points"][0]["time_from_start"]["sec"],
                                4
                            );
                        } else {
                            assert_eq!(req["args"]["pose"]["header"]["frame_id"], "map");
                        }
                        if cancel {
                            sent.send(()).unwrap();
                            continue;
                        }
                    }
                    reply["action"] = req["action"].clone();
                    reply["op"] = "action_result".into();
                    reply["result"] = true.into();
                    reply["status"] = json!(if cancel { 5 } else { 4 });
                    reply["values"] = json!({"error_code":0});
                }
                _ => panic!("unexpected operation"),
            }
            ws.send(Message::Text(reply.to_string().into())).unwrap();
            if reply["op"] == "action_result" || bad_start && reply["op"] == "publish" {
                break;
            }
        }
    });
    let a = call(
        &id,
        if arm {
            json!({"trajectory":"inspect"})
        } else {
            json!({"destination":"dock"})
        },
    );
    g.call(
        if arm {
            "arm_trajectory_v2"
        } else {
            "mobile_navigate_v2"
        },
        &a,
    )
    .unwrap();
    if cancel {
        got.recv_timeout(std::time::Duration::from_secs(6)).unwrap();
        g.call("cancel_device_job", &json!({"request_id":a["request_id"]}))
            .unwrap();
    }
    let out = done(&g, &a);
    worker.join().unwrap();
    if bad_start {
        assert_eq!(out["evidence"], "START_POSE_MISMATCH");
    } else {
        assert_eq!(out["state"], if cancel { "cancelled" } else { "completed" });
    }
}
#[test]
fn nav2_goal() {
    ros(false, false, false);
}
#[test]
fn nav2_cancel() {
    ros(false, false, true);
}
#[test]
fn trajectory_goal() {
    ros(true, false, false);
}
#[test]
fn reject_unexpected_joints() {
    ros(true, true, false);
}

fn packet(s: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut byte = [0];
    s.read_exact(&mut byte).unwrap();
    let kind = byte[0];
    let mut size = 0;
    for i in 0..4 {
        s.read_exact(&mut byte).unwrap();
        size |= usize::from(byte[0] & 127) << (7 * i);
        if byte[0] < 128 {
            break;
        }
    }
    let mut data = vec![0; size];
    s.read_exact(&mut data).unwrap();
    (kind, data)
}
fn publish(s: &mut TcpStream, retained: bool, v: &Value) {
    let topic = b"uagv/v2/DemoMaker/DEMO1/state";
    let mut data = (topic.len() as u16).to_be_bytes().to_vec();
    data.extend(topic);
    data.extend(v.to_string().bytes());
    let mut header = vec![if retained { 0x31 } else { 0x30 }];
    let mut n = data.len();
    while n >= 128 {
        header.push(128 + (n % 128) as u8);
        n /= 128;
    }
    header.push(n as u8);
    header.extend(data);
    s.write_all(&header).unwrap();
}
#[test]
fn vda_pause_requires_fresh_state() {
    let (server, _tmp, g, id) = setup("vda5050", "mqtt");
    let worker = thread::spawn(move || {
        let mut s = server.accept().unwrap().0;
        s.set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        assert_eq!(packet(&mut s).0, 0x10);
        s.write_all(&[0x20, 2, 0, 0]).unwrap();
        let (kind, sub) = packet(&mut s);
        assert_eq!(kind, 0x82);
        assert_eq!(&sub[4..sub.len() - 1], b"uagv/v2/DemoMaker/DEMO1/state");
        s.write_all(&[0x90, 3, sub[0], sub[1], 0]).unwrap();
        let mut state = json!({"timestamp":chrono::Utc::now().to_rfc3339(),"version":"2.1.0","manufacturer":"DemoMaker","serialNumber":"DEMO1","driving":true,"paused":true,"operatingMode":"AUTOMATIC","safetyState":{"eStop":"NONE","fieldViolation":false},"actionStates":[]});
        publish(&mut s, true, &state);
        state["paused"] = false.into();
        publish(&mut s, false, &state);
        let (kind, body) = packet(&mut s);
        assert_eq!(kind, 0x30);
        let n = u16::from_be_bytes([body[0], body[1]]) as usize;
        assert_eq!(&body[2..2 + n], b"uagv/v2/DemoMaker/DEMO1/instantActions");
        let body: Value = serde_json::from_slice(&body[2 + n..]).unwrap();
        assert_eq!(body["actions"][0]["actionType"], "startPause");
        state["actionStates"] =
            json!([{"actionId":body["actions"][0]["actionId"],"actionStatus":"FINISHED"}]);
        state["driving"] = false.into();
        state["paused"] = true.into();
        publish(&mut s, false, &state);
        let _ = s.read(&mut [0]);
    });
    let a = call(&id, json!({"command":"pause"}));
    g.call("vehicle_pause_v2", &a).unwrap();
    let out = done(&g, &a);
    worker.join().unwrap();
    assert_eq!(out["state"], "completed");
}
