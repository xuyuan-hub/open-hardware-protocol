//! Private connection details are kept out of the capability descriptions.
use super::modbus::Register;
use crate::{now, station::fields, text};
use anyhow::{Result, bail, ensure};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    time::Duration,
};
use url::Url;

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Number,
    Boolean,
    String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Point {
    title: String,
    #[serde(rename = "type")]
    kind: Kind,
    unit: Option<String>,
    scale: Option<f64>,
    offset: Option<f64>,
    pub pointer: Option<String>,
    pub register: Option<Register>,
}
impl Point {
    fn check(&self, modbus: bool) -> Result<()> {
        ensure!(
            valid_label(&self.title, 100)
                && self.unit.as_deref().is_none_or(|s| valid_label(s, 32)),
            "INVALID_POINT"
        );
        if self.kind != Kind::Number {
            ensure!(
                self.scale.is_none() && self.offset.is_none() && self.unit.is_none(),
                "INVALID_CONVERSION"
            );
        }
        ensure!(self.scale != Some(0.0), "INVALID_CONVERSION");
        if modbus {
            ensure!(
                self.pointer.is_none() && self.kind != Kind::String,
                "INVALID_REGISTER"
            );
            self.register
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("MISSING_REGISTER"))?
                .validate(self.kind == Kind::Boolean)?;
        } else {
            let p = self
                .pointer
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("MISSING_POINTER"))?;
            ensure!(
                self.register.is_none()
                    && p.len() <= 256
                    && (p.is_empty() || p.starts_with('/'))
                    && !p.chars().any(char::is_control),
                "INVALID_POINTER"
            );
            let mut chars = p.chars();
            while let Some(c) = chars.next() {
                if c == '~' {
                    ensure!(matches!(chars.next(), Some('0' | '1')), "INVALID_POINTER");
                }
            }
        }
        Ok(())
    }
    fn facts(&self) -> Value {
        let kind = match self.kind {
            Kind::Number => "number",
            Kind::Boolean => "boolean",
            Kind::String => "string",
        };
        json!({"title":self.title,"type":kind,"unit":self.unit})
    }
    pub fn reading(&self, name: &str, raw: &Value) -> Result<Value> {
        let value = match self.kind {
            Kind::Number => {
                let v = raw
                    .as_f64()
                    .ok_or_else(|| anyhow::anyhow!("VALUE_MISMATCH"))?
                    * self.scale.unwrap_or(1.)
                    + self.offset.unwrap_or(0.);
                ensure!(v.is_finite(), "VALUE_MISMATCH");
                json!(v)
            }
            Kind::Boolean if raw.is_boolean() => raw.clone(),
            Kind::String if raw.as_str().is_some_and(|s| valid_label(s, 256)) => raw.clone(),
            _ => bail!("VALUE_MISMATCH"),
        };
        Ok(json!({"point":name,"value":value,"unit":self.unit,"received_at":now()}))
    }
}
fn valid_label(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Property {
    title: String,
    pub field: String,
    #[serde(rename = "type")]
    kind: String,
    unit: Option<String>,
    minimum: Option<serde_json::Number>,
    maximum: Option<serde_json::Number>,
    choices: Option<Vec<String>>,
}
impl Property {
    fn schema(&self) -> Result<Value> {
        ensure!(
            valid_label(&self.title, 100)
                && self.unit.as_deref().is_none_or(|s| valid_label(s, 32)),
            "INVALID_PROPERTY"
        );
        match self.kind.as_str() {
            "boolean"
                if self.choices.is_none()
                    && self.minimum.is_none()
                    && self.maximum.is_none()
                    && self.unit.is_none() =>
            {
                Ok(json!({"type":"boolean"}))
            }
            "string" if self.minimum.is_none() && self.maximum.is_none() && self.unit.is_none() => {
                let values = self
                    .choices
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("MISSING_CHOICES"))?;
                let mut seen = HashSet::new();
                ensure!(
                    (1..=64).contains(&values.len())
                        && values.iter().all(|v| valid_label(v, 64) && seen.insert(v)),
                    "INVALID_CHOICES"
                );
                Ok(json!({"type":"string","enum":values}))
            }
            "integer" | "number" if self.choices.is_none() => {
                let (Some(lo), Some(hi)) = (&self.minimum, &self.maximum) else {
                    bail!("MISSING_LIMITS")
                };
                ensure!(
                    lo.as_f64() <= hi.as_f64()
                        && (self.kind != "integer" || (lo.is_i64() && hi.is_i64())),
                    "INVALID_LIMITS"
                );
                Ok(json!({"type":self.kind,"minimum":lo,"maximum":hi}))
            }
            _ => bail!("INVALID_PROPERTY"),
        }
    }
}
pub(super) enum Transport {
    Http {
        read: Url,
        write: Option<Url>,
    },
    Mqtt {
        broker: Url,
        topic: String,
        command: Option<String>,
    },
    Tcp {
        endpoint: Url,
        unit: u8,
    },
    Rtu {
        unit: u8,
    },
}
pub(crate) struct Profile {
    pub(super) transport: Transport,
    pub(super) points: BTreeMap<String, Point>,
    pub(super) properties: BTreeMap<String, Property>,
    pub(super) wait: Duration,
    pub(super) read: bool,
    pub(super) write: bool,
}

