"""Build the public device directory without exposing host-specific identifiers."""

import os
import re

from . import PROTOCOL
from .protocol import check, load

PRINTERS = {"cups_label", "windows_label"}
SERIAL = {"serial_scale", "serial_scanner"}
LOCAL = PRINTERS | SERIAL | {"label_pool", "uvc"}
COMMON = {"target_id", "title", "revision", "location"}
DEVICE = COMMON | {"station_id", "manufacturer", "model"}
SERIAL_FIELDS = {"port_env", "baudrate", "timeout_ms"}


def require(value, key):
    if not value:
        raise ValueError("BAD_STATION " + key)


def bounded(n, low, high, key):
    require(type(n) is int and low <= n <= high, key)


def fields(d, extra, allowed, optional=()):
    required = (COMMON if d["driver"] == "label_pool" else DEVICE) | {"driver", "permit"} | extra
    require(required <= d.keys() <= required | set(optional), "fields")
    permit = d["permit"]
    require(
        isinstance(permit, list)
        and all(isinstance(k, str) and k in allowed for k in permit)
        and len(permit) == len(set(permit)),
        "permit",
    )
    for k in d:
        if k.endswith("_env"):
            require(isinstance(d[k], str) and re.fullmatch(r"[A-Z_][A-Z0-9_]{0,99}", d[k]), k)


def binding(name, limits=None, facts=None):
    b = {"name": name, "version": load(f"capabilities/{name}.json")["version"]}
    if limits:
        b["inputConstraints"] = {"properties": limits}
    if facts:
        b["facts"] = facts
    return b


def registration(d):
    kind = d["driver"]
    pool = kind == "label_pool"
    permit = d.get("permit")
    bindings = []
    public = {key: d[key] for key in (COMMON if pool else DEVICE) if key in d}
    if pool:
        fields(d, {"max_labels"}, {"print"})
        require(permit == ["print"], "pool permit")
        bounded(d["max_labels"], 1, 22000, "max_labels")
        bindings.append(binding("label_print_v1", {"codes": {"maxItems": d["max_labels"]}}))
        device_type, description = (
            "label_printer",
            "同一工位共享的系统标签队列。按横向纸宽、走纸长度精确选机。",
        )
    elif kind in PRINTERS:
        windows = kind == "windows_label"
        fields(
            d,
            {"queue_env", "printer_number", "via_pool", "paper"},
            {"print"},
            {"layout"} if windows else {"layout", "media", "device_uri_env"},
        )
        bounded(d["printer_number"], 1, 99999, "printer_number")
        props = load("capabilities/label_print_v1.json")["inputSchema"]["properties"]
        check(props["paper"], d["paper"])
        if "layout" in d:
            check(props["layout"], d["layout"])
        if "media" in d:
            require(
                isinstance(d["media"], str) and re.fullmatch(r"[a-zA-Z0-9_.-]{1,128}", d["media"]), "media"
            )
        public.update(connection="Windows GDI" if windows else "CUPS", via_pool=d["via_pool"])
        paper = d["paper"]
        description = f"标签机 {d['printer_number']}，纸宽 {paper['width_mm']} mm，走纸 {paper['feed_mm']} mm。由设备池派单。"
        device_type = "label_printer"
    elif kind in SERIAL:
        scale = kind == "serial_scale"
        fields(
            d,
            SERIAL_FIELDS | ({"mode", "stable_samples"} if scale else set()),
            {"read"} if scale else {"scan"},
        )
        bounded(d["baudrate"], 300, 1000000, "baudrate")
        bounded(d["timeout_ms"], 100, 10000, "timeout_ms")
        public["connection"] = "RS-232 / USB serial 8N1"
        if scale:
            require(d["mode"] in ("continuous", "answer"), "mode")
            bounded(d["stable_samples"], 2, 10, "stable_samples")
            device_type, description = "scale", "安衡格式串口秤，连续多帧一致才返回稳定净重。"
            if permit:
                bindings.append(
                    binding(
                        "weight_read_v1", facts={"mode": d["mode"], "stable_samples": d["stable_samples"]}
                    )
                )
        else:
            device_type, description = "scanner", "串口扫码器，等待读取窗口内的第一条完整文本。"
            if permit:
                bindings.append(binding("scan_once_v1", {"timeout_ms": {"maximum": d["timeout_ms"]}}))
    else:
        fields(d, {"camera_env", "backend", "presets"}, {"capture", "scan"}, {"scan_preset"})
        require(d["backend"] in ("avfoundation", "v4l2", "dshow"), "camera backend")
        presets = d["presets"]
        require(isinstance(presets, dict) and presets, "presets")
        for key, size in presets.items():
            require(
                re.fullmatch(r"[A-Za-z0-9_-]{1,48}", key)
                and isinstance(size, dict)
                and set(size) == {"width_px", "height_px"},
                "preset",
            )
            for side in size.values():
                bounded(side, 1, 16384, "camera dimensions")
            require(size["width_px"] * size["height_px"] <= 50_000_000, "frame size")
        if "capture" in permit:
            bindings.append(
                binding(
                    "camera_capture_v1",
                    {
                        "preset": {"enum": list(presets)},
                        "exposure": {"properties": {"mode": {"const": "auto"}}},
                    },
                    {"presets": presets},
                )
            )
        if "scan" in permit:
            require(d.get("scan_preset") in presets, "scan_preset")
            bindings.append(binding("scan_once_v1", facts={"format": "QR", "preset": d["scan_preset"]}))
        public["connection"] = "USB UVC / " + d["backend"]
        device_type, description = "camera", "按本地绑定的相机和档位取一帧。不使用默认相机。"
    return {
        **public,
        "protocol": PROTOCOL,
        "target_kind": "pool" if pool else "device",
        "description": description,
        "device_type": device_type,
        "bindings": bindings,
    }


def key(d):
    """Catch duplicate bindings by both environment name and resolved local value."""
    kind = d["driver"]
    if kind == "label_pool":
        return ("pool", d["target_id"])
    attr = "port_env" if kind in SERIAL else "camera_env" if kind == "uvc" else "queue_env"
    val = os.environ.get(d[attr])
    if val and attr == "port_env" and val.startswith("/dev/"):
        val = os.path.realpath(val).replace("/dev/tty.", "/dev/cu.")
    if val and attr == "camera_env" and d["backend"] == "v4l2":
        val = os.path.realpath(val)
    if val and attr == "camera_env" and d["backend"] == "dshow" and val.isdigit():
        val = str(int(val))
    if val and attr == "port_env" and not val.startswith("/dev/"):
        val = val.casefold()
    if val and attr == "queue_env":
        val = val.casefold()
    return (attr, val or d[attr])


def connect_pools(entries, devices):
    numbers = set()
    for d in devices:
        if d["driver"] in PRINTERS:
            require(d["printer_number"] not in numbers, "printer_number collision")
            numbers.add(d["printer_number"])
    for e in entries:
        if e["target_kind"] != "pool":
            continue
        members = [
            {
                "target_id": d["target_id"],
                "printer_number": d["printer_number"],
                "paper": d["paper"],
                "enabled": "print" in d["permit"],
            }
            for d in devices
            if d.get("via_pool") == e["target_id"]
        ]
        require(members, "empty pool")
        e["bindings"][0]["facts"] = {"members": members, "routing": "width_mm + feed_mm"}
