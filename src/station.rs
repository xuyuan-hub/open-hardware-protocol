use crate::{PROTOCOL, catalog::validate, drivers::iot::Profile, text};
use anyhow::{Result, bail, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use url::Url;

pub fn devices(c: &Value) -> Result<Vec<Value>> {
    ensure!(c["protocol"] == PROTOCOL, "PROTOCOL_MISMATCH");
    ensure!(
        c.as_object().is_some_and(|o| o.len() == 2),
        "INVALID_CONFIG"
    );
    let list = c["devices"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("INVALID_CONFIG"))?;
    ensure!(!list.is_empty(), "EMPTY_CONFIG");
    Ok(list.clone())
}
fn number(v: &Value, min: u64, max: u64) -> Result<u64> {
    v.as_u64()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| anyhow::anyhow!("INVALID_RANGE"))
}
pub(crate) fn fields(d: &Value, required: &str, optional: &str, allow: &[&str]) -> Result<()> {
    let common = if d["driver"] == "label_pool" {
        "driver permit revision title location target_id"
    } else {
        "driver permit revision title location target_id manufacturer model station_id"
    };
    let names = format!("{common} {required}");
    ensure!(
        names.split_whitespace().all(|k| d.get(k).is_some()),
        "MISSING_FIELD"
    );
    static ENV: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new("^[A-Z_][A-Z_0-9]{0,99}$").unwrap());
    for (k, v) in d.as_object().unwrap() {
        ensure!(
            names
                .split_whitespace()
                .chain(optional.split_whitespace())
                .any(|s| s == k),
            "UNKNOWN_FIELD"
        );
        if k.ends_with("_env") {
            ensure!(
                v.as_str().is_some_and(|s| ENV.is_match(s)),
                "INVALID_ENV_NAME"
            );
        }
    }
    let mut seen = HashSet::new();
    for item in d["permit"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("INVALID_PERMIT"))?
    {
        let s = item
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("INVALID_PERMIT"))?;
        ensure!(
            seen.insert(s) && (allow.is_empty() || allow.contains(&s)),
            "INVALID_PERMIT"
        );
    }
    Ok(())
}
fn bind(cap: &str, properties: Value, facts: Value) -> Value {
    json!({"name":cap,"inputConstraints":{"properties":properties},"facts":facts})
}
fn ros_presets(d: &Value, arm: bool) -> Result<()> {
    let topic = Regex::new("^(/[A-Za-z_][A-Za-z0-9_]*)+$")?;
    ensure!(topic.is_match(&text(d, "action")?), "INVALID_ACTION");
    let presets = d["presets"]
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("INVALID_PRESETS"))?;
    ensure!(
        d["permit"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| presets.contains_key(p.as_str().unwrap())),
        "UNKNOWN_PRESET"
    );
    let mut count = 0;
    if arm {
        ensure!(topic.is_match(&text(d, "joint_topic")?), "INVALID_TOPIC");
        let joints = d["joints"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("INVALID_JOINTS"))?;
        let mut names = HashSet::new();
        ensure!(
            !joints.is_empty()
                && joints
                    .iter()
                    .all(|v| v.as_str().is_some_and(|n| !n.is_empty() && names.insert(n))),
            "INVALID_JOINTS"
        );
        count = joints.len();
    }
    let valid = |v: &Value| {
        v.as_array()
            .is_some_and(|a| a.len() == count && a.iter().all(Value::is_number))
    };
    for p in presets.values() {
        if arm {
            ensure!(valid(&p["start_rad"]), "INVALID_START");
            let mut time = 0;
            for pt in p["points"]
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("INVALID_PATH"))?
            {
                time = number(&pt["after_ms"], time + 1, 240000)?;
                ensure!(valid(&pt["positions_rad"]), "INVALID_PATH");
            }
            ensure!(time > 0, "EMPTY_PATH");
        } else {
            ensure!(
                ["x_m", "y_m", "yaw_rad"].iter().all(|k| p[*k].is_number()),
                "INVALID_POSE"
            );
        }
    }
    Ok(())
}
fn remote(
    d: &Value,
    kind: &str,
    caps: &BTreeMap<String, Value>,
    bindings: &mut Vec<Value>,
) -> Result<(&'static str, &'static str)> {
    let (category, conn, cap, schemes, required, optional) = match kind {
        "octoprint" => (
            "printer_3d",
            "OctoPrint HTTP",
            "print3d_control_v2",
            "http https",
            "endpoint",
            "key_env",
        ),
        "moonraker" => (
            "printer_3d",
            "Moonraker HTTP",
            "print3d_control_v2",
            "http https",
            "endpoint",
            "key_env",
        ),
        "ur_dashboard" => (
            "robot_arm",
            "UR Dashboard TCP",
            "arm_program_v2",
            "tcp",
            "endpoint",
            "",
        ),
        "nav2" => (
            "mobile_robot",
            "ROS 2 Nav2 / rosbridge",
            "mobile_navigate_v2",
            "ws wss",
            "endpoint action presets",
            "key_env",
        ),
        "ros_arm" => (
            "robot_arm",
            "ROS 2 JointTrajectory / rosbridge",
            "arm_trajectory_v2",
            "ws wss",
            "endpoint action presets joint_topic joints",
            "key_env",
        ),
        "vda5050" => (
            "mobile_robot",
            "VDA 5050 2.1.0 / MQTT",
            "vehicle_pause_v2",
            "mqtt mqtts",
            "endpoint serial",
            "user_env password_env",
        ),
        _ => bail!("UNSUPPORTED_DRIVER"),
    };
    fields(d, required, optional, &[])?;
    let u = Url::parse(&text(d, "endpoint")?)?;
    ensure!(
        schemes.split_whitespace().any(|s| s == u.scheme())
            && u.has_host()
            && u.port() != Some(0)
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none(),
        "INVALID_ENDPOINT"
    );
    if matches!(kind, "ur_dashboard" | "vda5050") {
        ensure!(matches!(u.path(), "" | "/"), "INVALID_ENDPOINT");
    }
    if kind == "vda5050" {
        let seg = Regex::new("^[a-zA-Z0-9_.-]{1,128}$")?;
        ensure!(
            seg.is_match(&text(d, "serial")?)
                && seg.is_match(&text(d, "manufacturer")?)
                && d.get("user_env").is_some() == d.get("password_env").is_some(),
            "INVALID_BROKER"
        );
    }
    if matches!(kind, "nav2" | "ros_arm") {
        ros_presets(d, kind == "ros_arm")?;
    }
    let schema = &caps[cap]["inputSchema"];
    let key = schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap();
    for p in d["permit"].as_array().unwrap() {
        validate(schema, &json!({(key):p}))?;
    }
    if d["permit"] != json!([]) {
        bindings.push(bind(cap, json!({(key):{"enum":d["permit"]}}), json!({})));
    }
    Ok((category, conn))
}