fn endpoint(d: &Value, key: &str, schemes: &[&str]) -> Result<Url> {
    let u = Url::parse(&text(d, key)?).map_err(|_| anyhow::anyhow!("INVALID_ENDPOINT"))?;
    ensure!(
        schemes.contains(&u.scheme())
            && u.has_host()
            && u.port() != Some(0)
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none(),
        "INVALID_ENDPOINT"
    );
    if !matches!(u.scheme(), "http" | "https") {
        ensure!(matches!(u.path(), "" | "/"), "INVALID_ENDPOINT");
    }
    Ok(u)
}
fn topic(d: &Value, key: &str) -> Result<String> {
    let s = text(d, key)?;
    ensure!(
        valid_label(&s, 256) && !s.contains(['#', '+']) && !s.starts_with("$share/"),
        "INVALID_TOPIC"
    );
    Ok(s)
}
fn unit(d: &Value, rtu: bool) -> Result<u8> {
    let n = d["unit_id"]
        .as_u64()
        .ok_or_else(|| anyhow::anyhow!("INVALID_UNIT"))?;
    ensure!(
        if rtu {
            (1..=247).contains(&n)
        } else {
            n <= 255
        },
        "INVALID_UNIT"
    );
    Ok(n as u8)
}
impl Transport {
    fn parse(d: &Value) -> Result<Self> {
        let common = "category points timeout_ms";
        match text(d, "driver")?.as_str() {
            "http_json" => {
                fields(
                    d,
                    &format!("{common} endpoint"),
                    "token_env write_endpoint properties",
                    &["read", "set"],
                )?;
                let read = endpoint(d, "endpoint", &["http", "https"])?;
                let write = d
                    .get("write_endpoint")
                    .map(|_| endpoint(d, "write_endpoint", &["http", "https"]))
                    .transpose()?;
                ensure!(
                    write.as_ref().is_none_or(|w| w.origin() == read.origin()),
                    "CROSS_ORIGIN_WRITE"
                );
                Ok(Self::Http { read, write })
            }
            "mqtt_json" => {
                fields(
                    d,
                    &format!("{common} endpoint topic"),
                    "user_env password_env command_topic properties",
                    &["read", "set"],
                )?;
                ensure!(
                    d.get("user_env").is_some() == d.get("password_env").is_some(),
                    "INVALID_CREDENTIALS"
                );
                let mut broker = endpoint(d, "endpoint", &["mqtt", "mqtts"])?;
                let default_port = if broker.scheme() == "mqtts" {
                    8883
                } else {
                    1883
                };
                if broker.port().is_none() {
                    broker
                        .set_port(Some(default_port))
                        .map_err(|_| anyhow::anyhow!("INVALID_ENDPOINT"))?;
                }
                broker.set_path("");
                let command = d
                    .get("command_topic")
                    .map(|_| topic(d, "command_topic"))
                    .transpose()?;
                let topic = topic(d, "topic")?;
                ensure!(command.as_ref() != Some(&topic), "TOPIC_CONFLICT");
                Ok(Self::Mqtt {
                    broker,
                    topic,
                    command,
                })
            }
            "modbus_tcp" => {
                fields(d, &format!("{common} endpoint unit_id"), "", &["read"])?;
                Ok(Self::Tcp {
                    endpoint: endpoint(d, "endpoint", &["tcp"])?,
                    unit: unit(d, false)?,
                })
            }
            "modbus_rtu" => {
                fields(
                    d,
                    &format!("{common} port_env baudrate parity stop_bits unit_id"),
                    "",
                    &["read"],
                )?;
                ensure!(
                    d["baudrate"]
                        .as_u64()
                        .is_some_and(|x| (300..=1_000_000).contains(&x))
                        && matches!(d["parity"].as_str(), Some("even" | "odd" | "none"))
                        && matches!(d["stop_bits"].as_u64(), Some(1 | 2)),
                    "INVALID_SERIAL"
                );
                Ok(Self::Rtu {
                    unit: unit(d, true)?,
                })
            }
            _ => bail!("UNKNOWN_DRIVER"),
        }
    }
}

