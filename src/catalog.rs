use crate::{PROTOCOL, drivers::iot::Profile, station, text};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

pub const STATUS: &str = include_str!("../schemas/status.schema.json");
const REGISTRATION: &str = include_str!("../schemas/registration.schema.json");
const DEFINITION: &str = include_str!("../schemas/capability.schema.json");
macro_rules! definitions {
    ($($cap:literal),+ $(,)?) => {[$(include_str!(concat!("../capabilities/",$cap,"_v2.json"))),+]};
}

pub fn validate(schema: &Value, input: &Value) -> Result<()> {
    check(&compile(schema)?, input)
}
fn compile(schema: &Value) -> Result<jsonschema::Validator> {
    jsonschema::options()
        .should_validate_formats(true)
        .build(schema)
        .map_err(|_| anyhow::anyhow!("INVALID_SCHEMA"))
}
fn check(v: &jsonschema::Validator, input: &Value) -> Result<()> {
    ensure!(v.is_valid(input), "INVALID_ARGUMENT");
    Ok(())
}
fn constraints(base: &Value, limit: &Value) -> Result<()> {
    let map = limit
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("INVALID_CONSTRAINT"))?;
    for (k, v) in map {
        match k.as_str() {
            "oneOf" => {
                let variants = v
                    .as_array()
                    .ok_or_else(|| anyhow::anyhow!("INVALID_CONSTRAINT"))?;
                ensure!((1..=64).contains(&variants.len()), "INVALID_CONSTRAINT");
                for sub in variants {
                    constraints(base, sub)?;
                }
            }
            "properties" => {
                for (name, sub) in v
                    .as_object()
                    .ok_or_else(|| anyhow::anyhow!("INVALID_CONSTRAINT"))?
                {
                    ensure!(base["properties"].get(name).is_some(), "UNKNOWN_PARAM");
                    constraints(&base["properties"][name], sub)?;
                }
            }
            "type" | "enum" | "minimum" | "maximum" | "const" | "minItems" | "maxItems"
            | "minLength" | "maxLength" | "multipleOf" => (),
            _ => bail!("INVALID_CONSTRAINT"),
        }
    }
    Ok(())
}

