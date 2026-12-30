"""CUPS queue, PDF submission and IPP job verification. No default queue."""

import os
import plistlib
import re
import shlex
import subprocess
import sys
from getpass import getuser
from pathlib import Path
from urllib.parse import parse_qs, unquote, urlsplit

from .basic import Refused, env
from .label_pdf import PT

STATES = dict(
    enumerate(("pending", "held", "processing", "stopped", "canceled", "aborted", "completed"), 3)
)
QUERY = b"""{
  OPERATION Get-Job-Attributes
  GROUP operation
  ATTR charset attributes-charset utf-8
  ATTR language attributes-natural-language en
  ATTR uri job-uri $uri
  ATTR name requesting-user-name $user
  ATTR keyword requested-attributes job-id,job-name,job-printer-uri,job-state
  STATUS successful-ok
  EXPECT job-state
}
"""


def run(*args, data=None, timeout=6):
    return subprocess.run(
        args, input=data, capture_output=True, timeout=timeout, env={**os.environ, "LC_ALL": "C"}
    )


def usb_attached(serial):
    if sys.platform == "darwin":
        p = run("/usr/sbin/ioreg", "-a", "-r", "-c", "IOUSBHostDevice")
        if p.returncode:
            return False
        nodes = plistlib.loads(p.stdout)
        seen = []
        while nodes:
            node = nodes.pop()
            if "USB Serial Number" in node:
                seen.append(str(node["USB Serial Number"]))
            nodes.extend(node.get("IORegistryEntryChildren", []))
        return seen.count(serial) == 1
    if sys.platform.startswith("linux"):
        values = []
        for path in Path("/sys/bus/usb/devices").glob("*/serial"):
            try:
                values.append(path.read_text().strip())
            except OSError:
                continue
        return values.count(serial) == 1
    return False


def queue_name(d):
    queue = env(d, "queue_env")
    if not re.fullmatch(r"[\w.][\w.-]{0,126}", queue):
        raise Refused("INVALID_QUEUE")
    return queue


def probe(d):
    q = queue_name(d)
    p = run("/usr/bin/lpoptions", "-p", q)
    if p.returncode:
        raise Refused("QUEUE_UNAVAILABLE")
    opt = dict(word.split("=", 1) for word in shlex.split(p.stdout.decode()) if "=" in word)
    uri = opt.get("device-uri", "")
    if "device_uri_env" in d and uri != env(d, "device_uri_env"):
        raise Refused("PRINTER_CHANGED")
    if (
        opt.get("printer-state") not in ("3", "4")
        or opt.get("printer-is-accepting-jobs") != "true"
        or any(
            s in opt.get("printer-state-reasons", "")
            for s in (
                "offline",
                "media-empty",
                "media-needed",
                "cover-open",
                "door-open",
                "paused",
                "media-jam",
            )
        )
    ):
        raise Refused("QUEUE_NOT_READY")
    binding = urlsplit(uri)
    if binding.scheme == "usb":
        serials = parse_qs(binding.query).get("serial", [])
        if serials:
            if len(serials) != 1 or not usb_attached(serials[0]):
                raise Refused("USB_UNAVAILABLE")
            return "usb_serial"
    return "system_queue"


def submit(d, document, rid):
    queue = queue_name(d)
    paper = d["paper"]
    width, feed = (paper[n] * PT for n in ("width_mm", "feed_mm"))
    media = d.get("media", f"Custom.{width:.6f}x{feed:.6f}")
    options = {
        "media": media,
        "PageSize": media,
        "orientation-requested": "3",
        "print-scaling": "none",
        "job-sheets": "none,none",
        "number-up": "1",
        "AutoRotate": "0",
        "ImageRotateAngle": "0",
    }
    args = ["/usr/bin/lp", "-d", queue, "-n", "1", "-t", f"STX2 {rid}"]
    for k, v in options.items():
        args.extend(["-o", f"{k}={v}"])
    p = run(*args, "-", data=document, timeout=35)
    # An ambiguous return after lp started is never safe to resubmit.
    m = re.search(
        rf"(?<![A-Za-z0-9_.-]){re.escape(queue)}-([1-9][0-9]{{0,9}})(?![0-9])",
        p.stdout.decode(errors="replace"),
    )
    if p.returncode or not m:
        raise RuntimeError("MISSING_SPOOL_RECEIPT")
    return m[1]


def job_state(d, number, rid):
    queue = queue_name(d)
    p = run(
        "/usr/bin/ipptool",
        "-X",
        "-d",
        f"user={getuser()}",
        f"ipp://localhost/jobs/{int(number)}",
        "/dev/stdin",
        data=QUERY,
    )
    if p.returncode:
        return None
    for group in plistlib.loads(p.stdout)["Tests"][0]["ResponseAttributes"]:
        printer_path = unquote(urlsplit(group.get("job-printer-uri", "")).path)
        if (
            group.get("job-id") == int(number)
            and group.get("job-name") == f"STX2 {rid}"
            and printer_path == f"/printers/{queue}"
        ):
            return STATES.get(group.get("job-state"))
    return None
