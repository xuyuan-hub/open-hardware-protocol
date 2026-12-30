use super::{Job, basic};
use crate::{binding, text};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::ErrorKind,
    net::TcpStream,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use tungstenite::{
    Error, Message, WebSocket, client::IntoClientRequest, protocol::WebSocketConfig,
    stream::MaybeTlsStream,
};
use url::Url;
type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

fn socket(d: &Value) -> Result<Socket> {
    let addr = text(d, "endpoint")?;
    let url = Url::parse(&addr)?;
    let conn = basic::connect(&url, if url.scheme() == "wss" { 443 } else { 80 })?;
    let mut request = addr.into_client_request()?;
    if d.get("key_env").is_some() {
        request.headers_mut().insert(
            "Authorization",
            format!("Bearer {}", binding(d, "key_env")?).parse()?,
        );
    }
    let cfg = WebSocketConfig::default()
        .max_message_size(Some(1024 * 1024))
        .max_frame_size(Some(1024 * 1024));
    let (ws, _) = tungstenite::client_tls_with_config(request, conn, Some(cfg), None)
        .map_err(|_| anyhow::anyhow!("WEBSOCKET_FAILED"))?;
    let stream = match ws.get_ref() {
        MaybeTlsStream::Plain(s) => s,
        MaybeTlsStream::Rustls(t) => t.get_ref(),
        _ => bail!("INVALID_TRANSPORT"),
    };
    stream.set_read_timeout(Some(Duration::from_millis(250)))?;
    Ok(ws)
}
fn send(ws: &mut Socket, body: Value) -> Result<()> {
    ws.send(Message::Text(body.to_string().into()))?;
    Ok(())
}
fn receive(ws: &mut Socket, end: Instant) -> Result<Option<Value>> {
    ensure!(Instant::now() < end, "ACTION_TIMEOUT");
    match ws.read() {
        Ok(Message::Text(s)) => Ok(Some(serde_json::from_str(&s)?)),
        Ok(Message::Close(_)) => bail!("DISCONNECTED"),
        Ok(_) => Ok(None),
        Err(Error::Io(e)) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}
fn service(ws: &mut Socket, end: Instant, path: &str, args: Value) -> Result<Value> {
    let uid = uuid::Uuid::new_v4().to_string();
    send(
        ws,
        json!({"op":"call_service","id":uid,"service":path,"args":args}),
    )?;
    loop {
        if let Some(msg) = receive(ws, end)?
            && msg["id"] == uid
            && msg["service"] == path
            && msg["op"] == "service_response"
        {
            ensure!(msg["result"] == true, "ROSAPI_UNAVAILABLE");
            return Ok(msg["values"].clone());
        }
    }
}
fn near_start(d: &Value, p: &Value, m: &Value) -> Result<()> {
    let names = m["name"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("INVALID_JOINTS"))?;
    let values = m["position"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("INVALID_JOINTS"))?;
    let t = &m["header"]["stamp"];
    let sec = t["sec"]
        .as_u64()
        .ok_or_else(|| anyhow::anyhow!("INVALID_STAMP"))?;
    let ns = t["nanosec"]
        .as_u64()
        .filter(|n| *n < 1_000_000_000)
        .ok_or_else(|| anyhow::anyhow!("INVALID_STAMP"))?;
    let age = chrono::Utc::now().timestamp_millis() as f64 / 1000. - sec as f64 - ns as f64 * 1e-9;
    ensure!(
        (-0.1..=1.).contains(&age) && names.len() == values.len(),
        "STALE_JOINTS"
    );
    let mut seen = std::collections::HashSet::new();
    ensure!(
        names
            .iter()
            .all(|n| n.as_str().is_some_and(|s| seen.insert(s))),
        "INVALID_JOINTS"
    );
    for (joint, want) in d["joints"]
        .as_array()
        .unwrap()
        .iter()
        .zip(p["start_rad"].as_array().unwrap())
    {
        let actual = names
            .iter()
            .position(|v| v == joint)
            .and_then(|i| values[i].as_f64());
        ensure!(
            actual.is_some_and(|x| (x - want.as_f64().unwrap()).abs() <= 0.02),
            "START_POSE_MISMATCH"
        );
    }
    Ok(())
}
fn goal(d: &Value, p: &Value) -> Value {
    if d["driver"] == "nav2" {
        let half = p["yaw_rad"].as_f64().unwrap() / 2.;
        return json!({"pose":{"header":{"frame_id":"map"},"pose":{"position":{"x":p["x_m"],"y":p["y_m"],"z":0.0},"orientation":{"x":0.0,"y":0.0,"z":half.sin(),"w":half.cos()}}}});
    }
    let points:Vec<_>=p["points"].as_array().unwrap().iter().map(|point|{
        let ms=point["after_ms"].as_u64().unwrap();
        json!({"positions":point["positions_rad"],"time_from_start":{"sec":ms/1000,"nanosec":ms%1000*1_000_000}})
    }).collect();
    json!({"trajectory":{"joint_names":d["joints"],"points":points}})
}

pub fn run(d: &Value, job: Option<&mut Job>) -> Result<Value> {
    let mut ws = socket(d)?;
    let end = Instant::now() + Duration::from_secs(12);
    let action = &d["action"];
    let arm = d["driver"] == "ros_arm";
    let expected = if arm {
        "control_msgs/action/FollowJointTrajectory"
    } else {
        "nav2_msgs/action/NavigateToPose"
    };
    let available = service(&mut ws, end, "/rosapi/action_servers", json!({}))?;
    ensure!(
        available["action_servers"]
            .as_array()
            .is_some_and(|a| a.contains(action)),
        "NO_ACTION_SERVER"
    );
    let kind = service(
        &mut ws,
        end,
        "/rosapi/action_type",
        json!({"action":action}),
    )?;
    ensure!(
        kind["type"] == expected || kind["type"] == expected.replace("/action/", "/"),
        "ACTION_TYPE_MISMATCH"
    );
    let Some(job) = job else {
        return Ok(
            json!({"action_type":expected,"controller_visible":true,"physical_ready_verified":false}),
        );
    };
    let rid = &job.args["request_id"];
    let params = &job.args["params"];
    let preset = &d["presets"][text(params, if arm { "trajectory" } else { "destination" })?];
    if arm {
        let topic = &d["joint_topic"];
        send(
            &mut ws,
            json!({"op":"subscribe","id":"start","topic":topic,"type":"sensor_msgs/msg/JointState","qos":{"reliability":"best_effort","durability":"volatile","depth":1,"history":"keep_last"}}),
        )?;
        loop {
            if let Some(m) = receive(&mut ws, end)?
                && m["op"] == "publish"
                && m["topic"] == *topic
            {
                near_start(d, preset, &m["msg"])?;
                send(
                    &mut ws,
                    json!({"op":"unsubscribe","id":"start","topic":topic}),
                )?;
                break;
            }
        }
    }
    if job.cancel.load(Ordering::Acquire) {
        return Ok(json!({"state":"cancelled","evidence":"not_dispatched","result":null}));
    }
    job.sent = true;
    send(
        &mut ws,
        json!({"op":"send_action_goal","action":action,"action_type":expected,"id":rid,"args":goal(d,preset),"feedback":true}),
    )?;
    let until = Instant::now() + Duration::from_secs(300);
    let mut requested = false;
    loop {
        if !requested && job.cancel.load(Ordering::Acquire) {
            send(
                &mut ws,
                json!({"op":"cancel_action_goal","action":action,"id":rid}),
            )?;
            requested = true;
        }
        let Some(m) = receive(&mut ws, until)? else {
            continue;
        };
        if m["id"] != *rid || m["action"] != *action || m["op"] != "action_result" {
            continue;
        }
        let error = &m["values"]["error_code"];
        ensure!(
            m["result"] == true && ((!arm && error.is_null()) || error.as_i64().is_some()),
            "UNCONFIRMED"
        );
        let state = match m["status"].as_i64() {
            Some(4) if error.is_null() || *error == 0 => "completed",
            Some(5) => "cancelled",
            Some(4 | 6) => "failed",
            _ => bail!("UNCONFIRMED"),
        };
        let mut result = params.clone();
        result["error_code"] = error.clone();
        result["goal_status"] = m["status"].clone();
        return Ok(json!({"state":state,"evidence":"action_result","result":result}));
    }
}
