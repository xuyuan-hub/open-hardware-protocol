use super::{Job, pdf};
use crate::{binding, catalog::Catalog, local::run, text};
use anyhow::{Result, bail, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::{process::Command, time::Duration};
use url::Url;

const WAIT: Duration = Duration::from_secs(6);

pub fn matches(actual: &Value, requested: &Value) -> bool {
    ["width_mm", "feed_mm"]
        .iter()
        .all(|k| actual[*k].is_number() && actual[*k].as_f64() == requested[*k].as_f64())
}
fn queue(d: &Value) -> Result<String> {
    let q = binding(d, "queue_env")?;
    ensure!(
        Regex::new(r"^[\w.][\w.-]{0,126}$")?.is_match(&q),
        "INVALID_QUEUE"
    );
    Ok(q)
}
// Only return portable observations. Queue names, CUPS URIs and PnP paths stay local.
fn observation(printer: &ohp_discovery::Device, windows: bool) -> Result<Value> {
    ensure!(printer.ready, "QUEUE_NOT_READY");
    let evidence = if windows {
        "windows_queue"
    } else if printer.hardware_id().is_some() {
        "usb_serial"
    } else {
        "system_queue"
    };
    let mut details = json!({"evidence":evidence});
    if let Some(id) = printer.hardware_id() {
        details["hardware_id"] = json!(id);
    }
    Ok(details)
}

pub fn probe(d: &Value) -> Result<Value> {
    let windows = d["driver"] == "windows_label" || (d["driver"] == "pdf_printer" && cfg!(windows));
    let q = if windows {
        binding(d, "queue_env")?
    } else {
        queue(d)?
    };
    let inventory = ohp_discovery::discover()?;
    let printer = inventory
        .printer(&q)
        .ok_or_else(|| anyhow::anyhow!("QUEUE_NOT_READY"))?;
    if d.get("device_uri_env").is_some() {
        ensure!(
            printer.matches_uri(&binding(d, "device_uri_env")?),
            "PRINTER_CHANGED"
        );
    }
    if let Some(uid) = d.get("hardware_id") {
        ensure!(
            printer.hardware_id().is_some_and(|id| uid == id),
            "PRINTER_CHANGED"
        );
    }
    let details = observation(printer, windows)?;
    if windows {
        // GDI still checks the configured paper size before submission.
        #[cfg(windows)]
        ensure!(
            ohp_winprint::paper_ok(
                &q,
                d["paper"]["width_mm"].as_f64().unwrap(),
                d["paper"]["feed_mm"].as_f64().unwrap()
            ),
            "PAPER_INVALID"
        );
        #[cfg(not(windows))]
        bail!("WINDOWS_REQUIRED");
    }
    Ok(details)
}
pub fn members<'a>(list: &'a [Value], pool: &'a Value) -> impl Iterator<Item = &'a Value> {
    list.iter()
        .filter(move |d| &d["via_pool"] == pool && d["permit"] == json!(["print"]))
}
fn submit(d: &Value, data: &[u8], rid: &str) -> Result<String> {
    if d["driver"] == "windows_label" || (d["driver"] == "pdf_printer" && cfg!(windows)) {
        #[cfg(windows)]
        return Ok(ohp_winprint::print(
            &binding(d, "queue_env")?,
            data,
            rid,
            d["paper"]["width_mm"].as_f64().unwrap(),
            d["paper"]["feed_mm"].as_f64().unwrap(),
        )?
        .to_string());
        #[cfg(not(windows))]
        bail!("WINDOWS_REQUIRED");
    }
    let q = queue(d)?;
    let pt = |k: &str| d["paper"][k].as_f64().unwrap() * 72. / 25.4;
    let custom = format!("Custom.{:.6}x{:.6}", pt("width_mm"), pt("feed_mm"));
    let media = d["media"].as_str().unwrap_or(&custom);
    let mut cmd = Command::new("/usr/bin/lp");
    cmd.args([
        "-d",
        &q,
        "-n",
        "1",
        "-t",
        &format!("Open Hardware Protocol {rid}"),
    ]);
    for pair in [
        &format!("media={media}"),
        &format!("PageSize={media}"),
        "orientation-requested=3",
        "print-scaling=none",
        "job-sheets=none,none",
        "number-up=1",
        "AutoRotate=0",
        "ImageRotateAngle=0",
    ] {
        cmd.args(["-o", pair]);
    }
    let bytes = run(cmd.arg("-"), data, Duration::from_secs(35))?;
    let pattern = Regex::new(&format!(
        r"(?:^|\s){}-([1-9][0-9]{{0,9}})(?:\s|$)",
        regex::escape(&q)
    ))?;
    if let Some(m) = pattern.captures(std::str::from_utf8(&bytes)?) {
        return Ok(m[1].into());
    }
    bail!("MISSING_SPOOL_RECEIPT")
}
pub fn document(job: &mut Job, out: &mut Value, d: &Value) -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use sha2::{Digest, Sha256};
    let p = &job.args["params"];
    ensure!(matches(&d["paper"], &p["paper"]), "PAPER_INVALID");
    let pdf = STANDARD
        .decode(text(p, "pdf")?)
        .map_err(|_| anyhow::anyhow!("DOCUMENT_INVALID"))?;
    ensure!(
        pdf.starts_with(b"%PDF-") && p["digest"] == format!("{:x}", Sha256::digest(&pdf)),
        "DOCUMENT_INVALID"
    );
    probe(d)?;
    job.sent = true;
    let num = submit(d, &pdf, &text(job.args, "request_id")?)?;
    out["state"] = "submitted".into();
    out["evidence"] = "spool_receipt".into();
    out["result"] =
        json!({"spool_job":format!("{}-{num}",text(d,"target_id")?),"physical_output":"unknown"});
    Ok(())
}

