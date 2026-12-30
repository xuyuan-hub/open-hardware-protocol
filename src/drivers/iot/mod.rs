//! Small typed profiles turn private wire addresses into public, named points.
mod modbus;
mod profile;
use super::{Job, basic};
use crate::{binding, text};
use anyhow::{Result, bail, ensure};
pub(crate) use profile::Profile;
use profile::Transport;
use reqwest::blocking::RequestBuilder;
use rumqttc::{
    Client, Event, Incoming, MqttOptions, Outgoing, QoS, SubscribeReasonCode,
    Transport as MqttTransport,
};
use serde_json::{Value, json};
use std::{
    io::Read,
    time::{Duration, Instant},
};
use url::Url;

const MAX_PAYLOAD: usize = 1024 * 1024;

fn request(d: &Value, url: &Url, post: bool, wait: Duration) -> Result<RequestBuilder> {
    let c = basic::http_client()?;
    let mut req = if post {
        c.post(url.clone())
    } else {
        c.get(url.clone())
    }
    .timeout(wait);
    if d.get("token_env").is_some() {
        req = req.bearer_auth(binding(d, "token_env")?);
    }
    Ok(req)
}
fn http_read(d: &Value, url: &Url, wait: Duration) -> Result<Value> {
    let reply = request(d, url, false, wait)?
        .send()
        .map_err(|_| anyhow::anyhow!("HTTP_UNAVAILABLE"))?;
    ensure!(reply.status().is_success(), "HTTP_REJECTED");
    let mut buf = vec![];
    reply.take(MAX_PAYLOAD as u64 + 1).read_to_end(&mut buf)?;
    ensure!(buf.len() <= MAX_PAYLOAD, "PAYLOAD_TOO_LARGE");
    serde_json::from_slice(&buf).map_err(|_| anyhow::anyhow!("INVALID_RESPONSE"))
}
pub(super) fn mqtt_options(d: &Value, u: &Url) -> Result<MqttOptions> {
    let tls = u.scheme() == "mqtts";
    let client_id = format!("ohp-{}", &uuid::Uuid::new_v4().simple().to_string()[..16]);
    let mut opts = MqttOptions::new(
        client_id,
        basic::hostname(u)?,
        u.port().unwrap_or(if tls { 8883 } else { 1883 }),
    );
    opts.set_clean_session(true);
    if tls {
        opts.set_transport(MqttTransport::tls_with_default_config());
    }
    if d.get("user_env").is_some() {
        opts.set_credentials(binding(d, "user_env")?, binding(d, "password_env")?);
    }
    Ok(opts)
}
fn mqtt(d: &Value, url: &Url) -> Result<(Client, rumqttc::Connection)> {
    let mut opts = mqtt_options(d, url)?;
    opts.set_max_packet_size(MAX_PAYLOAD, 65536);
    Ok(Client::new(opts, 8))
}
fn event(c: &mut rumqttc::Connection, end: Instant) -> Result<Event> {
    let left = end
        .checked_duration_since(Instant::now())
        .ok_or_else(|| anyhow::anyhow!("TIMEOUT"))?;
    c.recv_timeout(left)
        .map_err(|_| anyhow::anyhow!("TIMEOUT"))?
        .map_err(|_| anyhow::anyhow!("MQTT_DISCONNECTED"))
}
fn mqtt_read(d: &Value, url: &Url, topic: &str, wait: Duration) -> Result<Value> {
    let end = Instant::now() + wait;
    let (client, mut conn) = mqtt(d, url)?;
    client.subscribe(topic, QoS::AtMostOnce)?;
    let mut accepted = false;
    loop {
        match event(&mut conn, end)? {
            Event::Incoming(Incoming::SubAck(a)) => {
                ensure!(
                    matches!(a.return_codes.as_slice(), [SubscribeReasonCode::Success(_)]),
                    "SUBSCRIPTION_REJECTED"
                );
                accepted = true;
            }
            Event::Incoming(Incoming::Publish(p)) if accepted && !p.retain && p.topic == topic => {
                return serde_json::from_slice(&p.payload)
                    .map_err(|_| anyhow::anyhow!("INVALID_RESPONSE"));
            }
            _ => (),
        }
    }
}
fn mqtt_write(
    d: &Value,
    url: &Url,
    topic: &str,
    payload: &Value,
    wait: Duration,
    sent: &mut bool,
) -> Result<()> {
    let end = Instant::now() + wait;
    let (client, mut conn) = mqtt(d, url)?;
    let mut pending = None;
    loop {
        // Stop on connection loss. A second transmission is never scheduled by this gateway.
        match event(&mut conn, end)? {
            Event::Incoming(Incoming::ConnAck(_)) if !*sent => {
                client.publish(topic, QoS::AtLeastOnce, false, payload.to_string())?;
                *sent = true;
            }
            Event::Outgoing(Outgoing::Publish(id)) if *sent && id != 0 => pending = Some(id),
            Event::Incoming(Incoming::PubAck(ack)) if pending == Some(ack.pkid) => return Ok(()),
            _ => (),
        }
    }
}