impl Profile {
    pub(crate) fn register(
        d: &Value,
        bindings: &mut Vec<Value>,
        ports: &mut HashSet<String>,
    ) -> Result<Self> {
        let transport = Transport::parse(d)?;
        static NAME: std::sync::LazyLock<Regex> =
            std::sync::LazyLock::new(|| Regex::new("^[a-z][a-z0-9_]{0,47}$").unwrap());
        static CATEGORY: std::sync::LazyLock<Regex> =
            std::sync::LazyLock::new(|| Regex::new("^[a-z][a-z0-9_]{0,39}$").unwrap());
        ensure!(CATEGORY.is_match(&text(d, "category")?), "INVALID_CATEGORY");
        let wait = d["timeout_ms"]
            .as_u64()
            .filter(|n| (100..=30000).contains(n))
            .ok_or_else(|| anyhow::anyhow!("INVALID_TIMEOUT"))?;
        let permit = d["permit"].as_array().unwrap();
        let read = permit.contains(&json!("read"));
        let write = permit.contains(&json!("set"));
        let points: BTreeMap<String, Point> = serde_json::from_value(d["points"].clone())
            .map_err(|_| anyhow::anyhow!("INVALID_POINT"))?;
        ensure!((1..=256).contains(&points.len()), "INVALID_POINTS");
        let properties: BTreeMap<String, Property> =
            serde_json::from_value(d.get("properties").cloned().unwrap_or_else(|| json!({})))
                .map_err(|_| anyhow::anyhow!("INVALID_PROPERTY"))?;
        let (identity, sink) = match &transport {
            Transport::Http { read, write } => (
                format!("http:{read}"),
                write.as_ref().map(|u| format!("post:{u}")),
            ),
            Transport::Mqtt {
                broker,
                topic,
                command,
            } => (
                format!("mqtt:{broker}:{topic}"),
                command.as_ref().map(|s| format!("publish:{broker}:{s}")),
            ),
            Transport::Tcp { endpoint, unit } => (
                format!(
                    "tcp:{}:{}:{unit}",
                    endpoint.host_str().unwrap(),
                    endpoint.port().unwrap_or(502)
                ),
                None,
            ),
            Transport::Rtu { unit } => (format!("rtu:{}:{unit}", text(d, "port_env")?), None),
        };
        ensure!(ports.insert(identity), "DUPLICATE_ENDPOINT");
        ensure!(
            properties.len() <= 64
                && properties.is_empty() == sink.is_none()
                && (!write || !properties.is_empty()),
            "INVALID_WRITE_MAPPING"
        );
        let mut facts = json!({});
        for (key, p) in &points {
            ensure!(NAME.is_match(key), "INVALID_POINT_NAME");
            p.check(matches!(
                transport,
                Transport::Tcp { .. } | Transport::Rtu { .. }
            ))?;
            facts[key] = p.facts();
        }
        if read {
            bindings.push(json!({"name":"telemetry_read_v2","inputConstraints":{"properties":{"point":{"enum":points.keys().collect::<Vec<_>>()}}},"facts":{"points":facts}}));
        }
        let mut options = vec![];
        let mut definitions = json!({});
        static FIELD: std::sync::LazyLock<Regex> =
            std::sync::LazyLock::new(|| Regex::new("^[a-zA-Z][a-zA-Z0-9_.-]{0,63}$").unwrap());
        for (key, p) in &properties {
            ensure!(
                NAME.is_match(key) && FIELD.is_match(&p.field),
                "INVALID_PROPERTY_NAME"
            );
            ensure!(
                ports.insert(format!("{}:{}", sink.as_ref().unwrap(), p.field)),
                "DUPLICATE_FIELD"
            );
            let schema = p.schema()?;
            options.push(json!({"properties":{"property":{"const":key},"value":schema}}));
            definitions[key] = json!({"title":p.title,"unit":p.unit,"valueSchema":schema});
        }
        if write {
            bindings.push(json!({"name":"property_set_v2","inputConstraints":{"oneOf":options},"facts":{"properties":definitions}}));
        }
        Ok(Self {
            transport,
            points,
            properties,
            wait: Duration::from_millis(wait),
            read,
            write,
        })
    }
    pub fn connection(&self) -> &'static str {
        match self.transport {
            Transport::Http { .. } => "HTTP JSON",
            Transport::Mqtt { .. } => "MQTT 3.1.1 / JSON",
            Transport::Tcp { .. } => "Modbus TCP",
            Transport::Rtu { .. } => "Modbus RTU",
        }
    }
}
