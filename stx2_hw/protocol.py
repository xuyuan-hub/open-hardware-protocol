"""Shared registration, discovery and invocation contracts."""

import json
from copy import deepcopy
from datetime import UTC, datetime
from decimal import Decimal, DecimalException
from pathlib import Path

from jsonschema import Draft202012Validator as Schema
from jsonschema import FormatChecker, ValidationError, validators
from mcp.types import Tool, ToolAnnotations

ROOT = Path(__file__).resolve().parent
NOW = "2025-01-01T00:00:08Z"  # frozen simulation clock
ID = {"type": "string", "maxLength": 64, "pattern": "^[a-z0-9]+(-[a-z0-9]+)*$"}
UUID = {"type": "string", "format": "uuid"}
FORMATS = FormatChecker()


@FORMATS.checks("date-time", raises=(ValueError, TypeError))
def utc_stamp(value):
    return not isinstance(value, str) or (
        value.endswith("Z") and "T" in value and datetime.fromisoformat(value).tzinfo == UTC
    )


def decimal_step(validator, step, value, schema):
    # Paper sizes must not fail due to binary float remainder (e.g. 30.01 mm).
    if validator.is_type(value, "number"):
        try:
            if not Decimal(str(value)) % Decimal(str(step)):
                return
        except DecimalException:
            pass
        yield ValidationError(f"expected a multiple of {step}")


Validator = validators.extend(Schema, {"multipleOf": decimal_step})


def load(path):
    return json.loads((ROOT / path).read_text(encoding="utf-8"))


def check(schema, obj):
    try:
        json.dumps(obj, allow_nan=False)
    except (TypeError, ValueError) as exc:
        raise ValueError("INVALID_ARGUMENT non-JSON value") from exc
    error = next(Validator(schema, format_checker=FORMATS).iter_errors(obj), None)
    if error:
        raise ValueError(f"INVALID_ARGUMENT {error.json_path} {error.validator}")


def obj(fields, optional=()):
    return {
        "type": "object",
        "additionalProperties": False,
        "properties": fields,
        "required": [key for key in fields if key not in optional],
    }


def check_constraints(base, limits):
    allowed = {
        "properties",
        "enum",
        "minimum",
        "maximum",
        "const",
        "multipleOf",
        "minItems",
        "maxItems",
        "minLength",
        "maxLength",
    }
    if not isinstance(limits, dict) or limits.keys() - allowed:
        raise ValueError("INVALID_CONSTRAINT")
    for key, child in limits.get("properties", {}).items():
        if key not in base.get("properties", {}):
            raise ValueError("UNKNOWN_PARAM " + key)
        check_constraints(base["properties"][key], child)


def load_catalog(entries):
    specs = {k: load(f"schemas/{k}.schema.json") for k in ("capability", "registration", "status")}
    for schema in specs.values():
        Schema.check_schema(schema)
    caps, targets = {}, {}
    for f in sorted((ROOT / "capabilities").glob("*.json")):
        cap = load(f)
        check(specs["capability"], cap)
        name = cap["name"]
        if name in caps or not name.endswith("_v" + cap["version"].split(".")[0]):
            raise ValueError("CAPABILITY_CONFLICT")
        for key in ("inputSchema", "outputSchema", "progressSchema"):
            if key in cap:
                Schema.check_schema(cap[key])
        caps[name] = cap
    for entry in entries:
        check(specs["registration"], entry)
        target = entry["target_id"]
        if target in targets:
            raise ValueError("TARGET_CONFLICT")
        seen = set()
        for binding in entry["bindings"]:
            name = binding["name"]
            cap = caps.get(name)
            if (
                not cap
                or name in seen
                or cap["version"] != binding["version"]
                or cap["target_kind"] != entry["target_kind"]
            ):
                raise ValueError("BINDING_CONFLICT")
            seen.add(name)
            limits = binding.get("inputConstraints", {})
            Schema.check_schema(limits)
            check_constraints(cap["inputSchema"], limits)
            if name == "camera_capture_v1":
                if set(limits.get("properties", {}).get("preset", {}).get("enum", [])) != set(
                    binding.get("facts", {}).get("presets", {})
                ) or not binding.get("facts", {}).get("presets"):
                    raise ValueError("MISSING_PRESETS")
        targets[target] = entry
    for entry in entries:
        if "via_pool" in entry:
            pool = targets.get(entry["via_pool"])
            if not pool or pool["target_kind"] != "pool" or pool["device_type"] != entry["device_type"]:
                raise ValueError("BAD_POOL")
    return caps, targets


