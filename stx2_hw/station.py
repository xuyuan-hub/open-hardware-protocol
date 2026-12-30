"""Translate a trusted, local station file into publishable STX2 bindings."""

import math
import re
from urllib.parse import urlsplit

from . import PROTOCOL, bench
from .protocol import load, load_catalog

# Public device type, connection, capability and permitted transport schemes.
DRIVERS = {
    "octoprint": ("printer_3d", "OctoPrint HTTP", "print3d_control_v1", {"http", "https"}),
    "moonraker": ("printer_3d", "Moonraker HTTP", "print3d_control_v1", {"http", "https"}),
    "nav2": ("mobile_robot", "ROS 2 Nav2 / rosbridge", "mobile_navigate_v1", {"ws", "wss"}),
    "ros_arm": ("robot_arm", "ROS 2 JointTrajectory / rosbridge", "arm_trajectory_v1", {"ws", "wss"}),
    "ur_dashboard": ("robot_arm", "UR Dashboard TCP", "arm_program_v1", {"tcp"}),
    "vda5050": ("mobile_robot", "VDA 5050 2.1.0 / MQTT", "vehicle_pause_v1", {"mqtt", "mqtts"}),
}
PUBLIC = {"target_id", "revision", "station_id", "title", "manufacturer", "model", "location"}
EXTRA = {
    "octoprint": {"key_env"},
    "moonraker": {"key_env"},
    "nav2": {"action", "presets", "key_env"},
    "ros_arm": {"action", "presets", "joints", "joint_topic", "key_env"},
    "ur_dashboard": set(),
    "vda5050": {"serial", "user_env", "password_env"},
}


def require(condition, field):
    if not condition:
        raise ValueError("BAD_STATION " + field)


def numbers(values, count):
    return (
        isinstance(values, list)
        and len(values) == count
        and all(type(v) in (int, float) and math.isfinite(v) for v in values)
    )


def validate_presets(d):
    ros_name = r"/[A-Za-z_][A-Za-z_0-9]*(?:/[A-Za-z_][A-Za-z_0-9]*)*"
    require(re.fullmatch(ros_name, d.get("action", "")), "action")
    presets = d.get("presets")
    require(isinstance(presets, dict) and set(d["permit"]) <= presets.keys(), "presets")
    if d["driver"] == "ros_arm":
        joints = d.get("joints")
        require(re.fullmatch(ros_name, d.get("joint_topic", "")), "joint_topic")
        require(
            isinstance(joints, list)
            and 0 < len(joints) == len(set(joints))
            and all(re.fullmatch(r"[a-zA-Z_][a-zA-Z_0-9]*", j) for j in joints),
            "joints",
        )
    for v in presets.values():
        if d["driver"] == "nav2":
            require(set(v) == {"x_m", "y_m", "yaw_rad"} and numbers(list(v.values()), 3), "map goal")
        else:
            require(set(v) == {"points", "start_rad"} and numbers(v["start_rad"], len(joints)), "start_rad")
            require(isinstance(v["points"], list) and 1 <= len(v["points"]) <= 1024, "points")
            prev = 0
            for p in v["points"]:
                require(
                    set(p) == {"after_ms", "positions_rad"} and numbers(p["positions_rad"], len(joints)),
                    "positions_rad",
                )
                require(type(p["after_ms"]) is int and prev < p["after_ms"] <= 240000, "after_ms")
                prev = p["after_ms"]


def registration(d):
    kind = d.get("driver")
    if kind in bench.LOCAL:
        return bench.registration(d)
    require(kind in DRIVERS, "driver")
    required = PUBLIC | {"driver", "endpoint", "permit"}
    require(required <= d.keys() <= required | EXTRA[kind], "keys")
    device_type, connection, name, schemes = DRIVERS[kind]
    url = urlsplit(d["endpoint"])
    require(
        url.scheme in schemes
        and url.hostname
        and url.username is None
        and not url.query
        and not url.fragment
        and url.port != 0,
        "endpoint",
    )
    if kind in ("vda5050", "ur_dashboard"):
        require(url.path in ("", "/"), "endpoint")
    for key in (s for s in d if s.endswith("_env")):
        require(re.fullmatch(r"[A-Z_][A-Z_0-9]{0,99}", d[key]), key)
    if kind == "vda5050":
        for key in ("serial", "manufacturer"):
            require(isinstance(d.get(key), str) and re.fullmatch(r"[A-Za-z0-9_.-]+", d[key]), key)
        require(("user_env" in d) == ("password_env" in d), "mqtt credentials")
    permit = d["permit"]
    require(
        isinstance(permit, list)
        and len(set(permit)) == len(permit)
        and all(isinstance(p, str) for p in permit),
        "permit",
    )
    if kind in ("nav2", "ros_arm"):
        validate_presets(d)
    cap = load(f"capabilities/{name}.json")
    field = next(iter(cap["inputSchema"]["properties"]))
    from .protocol import check

    for value in permit:
        check(cap["inputSchema"], {field: value})
    bindings = (
        [
            {
                "name": name,
                "version": cap["version"],
                "inputConstraints": {"properties": {field: {"enum": permit}}},
            }
        ]
        if permit
        else []
    )
    return {
        **{k: d[k] for k in PUBLIC},
        "protocol": PROTOCOL,
        "target_kind": "device",
        "device_type": device_type,
        "connection": connection,
        "description": cap["description"] if permit else "只读状态。",
        "bindings": bindings,
    }


def station(config):
    require(set(config) == {"protocol", "devices"} and config["protocol"] == PROTOCOL, "protocol")
    devices = config["devices"]
    require(isinstance(devices, list) and devices, "devices")
    entries = [registration(d) for d in devices]
    bench.connect_pools(entries, devices)
    caps, targets = load_catalog(entries)
    aliases = set()
    for d in devices:
        # One binding per actuator within this station.
        key = (
            bench.key(d)
            if d["driver"] in bench.LOCAL
            else (d["endpoint"].rstrip("/"), d.get("action"), d.get("serial"))
        )
        require(key not in aliases, "duplicate endpoint")
        aliases.add(key)
    return caps, targets, {d["target_id"]: d for d in devices}