pub fn register(
    list: &[Value],
    caps: &BTreeMap<String, Value>,
    profiles: &mut BTreeMap<String, Profile>,
) -> Result<Vec<Value>> {
    let mut entries = vec![];
    let mut ports = HashSet::new();
    let mut numbers = HashSet::new();
    let media = Regex::new("^[A-Za-z0-9_.-]{1,128}$")?;
    let preset = Regex::new("^[A-Za-z0-9_-]{1,48}$")?;
    // A shared RTU trunk may have several node addresses, but only one line configuration.
    let mut buses = BTreeMap::new();
    for d in list {
        let kind = text(d, "driver")?;
        let mut bindings = vec![];
        let pool = kind == "label_pool";
        let permit = &d["permit"];
        let active = permit != &json!([]);
        let mut e = json!({"protocol":PROTOCOL,"target_kind":if pool{"pool"}else{"device"}});
        for key in [
            "target_id",
            "title",
            "revision",
            "location",
            "station_id",
            "manufacturer",
            "model",
            "via_pool",
        ] {
            if let Some(v) = d.get(key) {
                e[key] = v.clone();
            }
        }
        let (category, conn, desc) = match kind.as_str() {
            "label_pool" => {
                fields(d, "max_labels", "", &["print"])?;
                number(&d["max_labels"], 1, 22000)?;
                let members:Vec<_>=list.iter().filter(|p|p["via_pool"]==d["target_id"]).map(|p|
                json!({"target_id":p["target_id"],"printer_number":p["printer_number"],"paper":p["paper"],"enabled":p["permit"]==json!(["print"])})).collect();
                ensure!(active && !members.is_empty(), "EMPTY_POOL");
                bindings.push(bind(
                    "label_print_v2",
                    json!({"codes":{"maxItems":d["max_labels"]}}),
                    json!({"members":members,"routing":"width_mm + feed_mm"}),
                ));
                ("label_printer", "", "按纸宽和走纸长度派单".to_string())
            }
            "adapter" => {
                let cap = &d["capability"];
                let operation = if cap["mode"] == "query" {
                    "read"
                } else {
                    "execute"
                };
                fields(d, "program_env capability timeout_ms", "", &[operation])?;
                number(&d["timeout_ms"], 100, 30000)?;
                if active {
                    bindings.push(bind(&text(cap, "name")?, json!({}), json!({})));
                }
                ("instrument", "local adapter", text(cap, "description")?)
            }
            "pdf_printer" => {
                fields(d, "queue_env paper", "hardware_id", &["print"])?;
                let paper = &d["paper"];
                validate(
                    &caps["document_print_v2"]["inputSchema"]["properties"]["paper"],
                    paper,
                )?;
                if let Some(id) = d.get("hardware_id") {
                    ensure!(
                        id.as_str()
                            .is_some_and(ohp_discovery::identity::is_hardware_id),
                        "INVALID_IDENTITY"
                    );
                }
                if active {
                    bindings.push(bind(
                        "document_print_v2",
                        json!({"paper":{"const":paper}}),
                        json!({"paper":paper}),
                    ));
                }
                (
                    "printer",
                    if cfg!(windows) { "Windows GDI" } else { "CUPS" },
                    "打印已排版的 PDF".to_owned(),
                )
            }
            "cups_label" | "windows_label" => {
                let cups = kind == "cups_label";
                fields(
                    d,
                    "queue_env printer_number via_pool paper",
                    if cups {
                        "layout media device_uri_env"
                    } else {
                        "layout"
                    },
                    &["print"],
                )?;
                ensure!(
                    numbers.insert(number(&d["printer_number"], 1, 99999)?),
                    "DUPLICATE_PRINTER"
                );
                let props = &caps["label_print_v2"]["inputSchema"]["properties"];
                validate(&props["paper"], &d["paper"])?;
                if let Some(l) = d.get("layout") {
                    validate(&props["layout"], l)?;
                }
                if d.get("media").is_some() {
                    ensure!(media.is_match(&text(d, "media")?), "INVALID_MEDIA");
                }
                (
                    "label_printer",
                    if cups { "CUPS" } else { "Windows GDI" },
                    format!(
                        "标签机 {}，纸宽 {} mm，走纸 {} mm。",
                        d["printer_number"], d["paper"]["width_mm"], d["paper"]["feed_mm"]
                    ),
                )
            }
            "serial_scale" | "serial_scanner" => {
                let scale = kind == "serial_scale";
                if scale {
                    fields(
                        d,
                        "port_env baudrate timeout_ms mode stable_samples",
                        "",
                        &["read"],
                    )?;
                } else {
                    fields(d, "port_env baudrate timeout_ms", "", &["scan"])?;
                }
                number(&d["baudrate"], 300, 1000000)?;
                number(&d["timeout_ms"], 100, 10000)?;
                if scale {
                    number(&d["stable_samples"], 2, 10)?;
                    ensure!(
                        matches!(d["mode"].as_str(), Some("continuous" | "answer")),
                        "INVALID_MODE"
                    );
                    if active {
                        bindings.push(bind(
                            "weight_read_v2",
                            json!({}),
                            json!({"mode":d["mode"],"stable_samples":d["stable_samples"]}),
                        ));
                    }
                } else if active {
                    bindings.push(bind(
                        "scan_once_v2",
                        json!({"timeout_ms":{"maximum":d["timeout_ms"]}}),
                        json!({}),
                    ));
                }
                (
                    if scale { "scale" } else { "scanner" },
                    "RS-232 / USB serial 8N1",
                    if scale {
                        "串口电子秤，连续多帧一致才返回净重。"
                    } else {
                        "串口扫码器，等待读取窗口内的第一条完整文本。"
                    }
                    .to_string(),
                )
            }
            "uvc" => {
                fields(
                    d,
                    "camera_env backend presets",
                    "scan_preset",
                    &["capture", "scan"],
                )?;
                ensure!(
                    matches!(
                        d["backend"].as_str(),
                        Some("avfoundation" | "dshow" | "v4l2")
                    ),
                    "INVALID_BACKEND"
                );
                let m = d["presets"]
                    .as_object()
                    .ok_or_else(|| anyhow::anyhow!("INVALID_PRESETS"))?;
                ensure!(!m.is_empty(), "EMPTY_PRESETS");
                for (k, v) in m {
                    ensure!(
                        preset.is_match(k)
                            && v.as_object().is_some_and(|o| o.len() == 2)
                            && number(&v["width_px"], 1, 16384)?
                                * number(&v["height_px"], 1, 16384)?
                                <= 50000000,
                        "INVALID_SIZE"
                    );
                }
                let allowed = permit.as_array().unwrap();
                if allowed.contains(&json!("capture")) {
                    bindings.push(bind("camera_capture_v2",json!({"preset":{"enum":m.keys().collect::<Vec<_>>()},"exposure":{"properties":{"mode":{"const":"auto"}}}}),json!({"presets":m})));
                }
                if allowed.contains(&json!("scan")) {
                    ensure!(m.contains_key(&text(d, "scan_preset")?), "UNKNOWN_PRESET");
                    bindings.push(bind(
                        "scan_once_v2",
                        json!({}),
                        json!({"format":"QR","preset":d["scan_preset"]}),
                    ));
                }
                ("camera", "USB UVC", "指定相机单帧采集或扫码".to_string())
            }
            "mqtt_json" | "http_json" | "modbus_tcp" | "modbus_rtu" => {
                let profile = Profile::register(d, &mut bindings, &mut ports)?;
                let conn = profile.connection();
                let title = text(d, "title")?;
                let category = d["category"].as_str().unwrap();
                if kind == "modbus_rtu" {
                    let name = d["port_env"].to_string();
                    let settings = (&d["baudrate"], &d["parity"], &d["stop_bits"]);
                    ensure!(
                        !ports.contains(&name)
                            && buses.insert(name, settings).is_none_or(|x| x == settings),
                        "BUS_CONFLICT"
                    );
                }
                ensure!(
                    profiles.insert(text(d, "target_id")?, profile).is_none(),
                    "TARGET_CONFLICT"
                );
                (category, conn, format!("{title} · {conn}"))
            }
            _ => {
                let (category, conn) = remote(d, &kind, caps, &mut bindings)?;
                (category, conn, format!("{} · {}", text(d, "title")?, conn))
            }
        };
        for b in &mut bindings {
            let cap = caps
                .get(&text(b, "name")?)
                .ok_or_else(|| anyhow::anyhow!("UNKNOWN_CAPABILITY"))?;
            b["version"] = cap["version"].clone();
        }
        if !profiles.contains_key(&text(d, "target_id")?) {
            for key in ["port_env", "queue_env", "camera_env", "endpoint"] {
                if let Some(v) = d.get(key) {
                    let ident = if kind == "vda5050" {
                        format!("{v}/{}/{}", d["manufacturer"], d["serial"])
                    } else if key == "endpoint" {
                        format!("{v}/{}", d["action"])
                    } else {
                        format!("{v}")
                    };
                    ensure!(
                        !buses.contains_key(&ident) && ports.insert(ident),
                        "DUPLICATE_ENDPOINT"
                    );
                }
            }
        }
        e["device_type"] = json!(category);
        if !pool {
            e["connection"] = json!(conn);
        }
        e["description"] = json!(desc);
        e["bindings"] = json!(bindings);
        entries.push(e);
    }
    Ok(entries)
}