fn obj(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
fn common(name: &str, title: &str, input: Value) -> Value {
    let output = match name {
        "read_device_status" => serde_json::from_str(STATUS).expect("status schema"),
        "discover_devices" => {
            json!({"type":"object","required":["protocol","simulation","control_enabled","targets"],"properties":{"protocol":{"const":PROTOCOL},"simulation":{"type":"boolean"},"control_enabled":{"type":"boolean"},"targets":{"type":"array","items":{"type":"object","required":["target_id","revision","capabilities"]}}}})
        }
        "describe_device" => {
            json!({"type":"object","required":["target_id","revision","bindings","protocol"],"properties":{"bindings":{"type":"array","items":{"type":"object","required":["name","version","effectiveInputSchema","outputSchema"]}}}})
        }
        _ => {
            json!({"type":"object","required":["request_id","target_id","state","capability","evidence","result"],"properties":{"request_id":uuid(),"target_id":id(),"state":{"enum":["queued","running","submitted","completed","review","failed","cancelled"]}}})
        }
    };
    json!({"name":name,"description":title,"inputSchema":input,"outputSchema":output,"annotations":{"readOnlyHint":name!="cancel_device_job"}})
}
fn base_tools(control: bool) -> Vec<Value> {
    let target = obj(json!({"target_id":id()}), &["target_id"]);
    let job = obj(json!({"request_id":uuid()}), &["request_id"]);
    let mut list = vec![
        common(
            "discover_devices",
            "发现设备及设备池，可按能力、设备类型、位置或工位筛选",
            obj(
                json!({"capability":{"type":"string"},"device_type":{"type":"string"},"location":{"type":"string","minLength":1,"maxLength":256},"station_id":id()}),
                &[],
            ),
        ),
        common(
            "describe_device",
            "查看位置、功能及本机参数约束",
            target.clone(),
        ),
        common("read_device_status", "查询当前状态", target),
        common(
            "get_device_job",
            "按原请求号查询执行设备与回执",
            job.clone(),
        ),
    ];
    if control {
        list.push(common("cancel_device_job", "请求取消本会话中的任务", job));
    }
    list
}
fn id() -> Value {
    json!({"type":"string","pattern":"^[a-z0-9]+(-[a-z0-9]+)*$","maxLength":64})
}
fn uuid() -> Value {
    json!({"type":"string","format":"uuid"})
}

fn capability_tool(c: &Value, sim: bool) -> Value {
    let mut input = json!({"target_id":id(),"revision":{"type":"integer","minimum":1},"params":c["inputSchema"]});
    let mut required = vec!["target_id", "revision", "params"];
    let mut fields = json!({
        "simulation":{"const":sim},"target_id":id(),"actual_device_id":{"anyOf":[id(),{"type":"null"}]},
        "capability":{"const":c["name"]},"revision":{"type":"integer","minimum":1},
        "observed_at":{"type":"string","format":"date-time"},
        "state":{"enum":["queued","running","submitted","completed","review","failed","cancelled"]},
        "evidence":{"type":"string"},"result":{"anyOf":[c["outputSchema"],{"type":"null"}]}
    });
    if c["mode"] == "action" || c["mode"] == "job" {
        input["request_id"] = uuid();
        required.push("request_id");
        fields["request_id"] = uuid();
    }
    if c["mode"] == "event" {
        input["cursor"] = json!({"type":"string","minLength":1});
        fields["next_cursor"] = json!({"type":"string"});
    }
    if let Some(progress) = c.get("progressSchema") {
        fields["progress"] = progress.clone();
    }
    let keys: Vec<_> = fields.as_object().unwrap().keys().cloned().collect();
    let output =
        json!({"type":"object","additionalProperties":false,"required":keys,"properties":fields});
    json!({"name":c["name"],"title":c["title"],"description":format!("{}{}",if sim{"离线模拟。"}else{""},c["description"].as_str().unwrap()),
           "inputSchema":obj(input,&required),"outputSchema":output,
           "annotations":{"readOnlyHint":c["effect"]=="read","destructiveHint":c["effect"]=="actuate"||c["effect"]=="consume",
                          "idempotentHint":true,"openWorldHint":!sim}})
}

/// Compile all schemas before the first call, then validate by tool and target ID.
struct ToolRules {
    input: jsonschema::Validator,
    output: Option<jsonschema::Validator>,
    bindings: BTreeMap<String, Option<jsonschema::Validator>>,
}

pub struct Catalog {
    index: BTreeMap<String, usize>,
    rules: BTreeMap<String, ToolRules>,
    status: jsonschema::Validator,
    pub(crate) profiles: BTreeMap<String, Profile>,
    pub targets: BTreeMap<String, Value>,
    pub caps: BTreeMap<String, Value>,
    pub tools: Vec<Value>,
    pub(crate) devices: Vec<Value>,
    pub simulation: bool,
    pub control: bool,
}
impl Catalog {
    pub fn new(config: Option<&Value>, control: bool) -> Result<Self> {
        let simulation = config.is_none();
        let control = control || simulation;
        let mut caps = BTreeMap::new();
        let def = compile(&serde_json::from_str(DEFINITION)?)?;
        for raw in definitions!(
            "label_print",
            "document_print",
            "weight_read",
            "camera_capture",
            "scan_once",
            "input_changed",
            "light_set",
            "seed_count",
            "mobile_navigate",
            "arm_program",
            "arm_trajectory",
            "print3d_control",
            "vehicle_pause",
            "telemetry_read",
            "property_set"
        ) {
            let c: Value = serde_json::from_str(raw)?;
            check(&def, &c)?;
            let name = text(&c, "name")?;
            ensure!(caps.insert(name, c).is_none(), "CAPABILITY_CONFLICT");
        }
        let devices = match config {
            Some(cfg) => station::devices(cfg)?,
            None => {
                let mut all = Vec::new();
                for source in [
                    include_str!("../examples/station.json"),
                    include_str!("../examples/iot.json"),
                ] {
                    all.extend(station::devices(&serde_json::from_str(source)?)?);
                }
                all
            }
        };
        let builtin: HashSet<_> = caps.keys().cloned().collect();
        for dev in devices.iter().filter(|d| d["driver"] == "adapter") {
            let spec = &dev["capability"];
            check(&def, spec)?;
            let name = text(spec, "name")?;
            ensure!(
                !builtin.contains(&name) && caps.get(&name).is_none_or(|old| old == spec),
                "CAPABILITY_CONFLICT"
            );
            ensure!(
                spec["target_kind"] == "device"
                    && spec["cancellable"] == false
                    && ((spec["mode"] == "query" && spec["effect"] == "read")
                        || (spec["mode"] == "action" && spec["effect"] != "read")),
                "INVALID_CAPABILITY"
            );
            caps.insert(name, spec.clone());
        }
        let index = devices
            .iter()
            .enumerate()
            .map(|(i, d)| Ok((text(d, "target_id")?, i)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let mut profiles = BTreeMap::new();
        let mut entries: Vec<Value> = if simulation {
            serde_json::from_str(include_str!("../examples/registrations.json"))?
        } else {
            vec![]
        };
        entries.extend(station::register(&devices, &caps, &mut profiles)?);
        let spec = compile(&serde_json::from_str(REGISTRATION)?)?;
        let mut targets = BTreeMap::new();
        let mut available = HashSet::new();
        for mut entry in entries {
            check(&spec, &entry)?;
            ensure!(entry["protocol"] == PROTOCOL, "PROTOCOL_MISMATCH");
            let mut seen = HashSet::new();
            for b in entry["bindings"].as_array().unwrap() {
                let name = text(b, "name")?;
                let c = caps
                    .get(&name)
                    .ok_or_else(|| anyhow::anyhow!("BINDING_CONFLICT"))?;
                ensure!(
                    seen.insert(name.clone())
                        && c["version"] == b["version"]
                        && c["target_kind"] == entry["target_kind"],
                    "BINDING_CONFLICT"
                );
                if let Some(l) = b.get("inputConstraints") {
                    constraints(&c["inputSchema"], l)?;
                }
                if name == "camera_capture_v2" {
                    let keys = b["facts"]["presets"]
                        .as_object()
                        .ok_or_else(|| anyhow::anyhow!("MISSING_PRESETS"))?;
                    let allowed = b["inputConstraints"]["properties"]["preset"]["enum"]
                        .as_array()
                        .ok_or_else(|| anyhow::anyhow!("MISSING_PRESETS"))?;
                    ensure!(
                        !keys.is_empty()
                            && keys.len() == allowed.len()
                            && keys.keys().all(|k| allowed.contains(&json!(k))),
                        "MISSING_PRESETS"
                    );
                }
                available.insert(name);
            }
            let key = text(&entry, "target_id")?;
            for b in entry["bindings"].as_array_mut().unwrap() {
                let c = &caps[b["name"].as_str().unwrap()];
                let limits = b.get("inputConstraints").cloned().unwrap_or(json!({}));
                b["effectiveInputSchema"] =
                    json!({"type":"object","allOf":[c["inputSchema"],limits]});
                for k in [
                    "title",
                    "description",
                    "mode",
                    "effect",
                    "errors",
                    "outputSchema",
                    "cancellable",
                    "progressSchema",
                ] {
                    if let Some(v) = c.get(k) {
                        b[k] = v.clone();
                    }
                }
            }
            ensure!(targets.insert(key, entry).is_none(), "TARGET_CONFLICT");
        }
        for entry in targets.values() {
            if let Some(pool) = entry["via_pool"].as_str() {
                ensure!(
                    targets
                        .get(pool)
                        .is_some_and(|p| p["target_kind"] == "pool"
                            && p["device_type"] == entry["device_type"]),
                    "BAD_POOL"
                );
            }
        }
        let mut tools = base_tools(control);
        for (name, c) in &caps {
            if available.contains(name) && (control || c["effect"] == "read") {
                tools.push(capability_tool(c, simulation));
            }
        }
        let mut rules = BTreeMap::new();
        for tool in &tools {
            rules.insert(
                text(tool, "name")?,
                ToolRules {
                    input: compile(&tool["inputSchema"])?,
                    output: tool.get("outputSchema").map(compile).transpose()?,
                    bindings: BTreeMap::new(),
                },
            );
        }
        for (id, entry) in &targets {
            for b in entry["bindings"].as_array().unwrap() {
                let validator = b.get("inputConstraints").map(compile).transpose()?;
                if let Some(rule) = rules.get_mut(&text(b, "name")?) {
                    // A registered target with no extra limits is distinct from an unbound target.
                    rule.bindings.insert(id.clone(), validator);
                }
            }
        }
        Ok(Self {
            index,
            profiles,
            rules,
            status: compile(&serde_json::from_str(STATUS)?)?,
            targets,
            caps,
            tools,
            devices,
            simulation,
            control,
        })
    }
    pub(crate) fn exposes(&self, name: &str) -> bool {
        self.rules.contains_key(name)
    }
    pub fn device(&self, id: &str) -> Result<&Value> {
        self.index
            .get(id)
            .and_then(|i| self.devices.get(*i))
            .ok_or_else(|| anyhow::anyhow!("NOT_FOUND"))
    }
    pub fn describe(&self, id: &str) -> Result<&Value> {
        self.targets
            .get(id)
            .ok_or_else(|| anyhow::anyhow!("NOT_FOUND"))
    }
    pub fn discover(&self, args: &Value) -> Value {
        let mut targets = vec![];
        for t in self.targets.values() {
            if ["station_id", "device_type"]
                .iter()
                .any(|k| args.get(*k).is_some_and(|v| v != &t[*k]))
            {
                continue;
            }
            if let Some(q) = args["location"].as_str()
                && !["label", "site", "room", "position"]
                    .iter()
                    .any(|k| t["location"][*k] == q)
            {
                continue;
            }
            let names: Vec<_> = t["bindings"]
                .as_array()
                .unwrap()
                .iter()
                .map(|b| &b["name"])
                .collect();
            if let Some(name) = args.get("capability")
                && !names.contains(&name)
            {
                continue;
            }
            targets.push(json!({"target_id":t["target_id"],"target_kind":t["target_kind"],"title":t["title"],
                "location":t["location"]["label"],"revision":t["revision"],"device_type":t["device_type"],
                "station_id":t["station_id"],"via_pool":t["via_pool"],"capabilities":names}));
        }
        json!({"protocol":PROTOCOL,"simulation":self.simulation,"control_enabled":self.control&&!self.simulation,"targets":targets})
    }
    pub(crate) fn check_status(&self, s: &Value) -> Result<()> {
        check(&self.status, s)
    }
    pub(crate) fn check_output(&self, name: &str, v: &Value) -> Result<()> {
        let rule = self
            .rules
            .get(name)
            .and_then(|t| t.output.as_ref())
            .ok_or_else(|| anyhow::anyhow!("UNKNOWN_TOOL"))?;
        check(rule, v).map_err(|_| anyhow::anyhow!("INVALID_RECEIPT"))
    }
    pub fn validate_call(&self, name: &str, args: &Value) -> Result<()> {
        let Some(tool) = self.rules.get(name) else {
            if !self.control && self.caps.contains_key(name) {
                bail!("CONTROL_DISABLED")
            }
            bail!("UNKNOWN_TOOL")
        };
        check(&tool.input, args)?;
        if self.caps.contains_key(name) {
            let id = args["target_id"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("INVALID_ARGUMENT"))?;
            let t = self.describe(id)?;
            ensure!(t["revision"] == args["revision"], "REVISION_CHANGED");
            let binding = tool
                .bindings
                .get(id)
                .ok_or_else(|| anyhow::anyhow!("NOT_BOUND"))?;
            if let Some(limits) = binding {
                check(limits, &args["params"])?;
            }
        }
        Ok(())
    }
}
