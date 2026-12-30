use super::Job;
use crate::{binding, now, text};
use anyhow::{Result, bail, ensure};
use rumqttc::{Client, Event, Incoming, MqttOptions, QoS, Transport};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use url::Url;

fn valid(d: &Value, s: &Value) -> bool {
    let Some(t) = s["timestamp"]
        .as_str()
        .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
    else {
        return false;
    };
    let age = chrono::Utc::now().timestamp_millis() - t.timestamp_millis();
    (-1000..=35000).contains(&age)
        && s["version"] == "2.1.0"
        && s["serialNumber"] == d["serial"]
        && s["manufacturer"] == d["manufacturer"]
        && s["driving"].is_boolean()
        && s["actionStates"].is_array()
}
pub fn exchange(d: &Value, mut job: Option<&mut Job>) -> Result<Value> {
    let u = Url::parse(&text(d, "endpoint")?)?;
    let tls = u.scheme() == "mqtts";
    let name = format!("ohp-{}", &uuid::Uuid::new_v4().simple().to_string()[..16]);
    let mut opts = MqttOptions::new(
        name,
        u.host_str().unwrap(),
        u.port().unwrap_or(if tls { 8883 } else { 1883 }),
    );
    if tls {
        opts.set_transport(Transport::tls_with_default_config());
    }
    if d.get("user_env").is_some() {
        opts.set_credentials(binding(d, "user_env")?, binding(d, "password_env")?);
    }
    let base = format!(
        "uagv/v2/{}/{}/",
        text(d, "manufacturer")?,
        text(d, "serial")?
    );
    let topic = format!("{base}state");
    let target = format!("{base}instantActions");
    let (client, mut conn) = Client::new(opts, 10);
    client.subscribe(&topic, QoS::AtMostOnce)?;
    let mut until = Instant::now() + Duration::from_secs(35);
    let mut command_stamp = String::new();
    while Instant::now() < until {
        let msg = match conn.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(Ok(Event::Incoming(Incoming::Publish(p)))) if !p.retain && p.topic == topic => p,
            Ok(Ok(_)) => continue,
            _ => break,
        };
        let Ok(s) = serde_json::from_slice::<Value>(&msg.payload) else {
            continue;
        };
        if !valid(d, &s) {
            continue;
        }
        let Some(job) = job.as_deref_mut() else {
            return Ok(
                json!({"timestamp":s["timestamp"],"driving":s["driving"],"paused":s["paused"],"operatingMode":s["operatingMode"]}),
            );
        };
        let id = &job.args["request_id"];
        if !job.sent {
            ensure!(
                s["operatingMode"] == "AUTOMATIC"
                    && s["paused"] == false
                    && s["safetyState"]["eStop"] == "NONE"
                    && s["safetyState"]["fieldViolation"] == false,
                "NOT_READY"
            );
            ensure!(
                !s["actionStates"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|a| a["actionId"] == *id),
                "ACTION_ID_REUSED"
            );
            let header = job.gateway.log.next_header(&target)?;
            command_stamp = now();
            let body = json!({"headerId":header,"timestamp":command_stamp,"version":"2.1.0","serialNumber":d["serial"],"manufacturer":d["manufacturer"],
                "actions":[{"actionId":id,"actionType":"startPause","blockingType":"HARD"}]});
            job.sent = true;
            client.publish(&target, QoS::AtMostOnce, false, body.to_string())?;
            until = Instant::now() + Duration::from_secs(35);
        } else {
            if chrono::DateTime::parse_from_rfc3339(&text(&s, "timestamp")?)?.timestamp_millis()
                + 1000
                < chrono::DateTime::parse_from_rfc3339(&command_stamp)?.timestamp_millis()
            {
                continue;
            }
            for a in s["actionStates"].as_array().unwrap() {
                if a["actionId"] != *id {
                    continue;
                }
                if a["actionStatus"] == "FAILED" {
                    job.sent = false;
                    bail!("DEVICE_REJECTED");
                }
                if a["actionStatus"] == "FINISHED" && s["paused"] == true && s["driving"] == false {
                    return Ok(json!({"command":"pause","accepted":true}));
                }
            }
        }
    }
    if job.is_some_and(|j| j.sent) {
        bail!("UNCONFIRMED")
    }
    bail!("NO_FRESH_STATE")
}
