use super::{Job, pdf};
use crate::{
    binding,
    catalog::Catalog,
    local::{python, run},
    text,
};
use anyhow::{Result, bail, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::HashMap, process::Command, time::Duration};
use url::Url;
const WIN: &str = include_str!("../../native/winprint.py");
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
fn usb(serial: &str) -> Result<Option<String>> {
    let mut matches = Vec::new();
    ensure!(!serial.is_empty(), "INVALID_SERIAL");
    if cfg!(target_os = "macos") {
        let bytes = run(
            Command::new("/usr/sbin/ioreg").args(["-a", "-r", "-c", "IOUSBHostDevice"]),
            &[],
            WAIT,
        )?;
        let plist = plist::Value::from_reader_xml(bytes.as_slice())?;
        let mut stack: Vec<_> = plist.as_array().into_iter().flatten().collect();
        let mut seen = std::collections::HashSet::new();
        while let Some(node) = stack.pop() {
            if let Some(m) = node.as_dictionary() {
                if let Some(entry) = m
                    .get("IORegistryEntryID")
                    .and_then(|v| v.as_unsigned_integer())
                    && !seen.insert(entry)
                {
                    continue;
                }
                if m.get("USB Serial Number")
                    .and_then(|s| s.as_string())
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case(serial.trim()))
                {
                    let id = |k: &str| m.get(k)?.as_unsigned_integer()?.try_into().ok();
                    matches.push(id("idVendor").zip(id("idProduct")));
                }
                stack.extend(
                    m.get("IORegistryEntryChildren")
                        .and_then(|a| a.as_array())
                        .into_iter()
                        .flatten(),
                );
            }
        }
    } else {
        for d in std::fs::read_dir("/sys/bus/usb/devices")?.flatten() {
            let read = |name: &str| std::fs::read_to_string(d.path().join(name)).ok();
            if read("serial").is_some_and(|s| s.trim().eq_ignore_ascii_case(serial.trim())) {
                let id = |k: &str| u16::from_str_radix(read(k)?.trim(), 16).ok();
                matches.push(id("idVendor").zip(id("idProduct")));
            }
        }
    }
    ensure!(matches.len() == 1, "USB_UNAVAILABLE");
    Ok(matches[0].and_then(|(vid, pid)| crate::identity::usb(vid, pid, serial)))
}
pub fn probe(d: &Value) -> Result<Value> {
    let q = binding(d, "queue_env")?;
    if d["driver"] == "windows_label" {
        run(&mut python(WIN), format!("{d}\n").as_bytes(), WAIT)?;
        let mut details = json!({"evidence":"windows_queue"});
        // A legacy or network queue may not expose a physical USB parent.
        if let Ok(bytes) = run(
            &mut python(include_str!("../../native/usb_identity.py")),
            q.as_bytes(),
            WAIT,
        ) && let Ok(id) = serde_json::from_slice::<String>(&bytes)
        {
            details["hardware_id"] = json!(id);
        }
        return Ok(details);
    }
    let bytes = run(
        Command::new("/usr/bin/lpoptions").args(["-p", &queue(d)?]),
        &[],
        WAIT,
    )?;
    let options = shlex::split(std::str::from_utf8(&bytes)?)
        .ok_or_else(|| anyhow::anyhow!("INVALID_OPTIONS"))?;
    let map: HashMap<_, _> = options.iter().filter_map(|s| s.split_once('=')).collect();
    let opt = |k: &str| map.get(k).copied().unwrap_or("");
    let uri = opt("device-uri");
    if d.get("device_uri_env").is_some() {
        ensure!(uri == binding(d, "device_uri_env")?, "PRINTER_CHANGED");
    }
    ensure!(
        matches!(opt("printer-state"), "3" | "4")
            && opt("printer-is-accepting-jobs") == "true"
            && ![
                "offline",
                "media-empty",
                "media-needed",
                "cover-open",
                "door-open",
                "paused",
                "media-jam"
            ]
            .iter()
            .any(|s| opt("printer-state-reasons").contains(s)),
        "QUEUE_NOT_READY"
    );
    if let Ok(url) = Url::parse(uri)
        && url.scheme() == "usb"
    {
        let serials: Vec<_> = url
            .query_pairs()
            .filter(|(k, _)| k == "serial")
            .map(|(_, v)| v)
            .collect();
        if !serials.is_empty() {
            ensure!(serials.len() == 1, "USB_UNAVAILABLE");
            let mut details = json!({"evidence":"usb_serial"});
            if let Some(id) = usb(&serials[0])? {
                details["hardware_id"] = json!(id);
            }
            return Ok(details);
        }
    }
    ensure!(!q.is_empty(), "INVALID_QUEUE");
    Ok(json!({"evidence":"system_queue"}))
}
pub fn members<'a>(list: &'a [Value], pool: &'a Value) -> impl Iterator<Item = &'a Value> {
    list.iter()
        .filter(move |d| &d["via_pool"] == pool && d["permit"] == json!(["print"]))
}
fn submit(d: &Value, data: &[u8], rid: &str) -> Result<String> {
    if d["driver"] == "windows_label" {
        let mut input = format!("{d}\n").into_bytes();
        input.extend(data);
        let raw = run(python(WIN).arg(rid), &input, Duration::from_secs(180))?;
        let n = std::str::from_utf8(&raw)?.trim().parse::<u32>()?;
        ensure!(n > 0, "MISSING_SPOOL_RECEIPT");
        return Ok(n.to_string());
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
