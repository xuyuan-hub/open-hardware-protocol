"""Local UVC cameras. No remote sources, arbitrary paths or implicit camera selection."""

import io
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path
from uuid import uuid4

from ..journal import now
from .basic import Refused, env

HELPER = Path.home() / ".stx2-hardware" / "uvc-v1"
SOURCE = Path(__file__).with_name("uvc.swift")


def mac_list():
    if not HELPER.is_file():
        raise Refused("BUILD_CAMERA_HELPER")
    return json.loads(subprocess.run([HELPER, "list"], capture_output=True, timeout=6, check=True).stdout)


def source(d):
    value = env(d, "camera_env")
    backend = d["backend"]
    if backend == "avfoundation" and sys.platform == "darwin":
        return value
    if backend == "v4l2" and sys.platform.startswith("linux"):
        # Resolve stable /dev/v4l/by-id links locally. Never give a URL or a file to OpenCV.
        path = os.path.realpath(value)
        if re.fullmatch(r"/dev/video[0-9]+", path):
            return path
    if backend == "dshow" and sys.platform == "win32" and re.fullmatch("[0-9]{1,3}", value):
        return value
    raise Refused("CAMERA_NOT_BOUND")


def status(d):
    value = source(d)
    details = {"frame_verified": False, "backend": d["backend"]}
    if d["backend"] == "avfoundation":
        info = mac_list()
        device = next((cam for cam in info["devices"] if cam["id"] == value), None)
        if device is None:
            raise Refused("CAMERA_NOT_BOUND")
        if info["permission"] != 3:
            raise Refused("CAMERA_PERMISSION_REQUIRED")
        available = [
            name
            for name, size in d["presets"].items()
            if [size["width_px"], size["height_px"]] in device["sizes"]
        ]
        if not available:
            raise Refused("PRESET_UNAVAILABLE")
        details.update(available_presets=available, camera_present=True)
    elif d["backend"] == "v4l2":
        details["camera_present"] = os.path.exists(value)
    else:
        # Opening a DirectShow index would start acquisition, even during a status query.
        details["camera_present"] = None
    return details


def frame(d, preset, timeout):
    from PIL import Image

    value = source(d)
    mode = d["presets"][preset]
    size = (mode["width_px"], mode["height_px"])
    if d["backend"] == "avfoundation":
        if not HELPER.is_file():
            raise Refused("BUILD_CAMERA_HELPER")
        args = [HELPER, "capture", value]
    else:
        args = [sys.executable, "-m", "stx2_hw.drivers.uvc_worker", d["backend"], value]
    try:
        p = subprocess.run([*args, *map(str, size)], capture_output=True, timeout=timeout)
    except subprocess.TimeoutExpired as exc:
        raise Refused("CAPTURE_TIMEOUT") from exc
    if p.returncode:
        problem = p.stderr.strip()
        if problem in (
            b"CAMERA_NOT_BOUND",
            b"CAMERA_BUSY",
            b"PRESET_UNAVAILABLE",
            b"CAMERA_PERMISSION_DENIED",
        ):
            raise Refused(problem.decode("ascii"))
        raise Refused("PRESET_UNAVAILABLE" if p.returncode == 5 else "CAPTURE_FAILED")
    at = now()
    with Image.open(io.BytesIO(p.stdout), formats=("JPEG", "PNG")) as image:
        if image.size != size:
            raise Refused("PRESET_UNAVAILABLE")
        if image.convert("L").getextrema()[1] < 24:
            raise Refused("FRAME_DARK")
        pixels = image.convert("RGB")
        pixels.info.clear()
        return pixels, at


def capture(d, params, folder):
    image, at = frame(d, params["preset"], 35)
    ident = "img-" + str(uuid4())
    fmt = params["format"]
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    path = folder / (ident + "." + fmt)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        with os.fdopen(fd, "wb") as f:
            image.save(f, format=fmt.upper(), **({"quality": 97} if fmt == "jpeg" else {}))
    except BaseException:
        path.unlink(missing_ok=True)
        raise
    return {
        "artifact_id": ident,
        "mime_type": "image/" + fmt,
        "width_px": image.width,
        "height_px": image.height,
        "captured_at": at,
    }


def scan(d, timeout_ms):
    import zxingcpp
    from PIL import ImageFilter

    deadline = time.monotonic() + timeout_ms / 1000
    image, at = frame(d, d["scan_preset"], timeout_ms / 1000)
    gray = image.convert("L")
    values = set()
    for view in (gray, gray.filter(ImageFilter.UnsharpMask(radius=2, percent=180, threshold=2))):
        for code in zxingcpp.read_barcodes(view, formats=zxingcpp.BarcodeFormat.QRCode):
            if code.valid:
                values.add(code.text)
    if not values or time.monotonic() > deadline:
        raise Refused("NO_CODE")
    if len(values) != 1:
        raise Refused("AMBIGUOUS_CODE")
    value = values.pop()
    if not 1 <= len(value) <= 256 or not value.isprintable():
        raise Refused("INVALID_FRAME")
    return {"code": value, "observed_at": at}