impl Profile {
    pub(crate) fn read_point(&self, d: &Value, name: &str) -> Result<(Value, &'static str)> {
        ensure!(self.read, "NOT_BOUND");
        let point = self
            .points
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("UNKNOWN_POINT"))?;
        let (data, evidence) = match &self.transport {
            Transport::Http { read, .. } => (http_read(d, read, self.wait)?, "http_json"),
            Transport::Mqtt { broker, topic, .. } => {
                (mqtt_read(d, broker, topic, self.wait)?, "mqtt_live")
            }
            Transport::Tcp { endpoint, unit } => (
                modbus::tcp(endpoint, *unit, point.register.as_ref().unwrap(), self.wait)?,
                "modbus_tcp_response",
            ),
            Transport::Rtu { unit } => (
                modbus::rtu(d, *unit, point.register.as_ref().unwrap(), self.wait)?,
                "modbus_rtu_response",
            ),
        };
        let value = if let Some(path) = &point.pointer {
            data.pointer(path)
                .ok_or_else(|| anyhow::anyhow!("MISSING_VALUE"))?
        } else {
            &data
        };
        Ok((point.reading(name, value)?, evidence))
    }
    pub(crate) fn probe(&self, d: &Value) -> Result<Value> {
        let key = self.points.keys().next().unwrap();
        let (_, evidence) = self.read_point(d, key)?;
        Ok(json!({"checked_point":key,"evidence":evidence,"write_verified":false}))
    }
    pub(crate) fn simulated_reading(&self, id: &str, name: &str) -> Result<Value> {
        static SAMPLES: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
            serde_json::from_str(include_str!("../../../examples/iot-samples.json"))
                .expect("validated example JSON")
        });
        self.points
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("UNKNOWN_POINT"))?
            .reading(name, &SAMPLES[id][name])
    }
    pub(crate) fn set(
        &self,
        d: &Value,
        job: &mut Job,
    ) -> Result<(&'static str, &'static str, Value)> {
        ensure!(self.write, "CONTROL_DISABLED");
        let params = &job.args["params"];
        let name = text(params, "property")?;
        let p = self
            .properties
            .get(&name)
            .ok_or_else(|| anyhow::anyhow!("UNKNOWN_PROPERTY"))?;
        let body = json!({(&p.field):params["value"]});
        let evidence = match &self.transport {
            Transport::Http {
                write: Some(url), ..
            } => {
                let req = request(d, url, true, self.wait)?
                    .header("Idempotency-Key", text(job.args, "request_id")?)
                    .json(&body)
                    .build()?;
                let client = basic::http_client()?;
                job.sent = true;
                let res = client
                    .execute(req)
                    .map_err(|_| anyhow::anyhow!("UNCONFIRMED"))?;
                ensure!(res.status().is_success(), "UNCONFIRMED");
                "http_accepted"
            }
            Transport::Mqtt {
                broker,
                command: Some(topic),
                ..
            } => {
                mqtt_write(d, broker, topic, &body, self.wait, &mut job.sent)?;
                "mqtt_puback"
            }
            _ => bail!("CONTROL_DISABLED"),
        };
        Ok((
            "submitted",
            evidence,
            json!({"property":name,"requested":params["value"],"confirmed":false}),
        ))
    }
}
