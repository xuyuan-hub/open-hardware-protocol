mod basic;
mod camera;
pub(crate) mod labels;
pub(crate) mod pdf;
mod ros;
mod serial;
mod vda;
use crate::{Gateway, text};
use anyhow::{Result, bail};
use serde_json::{Value, json};
pub use serial::weight;
use std::sync::atomic::AtomicBool;

pub struct Job<'a> {
    pub gateway: &'a Gateway,
    pub args: &'a Value,
    pub cancel: &'a AtomicBool,
    /// Once true, a transport error requires manual review before another attempt.
    pub sent: bool,
}
pub fn probe(devices: &[Value], d: &Value) -> Result<Value> {
    match text(d, "driver")?.as_str() {
        "label_pool" => {
            let members:Vec<_>=labels::members(devices,&d["target_id"]).map(|p|
                json!({"target_id":p["target_id"],"printer_number":p["printer_number"],"paper":p["paper"],"accepting":labels::probe(p).is_ok()})).collect();
            let ready = members.iter().any(|m| m["accepting"] == true);
            Ok(json!({"members":members,"reason":(!ready).then_some("NO_READY_PRINTER")}))
        }
        "cups_label" | "windows_label" => labels::probe(d),
        "serial_scale" | "serial_scanner" => {
            let p = serial::port(d)?;
            let found = crate::local::serial_ports()?.contains(&p)
                || (!cfg!(windows) && std::path::Path::new(&p).exists());
            Ok(
                json!({"port_present":found,"reason":if found{"FRAME_NOT_VERIFIED"}else{"PORT_NOT_FOUND"}}),
            )
        }
        "uvc" => camera::probe(d),
        "octoprint" | "moonraker" => basic::http(d, None),
        "ur_dashboard" => basic::dashboard(d, None),
        "nav2" | "ros_arm" => ros::run(d, None),
        "vda5050" => vda::exchange(d, None),
        _ => bail!("UNKNOWN_DRIVER"),
    }
}
pub fn execute(job: &mut Job, out: &mut Value) -> Result<()> {
    let d = job.gateway.catalog.device(&text(job.args, "target_id")?)?;
    let p = &job.args["params"];
    let (state, evidence, result) = match text(d, "driver")?.as_str() {
        "label_pool" => return labels::execute(job, out),
        "serial_scanner" => ("completed", "serial_frame", serial::scan(d, p)?),
        "uvc" if out["capability"] == "scan_once_v2" => {
            ("completed", "qr_decoded", camera::scan(d, p)?)
        }
        "uvc" => (
            "completed",
            "local_image",
            camera::capture(d, p, &job.gateway.artifacts)?,
        ),
        "octoprint" | "moonraker" => ("submitted", "http_ack", basic::http(d, Some(job))?),
        "ur_dashboard" => (
            "submitted",
            "dashboard_ack",
            basic::dashboard(d, Some(job))?,
        ),
        "vda5050" => ("completed", "pause_confirmed", vda::exchange(d, Some(job))?),
        "nav2" | "ros_arm" => {
            let mut r = ros::run(d, Some(job))?;
            for k in ["state", "evidence", "result"] {
                out[k] = r[k].take();
            }
            return Ok(());
        }
        _ => bail!("NOT_BOUND"),
    };
    out["state"] = state.into();
    out["evidence"] = evidence.into();
    out["result"] = result;
    Ok(())
}