fn select<'a>(
    devices: &'a [Value],
    pool: &'a Value,
    paper: &Value,
    mut ready: impl FnMut(&Value) -> bool,
) -> Option<&'a Value> {
    members(devices, pool).find(|d| matches(&d["paper"], paper) && ready(d))
}

pub fn execute(job: &mut Job, out: &mut Value) -> Result<()> {
    let p = &job.args["params"];
    let mut result = json!({"status":"queued","pages":p["codes"].as_array().unwrap().len(),"printer_number":null,"queue":null,"spool_job":null,"cups_state":null,"physical_output":"unknown"});
    let selected = select(
        &job.gateway.catalog.devices,
        &job.args["target_id"],
        &p["paper"],
        |d| probe(d).is_ok(),
    );
    if let Some(d) = selected {
        let data = pdf::render(p, &d["layout"])?;
        probe(d)?;
        out["actual_device_id"] = d["target_id"].clone();
        job.sent = true;
        let num = submit(d, &data, &text(job.args, "request_id")?)?;
        out["state"] = "submitted".into();
        out["evidence"] = "spool_receipt".into();
        result["status"] = "submitted".into();
        result["printer_number"] = d["printer_number"].clone();
        result["queue"] = d["target_id"].clone();
        result["spool_job"] = format!("{}-{num}", text(d, "target_id")?).into();
    } else {
        out["state"] = "queued".into();
        out["evidence"] = "no_matching_ready_queue".into();
    }
    out["result"] = result;
    Ok(())
}

fn ipp(d: &Value, out: &Value) -> Result<Option<&'static str>> {
    let num = text(&out["result"], "spool_job")?
        .rsplit('-')
        .next()
        .unwrap()
        .parse::<u64>()?;
    let q = queue(d)?;
    let title = format!("Open Hardware Protocol {}", text(out, "request_id")?);
    let query = b"{
  OPERATION Get-Job-Attributes
  GROUP operation
  ATTR charset attributes-charset utf-8
  ATTR language attributes-natural-language en
  ATTR uri job-uri $uri
  ATTR name requesting-user-name $user
  ATTR keyword requested-attributes job-id,job-name,job-printer-uri,job-state
  STATUS successful-ok
  EXPECT job-state
}\n";
    let user = std::env::var("USER")?;
    let data = run(
        Command::new("/usr/bin/ipptool").args([
            "-X",
            "-d",
            &format!("user={user}"),
            &format!("ipp://localhost/jobs/{num}"),
            "/dev/stdin",
        ]),
        query,
        WAIT,
    )?;
    let info: Value = plist::from_bytes(&data)?;
    for attrs in info["Tests"][0]["ResponseAttributes"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if attrs["job-id"] == num
            && attrs["job-name"] == title
            && Url::parse(&text(attrs, "job-printer-uri")?)?.path() == format!("/printers/{q}")
        {
            let names = [
                "pending",
                "held",
                "processing",
                "stopped",
                "canceled",
                "aborted",
                "completed",
            ];
            return Ok(attrs["job-state"]
                .as_u64()
                .and_then(|s| s.checked_sub(3))
                .and_then(|s| names.get(s as usize).copied()));
        }
    }
    Ok(None)
}
pub fn refresh(c: &Catalog, out: &mut Value) {
    if let Some(id) = out["actual_device_id"].as_str()
        && let Ok(d) = c.device(id)
        && d["driver"] == "cups_label"
        && d["via_pool"] == out["target_id"]
        && let Ok(Some(state)) = ipp(d, out)
    {
        out["result"]["cups_state"] = state.into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn status_only_exposes_the_shared_physical_identity() {
        let id = crate::identity::usb(0xabcd, 0x102, "ZX-1902").unwrap();
        let mut d =
            ohp_discovery::Device::new(id.clone(), "label_printer", "Label", "local queue", true);
        d.usb_port = Some("USB002".into());
        assert_eq!(
            observation(&d, true).unwrap(),
            json!({"evidence":"windows_queue","hardware_id":id})
        );
        assert_eq!(
            observation(&d, false).unwrap(),
            json!({"evidence":"usb_serial","hardware_id":id})
        );
        let manual = ohp_discovery::Device::manual("local queue", true);
        assert_eq!(
            observation(&manual, true).unwrap(),
            json!({"evidence":"windows_queue"})
        );
        d.ready = false;
        assert!(observation(&d, false).is_err());
    }
    #[test]
    fn pool_selects_only_enabled_queues_with_matching_media() {
        let cfg: Value = serde_json::from_str(include_str!("../../examples/bench.json")).unwrap();
        let mut list = cfg["devices"].as_array().unwrap().clone();
        let pool = json!("label-pool");
        let small = json!({"width_mm":20.0,"feed_mm":10.0});
        assert_eq!(
            select(&list, &pool, &small, |_| true).unwrap()["target_id"],
            "label-2"
        );
        assert!(select(&list, &pool, &small, |_| false).is_none());
        assert!(select(&list, &pool, &json!({"width_mm":10,"feed_mm":20}), |_| true).is_none());
        list[2]["permit"] = json!([]);
        assert!(select(&list, &pool, &small, |_| true).is_none());
    }
}