def arguments(cap):
    fields = {"target_id": ID, "revision": {"type": "integer", "minimum": 1}, "params": cap["inputSchema"]}
    if cap["mode"] in ("job", "action"):
        fields["request_id"] = UUID
    if cap["mode"] == "event":
        fields["cursor"] = {"type": "string", "minLength": 1}
    return obj(fields, ["cursor"])


def response(cap, simulated=True):
    result = cap["outputSchema"]
    if cap["mode"] in ("event", "job") or not simulated:
        result = {"anyOf": [result, {"type": "null"}]}
    fields = {
        "simulation": {"const": simulated},
        "target_id": ID,
        "actual_device_id": {"anyOf": [ID, {"type": "null"}]},
        "capability": {"const": cap["name"]},
        "revision": {"type": "integer", "minimum": 1},
        "observed_at": {"type": "string", "format": "date-time"},
        "state": {"enum": ["queued", "running", "submitted", "completed", "review", "failed", "cancelled"]},
        "evidence": {"type": "string"},
        "result": result,
    }
    if cap["mode"] in ("job", "action"):
        fields["request_id"] = UUID
    if cap["mode"] == "event":
        fields["next_cursor"] = {"type": "string"}
    if "progressSchema" in cap:
        fields["progress"] = cap["progressSchema"]
    return obj(fields)


def binding_for(target, name):
    b = next((x for x in target["bindings"] if x["name"] == name), None)
    if b is None:
        raise ValueError("NOT_BOUND")
    return b


def describe(target, caps):
    result = deepcopy(target)
    for b in result["bindings"]:
        c = caps[b["name"]]
        b["effectiveInputSchema"] = {
            "type": "object",
            "allOf": [c["inputSchema"], b.get("inputConstraints", {})],
        }
        b.update(
            {
                key: c[key]
                for key in (
                    "title",
                    "description",
                    "mode",
                    "effect",
                    "errors",
                    "outputSchema",
                    "cancellable",
                )
            }
        )
        if "progressSchema" in c:
            b["progressSchema"] = c["progressSchema"]
    return result


def tool_map(caps, targets, simulated):
    base = {
        "discover_devices": ("查设备和设备池", obj({"capability": {"type": "string"}}, ["capability"])),
        "describe_device": ("取登记资料和本机有效参数", obj({"target_id": ID})),
        "read_device_status": ("取当前状态", obj({"target_id": ID})),
        "get_device_job": ("以原请求号核对回执", obj({"request_id": UUID})),
        "cancel_device_job": ("请求取消当前会话的任务", obj({"request_id": UUID})),
    }
    tools = [
        Tool(
            name=k,
            description=d,
            inputSchema=s,
            annotations=ToolAnnotations(readOnlyHint=k != "cancel_device_job"),
        )
        for k, (d, s) in base.items()
    ]
    for name, c in caps.items():
        if not any(b["name"] == name for t in targets.values() for b in t["bindings"]):
            continue
        tools.append(
            Tool(
                name=name,
                title=c["title"],
                description=("离线模拟。" if simulated else "") + c["description"],
                inputSchema=arguments(c),
                outputSchema=response(c, simulated),
                annotations=ToolAnnotations(
                    readOnlyHint=c["effect"] == "read",
                    destructiveHint=c["effect"] in ("consume", "actuate"),
                    idempotentHint=True,
                    openWorldHint=not simulated,
                ),
            )
        )
    return {x.name: x for x in tools}
