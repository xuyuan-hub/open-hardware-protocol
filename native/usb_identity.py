"""OHP USB identity for local connectors. Never export a serial, port or device path."""
import hashlib
import json
from pathlib import Path
import plistlib
import re
import shlex
import subprocess
import sys
from urllib.parse import parse_qs, urlsplit


def usb(vid, pid, serial):
    if not isinstance(serial, str) or not serial.isascii():
        return None
    serial = serial.strip().upper()
    if (not 0 < vid <= 0xffff or not 0 <= pid <= 0xffff
            or not re.fullmatch(r"[!-~]{4,126}", serial) or set(serial).intersection("&/\\")
            or len(set(serial)) == 1
            or serial in {"NONE", "NULL", "UNKNOWN", "DEFAULT", "SERIAL", "NOSERIAL", "SERIALNUMBER"}
            or serial in "0123456789ABCDEF" or serial in "1234567890"):
        return None
    canonical = f"ohp:usb:v1\0{vid:04x}:{pid:04x}\0{serial}"
    return "ohp:usb:v1:" + hashlib.sha256(canonical.encode("ascii")).hexdigest()


def _run(*args):
    return subprocess.check_output(args, timeout=5, stderr=subprocess.DEVNULL)


def _mac():
    nodes = plistlib.loads(_run("/usr/sbin/ioreg", "-a", "-r", "-c", "IOUSBHostDevice"))
    seen = set()
    while nodes:
        node = nodes.pop()
        key = node.get("IORegistryEntryID")
        if key is not None and key in seen:
            continue
        seen.add(key)
        nodes.extend(node.get("IORegistryEntryChildren", []))
        if "USB Serial Number" in node:
            yield node.get("idVendor", 0), node.get("idProduct", 0), node["USB Serial Number"]


def _linux():
    for path in Path("/sys/bus/usb/devices").iterdir():
        try:
            serial = (path / "serial").read_text()
            yield int((path / "idVendor").read_text(), 16), int((path / "idProduct").read_text(), 16), serial
        except (OSError, ValueError):
            continue


def _cups(uri, devices):
    parts = urlsplit(uri)
    values = parse_qs(parts.query, keep_blank_values=True).get("serial", [])
    if parts.scheme != "usb" or len(values) != 1 or not values[0].strip():
        return None
    found = [(v, p, s) for v, p, s in devices if s.strip().upper() == values[0].strip().upper()]
    return usb(*found[0]) if len(found) == 1 else None


def _instance(instance, capabilities):
    # CM_DEVCAP_UNIQUEID distinguishes a serial from a location-generated instance.
    match = re.fullmatch(r"USB\\VID_([0-9A-F]{4})&PID_([0-9A-F]{4})\\([^\\]+)", instance, re.I)
    if match and capabilities & 0x10:
        return usb(int(match[1], 16), int(match[2], 16), match[3])
    return None


def _windows(queue):
    import ctypes as ct
    import winreg
    import win32com.client

    try:
        wmi = win32com.client.GetObject(r"winmgmts:\\.\root\cimv2")
        rows = wmi.ExecQuery("SELECT Name,PNPDeviceID,PortName FROM Win32_Printer")
        links = [(p.PNPDeviceID, p.PortName) for p in rows if p.Name == queue]
    except Exception:
        return None
    if len(links) != 1:
        return None
    instance, port = links[0]
    if not instance or not re.fullmatch("USB[0-9]+", port or "", re.I):
        return None
    cfg = ct.WinDLL("cfgmgr32")
    node = ct.c_ulong()
    if cfg.CM_Locate_DevNodeW(ct.byref(node), ct.c_wchar_p(instance), 0):
        return None
    for _ in range(6):
        # Stop at the first physical USB device, never use a hub as printer identity.
        if re.match(r"USB\\VID_", instance, re.I) and "&MI_" not in instance.upper():
            with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, "SYSTEM\\CurrentControlSet\\Enum\\" + instance) as key:
                return _instance(instance, winreg.QueryValueEx(key, "Capabilities")[0])
        if not instance.upper().startswith(("USBPRINT\\", "USB\\VID_", "SWD\\PRINTENUM\\")):
            return None
        parent = ct.c_ulong()
        buffer = ct.create_unicode_buffer(512)
        if cfg.CM_Get_Parent(ct.byref(parent), node, 0) or cfg.CM_Get_Device_IDW(parent, buffer, len(buffer), 0):
            return None
        instance, node = buffer.value, parent
    return None


def identify(queue):
    try:
        if sys.platform == "win32":
            return _windows(queue)
        options = shlex.split(_run("/usr/bin/lpoptions", "-p", queue).decode())
        uri = dict(opt.split("=", 1) for opt in options if "=" in opt).get("device-uri", "")
        return _cups(uri, _mac() if sys.platform == "darwin" else _linux())
    except (OSError, ValueError, TypeError, ImportError, subprocess.SubprocessError, plistlib.InvalidFileException):
        return None


if __name__ == "__main__":
    print(json.dumps(identify(sys.stdin.buffer.read().decode("utf-8"))))
