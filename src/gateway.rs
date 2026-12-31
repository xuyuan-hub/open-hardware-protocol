use crate::{catalog::Catalog, drivers, journal::Journal, now, public_error, simulation, text};
use anyhow::{Result, ensure};
use chrono::{SecondsFormat, Utc};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

pub struct Gateway {
    pub catalog: Catalog,
    pub(crate) log: Journal,
    pub(crate) artifacts: PathBuf,
    running: Mutex<HashMap<String, Arc<AtomicBool>>>,
}
impl Gateway {
    pub fn simulated() -> Result<Arc<Self>> {
        Self::open(None, false)
    }
    pub fn open(path: Option<&Path>, control: bool) -> Result<Arc<Self>> {
        let config = path
            .map(|p| -> Result<Value> { Ok(serde_json::from_slice(&std::fs::read(p)?)?) })
            .transpose()?;
        let catalog = Catalog::new(config.as_ref(), control)?;
        let db = path.map(|p| p.with_extension("ohp2.sqlite3"));
        let artifacts = path
            .map(|p| p.with_extension("ohp2.artifacts"))
            .unwrap_or_default();
        Ok(Arc::new(Self {
            catalog,
            log: Journal::open(db.as_deref())?,
            artifacts,
            running: Mutex::default(),
        }))
    }
    pub fn release_held(&self, id: &str) -> Result<()> {
        self.log.release(&self.log.request_key(id)?)
    }
    fn status(&self, id: &str) -> Result<Value> {
        let c = &self.catalog;
        let t = c.describe(id)?;
        let (details, reason, online) = if c.simulation {
            let snap: Value =
                serde_json::from_str(include_str!("../examples/printer-status.json"))?;
            (
                if id == snap["target_id"] {
                    snap["details"].clone()
                } else {
                    json!({})
                },
                Value::Null,
                json!(true),
            )
        } else {
            let d = c.device(id)?;
            match drivers::probe(c, d) {
                Ok(v) if v["reason"].is_string() => (v.clone(), v["reason"].clone(), Value::Null),
                Ok(v) => (v, Value::Null, json!(true)),
                Err(e) => (json!({}), json!(public_error(&e)), Value::Null),
            }
        };
        let mut s = json!({"target_id":id,"revision":t["revision"],"observed_at":now(),
            "valid_until":(Utc::now()+chrono::Duration::seconds(10)).to_rfc3339_opts(SecondsFormat::Millis,true),
            "agent_online":true,"online":online,"ready":reason.is_null(),"reason":reason,"details":details,
            "source":if c.simulation{"simulation"}else{"local_driver"}});
        if !c.simulation
            && matches!(
                c.device(id)?["driver"].as_str(),
                Some("cups_label" | "windows_label")
            )
        {
            s["details"]["paper"] = c.device(id)?["paper"].clone();
            s["details"]["paper"]["source"] = "workstation_registration".into();
            s["details"]["printer_number"] = c.device(id)?["printer_number"].clone();
        }
        c.check_status(&s)?;
        Ok(s)
    }
    fn job(&self, id: &str) -> Result<Value> {
        let mut out = self.log.get(id)?;
        if !self.catalog.simulation
            && out["capability"] == "label_print_v2"
            && out["state"] == "submitted"
        {
            drivers::labels::refresh(&self.catalog, &mut out);
        }
        Ok(out)
    }
    fn cancel(&self, id: &str) -> Result<Value> {
        let mut out = self.log.get(id)?;
        let name = text(&out, "capability")?;
        ensure!(
            self.catalog
                .caps
                .get(&name)
                .is_some_and(|c| c["cancellable"] == true)
                && out["state"] == "running",
            "NOT_CANCELLABLE"
        );
        if self.catalog.simulation {
            out["state"] = "cancelled".into();
            out["evidence"] = "simulated_cancel".into();
            self.log.sim_cancel(id, &out)?;
        } else {
            let map = self.running.lock().unwrap();
            let token = map
                .get(id)
                .ok_or_else(|| anyhow::anyhow!("NO_ACTIVE_SESSION"))?;
            token.store(true, Ordering::Release);
            out["evidence"] = "cancellation_requested".into();
        }
        Ok(out)
    }
    pub fn call(self: &Arc<Self>, name: &str, args: &Value) -> Result<Value> {
        let c = &self.catalog;
        c.validate_call(name, args)?;
        let mut input = std::borrow::Cow::Borrowed(args);
        if let Some(raw) = args["request_id"].as_str() {
            let key = self.log.request_key(raw)?;
            if raw != key {
                input.to_mut()["request_id"] = key.into();
            }
        }
        let args = input.as_ref();
        match name {
            "discover_devices" => return Ok(c.discover(args)),
            "describe_device" => return Ok(c.describe(&text(args, "target_id")?)?.clone()),
            "read_device_status" => return self.status(&text(args, "target_id")?),
            "get_device_job" => return self.job(&text(args, "request_id")?),
            "cancel_device_job" => return self.cancel(&text(args, "request_id")?),
            _ => {}
        }
        if name == "seed_count_v2" {
            let p = &args["params"];
            ensure!(
                p["tolerance"].as_f64() < p["target_count"].as_f64(),
                "INVALID_TOLERANCE"
            );
        }
        let mut out = json!({"target_id":args["target_id"],"actual_device_id":args["target_id"],"simulation":c.simulation,
            "capability":name,"revision":args["revision"],"observed_at":now(),"state":"running","evidence":"claimed","result":null});
        if name == "label_print_v2" {
            out["actual_device_id"] = Value::Null;
        }
        let id = args["request_id"].as_str();
        if let Some(id) = id {
            out["request_id"] = id.into();
            if let Some(saved) = self.log.claim(id, name, args, &out)? {
                return Ok(saved);
            }
        }
        if c.simulation {
            simulation::run(c, name, args, &mut out)?;
            c.check_output(name, &out)?;
            if let Some(id) = id {
                self.log.finish(id, &out)?;
            }
        } else if let Some(id) = id {
            let token = Arc::new(AtomicBool::new(false));
            self.running
                .lock()
                .unwrap()
                .insert(id.into(), token.clone());
            let gateway = self.clone();
            let a = args.clone();
            let mut r = out.clone();
            let id = id.to_owned();
            std::thread::spawn(move || {
                let mut job = drivers::Job {
                    gateway: &gateway,
                    args: &a,
                    cancel: &token,
                    sent: false,
                };
                let op = r["capability"].as_str().unwrap().to_owned();
                let result = drivers::execute(&mut job, &mut r)
                    .and_then(|()| gateway.catalog.check_output(&op, &r));
                if let Err(err) = result {
                    r["state"] = if job.sent { "review" } else { "failed" }.into();
                    r["evidence"] = public_error(&err).into();
                    r["result"] = Value::Null;
                }
                r["observed_at"] = now().into();
                if gateway.log.finish(&id, &r).is_err() {
                    eprintln!("JOURNAL_WRITE_FAILED");
                }
                gateway.running.lock().unwrap().remove(&id);
            });
        } else {
            let d = c.device(&text(args, "target_id")?)?;
            let (result, evidence) = drivers::query(c, name, d, &args["params"])?;
            out["result"] = result;
            out["state"] = "completed".into();
            out["evidence"] = evidence.into();
            out["observed_at"] = now().into();
            c.check_output(name, &out)?;
        }
        Ok(out)
    }
    pub fn drain(&self) {
        while !self.running.lock().unwrap().is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}
