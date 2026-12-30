"""Offline MCP examples. No on-device traffic or durable writes."""

import asyncio
import json
from copy import deepcopy

from mcp.server.lowlevel import Server
from mcp.shared.memory import create_connected_server_and_client_session

from .protocol import NOW, binding_for, check, describe, load, load_catalog, response, tool_map
from .station import registration


def build_demo(entries=None):
    entries = load("examples/registrations.json") if entries is None else entries
    machines = [registration(d) for d in load("examples/station.json")["devices"]]
    caps, targets = load_catalog(entries + machines)
    snapshot = load("examples/printer-status.json")
    check(load("schemas/status.schema.json"), snapshot)
    if snapshot["revision"] != targets[snapshot["target_id"]]["revision"]:
        raise ValueError("STALE_SNAPSHOT")
    history = {}  # one simulated actor, one session
    server = Server("stx2-contract-simulation")
    toolmap = tool_map(caps, targets, True)

    @server.list_tools()
    async def list_tools():
        return list(toolmap.values())

    @server.call_tool(validate_input=False)
    async def call(name, data):
        if name not in toolmap:
            raise ValueError("UNKNOWN_TOOL")
        check(toolmap[name].inputSchema, data)
        if name == "discover_devices":
            names = {i: [b["name"] for b in t["bindings"]] for i, t in targets.items()}
            return {
                "simulation": True,
                "targets": [
                    {
                        "target_id": i,
                        "title": t["title"],
                        "location": t["location"]["label"],
                        "target_kind": t["target_kind"],
                        "device_type": t["device_type"],
                        "station_id": t.get("station_id"),
                        "revision": t["revision"],
                        "capabilities": names[i],
                        "via_pool": t.get("via_pool"),
                    }
                    for i, t in targets.items()
                    if "capability" not in data or data["capability"] in names[i]
                ],
            }
        rid = data.get("request_id")
        if name in ("get_device_job", "cancel_device_job"):
            if rid not in history:
                raise ValueError("NOT_FOUND")
            result = history[rid][2]
            if name == "cancel_device_job":
                if not caps[result["capability"]]["cancellable"]:
                    raise ValueError("UNSUPPORTED")
                if result["state"] in ("queued", "running"):
                    result.update(state="cancelled", evidence="simulated_stop_ack", result=None)
            return result
        if rid in history:
            old_name, original, result = history[rid]
            if (name, data) != (old_name, original):
                raise ValueError("REQUEST_CONFLICT")
            return result
        tid = data["target_id"]
        if tid not in targets:
            raise ValueError("NOT_FOUND")
        target = targets[tid]
        if name == "describe_device":
            return {"simulation": True, "target": describe(target, caps)}
        if name == "read_device_status":
            if tid == snapshot["target_id"]:
                return {"simulation": True, "status": snapshot}
            return {
                "simulation": True,
                "status": {
                    "target_id": tid,
                    "revision": target["revision"],
                    "observed_at": NOW,
                    "valid_until": "2025-01-01T00:00:28Z",
                    "agent_online": True,
                    "online": True,
                    "ready": True,
                    "reason": None,
                    "source": "simulation",
                    "details": {},
                },
            }
        c = caps[name]
        b = binding_for(target, name)
        if target["revision"] != data["revision"]:
            raise ValueError("REVISION_CHANGED")
        p = data["params"]
        check(b.get("inputConstraints", {}), p)
        out = {
            "simulation": True,
            "target_id": tid,
            "actual_device_id": tid,
            "revision": target["revision"],
            "observed_at": NOW,
            "capability": name,
            "state": "completed",
            "evidence": "simulated_observation",
        }
        if rid:
            out["request_id"] = rid
        if name == "label_print_v1":
            # Stub of the pool. Production must delegate to the existing producer.
            matches = (
                snapshot["ready"]
                and snapshot["observed_at"] <= NOW < snapshot["valid_until"]
                and targets[snapshot["target_id"]].get("via_pool") == tid
                and all(snapshot["details"]["paper"][k] == v for k, v in p["paper"].items())
            )
            out.update(
                actual_device_id=snapshot["target_id"] if matches else None,
                state="submitted" if matches else "queued",
                evidence="simulated_spool" if matches else "none",
            )
            payload = {
                "status": out["state"],
                "pages": len(p["codes"]),
                "printer_number": 1 if matches else None,
                "queue": "SIM" if matches else None,
                "spool_job": "SIM-1" if matches else None,
                "cups_state": None,
                "physical_output": "unknown",
            }
        elif name == "weight_read_v1":
            payload = {
                "net_g": "59.6500",
                "stable": True,
                "sampled_at": NOW,
                "reading_id": "91877e01-ec25-4e38-921e-89f0fadf6324",
            }
        elif name == "scan_once_v1":
            payload = {"code": "P000001", "observed_at": NOW}
        elif name == "camera_capture_v1":
            preset = b["facts"]["presets"][p["preset"]]
            payload = {
                "artifact_id": "img-sim-" + rid,
                "mime_type": "image/" + p["format"],
                "width_px": preset["width_px"],
                "height_px": preset["height_px"],
                "captured_at": NOW,
            }
        elif name in ("print3d_control_v1", "arm_program_v1", "vehicle_pause_v1"):
            payload = {"command": p["command"], "accepted": True}
            out.update(state="submitted", evidence="simulated_ack")
        elif name in ("arm_trajectory_v1", "mobile_navigate_v1"):
            payload = None
            out.update(state="running", evidence="simulated_goal")
        elif name == "light_set_v1":
            out.update(evidence="simulated_setpoint")
            payload = {"channel": p["channel"], "set_pct": p["brightness_pct"], "readback_pct": None}
        elif name == "input_changed_v1":
            if "cursor" in data and data["cursor"] != "sim-1":
                raise ValueError("CURSOR_EXPIRED")
            out["next_cursor"] = "sim-1"
            payload = None if "cursor" in data else {"channel": p["channel"], "active": True}
        elif name == "seed_count_v1":
            if p["tolerance"] >= p["target_count"]:
                raise ValueError("INVALID_ARGUMENT tolerance")
            out.update(state="running", evidence="simulated_start_ack", progress={"counted": 0})
            payload = None
        else:
            raise ValueError("ADAPTER_MISSING")
        out["result"] = payload
        check(response(c), out)
        if rid:
            history[rid] = (name, deepcopy(data), out)
        return out

    return server


async def main():
    async with create_connected_server_and_client_session(build_demo()) as client:
        print("SIMULATION | MCP tools:", ", ".join(t.name for t in (await client.list_tools()).tools))
        for c in load("examples/calls.json"):
            result = await client.call_tool(c["name"], c["arguments"])
            if result.isError:
                raise RuntimeError(result.content)
            print(json.dumps(result.structuredContent, ensure_ascii=False))


if __name__ == "__main__":
    asyncio.run(main())
