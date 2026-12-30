use crate::{catalog::Catalog, now, text};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};

pub fn run(c: &Catalog, name: &str, a: &Value, out: &mut Value) -> Result<()> {
    let p = &a["params"];
    let target = c.describe(&text(a, "target_id")?)?;
    let binding = target["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["name"] == name)
        .unwrap();
    let timestamp = now();
    out["state"] = "completed".into();
    out["evidence"] = "simulated_observation".into();
    out["result"] = match name {
        "label_print_v2" => {
            let snap: Value =
                serde_json::from_str(include_str!("../examples/printer-status.json"))?;
            let hit = snap["ready"] == true
                && c.describe(&text(&snap, "target_id")?)?["via_pool"] == a["target_id"]
                && super::drivers::labels::matches(&snap["details"]["paper"], &p["paper"]);
            if hit {
                out["actual_device_id"] = snap["target_id"].clone();
                out["state"] = "submitted".into();
                out["evidence"] = "simulated_spool".into();
            } else {
                out["actual_device_id"] = Value::Null;
                out["state"] = "queued".into();
                out["evidence"] = "none".into();
            }
            json!({"status":out["state"],"pages":p["codes"].as_array().unwrap().len(),"printer_number":hit.then_some(1),"queue":hit.then_some("SIM"),"spool_job":hit.then_some("SIM-1"),"cups_state":null,"physical_output":"unknown"})
        }
        "telemetry_read_v2" => {
            let id = text(a, "target_id")?;
            c.profiles
                .get(&id)
                .ok_or_else(|| anyhow::anyhow!("UNKNOWN_POINT"))?
                .simulated_reading(&id, &text(p, "point")?)?
        }
        "property_set_v2" => {
            out["state"] = "submitted".into();
            out["evidence"] = "simulated_ack".into();
            json!({"property":p["property"],"requested":p["value"],"confirmed":false})
        }
        "weight_read_v2" => {
            json!({"net_g":"59.6500","stable":true,"sampled_at":timestamp,"reading_id":uuid::Uuid::new_v4().to_string()})
        }
        "scan_once_v2" => json!({"code":"P000001","observed_at":timestamp}),
        "camera_capture_v2" => {
            let size = &binding["facts"]["presets"][text(p, "preset")?];
            json!({"artifact_id":format!("img-sim-{}",text(a,"request_id")?),"mime_type":format!("image/{}",text(p,"format")?),
            "width_px":size["width_px"],"height_px":size["height_px"],"captured_at":timestamp})
        }
        "print3d_control_v2" | "arm_program_v2" | "vehicle_pause_v2" => {
            out["state"] = "submitted".into();
            out["evidence"] = "simulated_ack".into();
            json!({"command":p["command"],"accepted":true})
        }
        "arm_trajectory_v2" | "mobile_navigate_v2" => {
            out["state"] = "running".into();
            out["evidence"] = "simulated_goal".into();
            Value::Null
        }
        "light_set_v2" => {
            json!({"channel":p["channel"],"set_pct":p["brightness_pct"],"readback_pct":null})
        }
        "input_changed_v2" => {
            out["next_cursor"] = "sim-1".into();
            if let Some(cursor) = a.get("cursor") {
                ensure!(cursor == "sim-1", "CURSOR_EXPIRED");
                Value::Null
            } else {
                json!({"channel":p["channel"],"active":true})
            }
        }
        "seed_count_v2" => {
            out["state"] = "running".into();
            out["evidence"] = "simulated_start_ack".into();
            out["progress"] = json!({"counted":0});
            Value::Null
        }
        _ => bail!("ADAPTER_MISSING"),
    };
    Ok(())
}
