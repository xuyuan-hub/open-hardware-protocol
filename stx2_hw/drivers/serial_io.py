"""Serial scales with Anheng ASCII output and line-based serial scanners."""

import os
import re
import stat
import subprocess
import sys
import time
from contextlib import contextmanager
from uuid import uuid4

from ..journal import now
from .basic import Refused, env

WEIGHT = re.compile(rb"ST,(NT|TR|GS),([+-]) *([0-9]+)(?:\.([0-9]+))? *(kg|g)\r\n")
OTHER = re.compile(rb"(US|OL),(NT|TR|GS),[ -~]*\r\n")


def net_units(frame):
    """Strict, lossless conversion to ten-thousandths of a gram."""
    if len(frame) > 64:
        raise Refused("INVALID_FRAME")
    if m := OTHER.fullmatch(frame):
        raise Refused("OVERLOAD" if m[1] == b"OL" else "UNSTABLE")
    m = WEIGHT.fullmatch(frame)
    if not m:
        raise Refused("INVALID_FRAME")
    if m[1] != b"NT" or m[2] == b"-":
        raise Refused("NOT_NET")
    digits = 7 if m[5] == b"kg" else 4
    fraction = m[4] or b""
    if len(fraction) > digits:
        raise Refused("PRECISION_UNSUPPORTED")
    n = int(m[3] + fraction.ljust(digits, b"0"))
    if not n:
        raise Refused("WAIT_EMPTY")
    return n


def port_name(d):
    port = env(d, "port_env")
    if os.name == "nt":
        if not re.fullmatch(r"COM[1-9][0-9]*", port, re.I):
            raise Refused("PORT_NOT_BOUND")
    elif (
        not port.startswith("/dev/")
        or not os.path.realpath(port).startswith("/dev/")
        or not re.fullmatch(r"/dev/(cu\.[^/]+|tty[^/]+|serial/by-(?:id|path)/[^/]+|pts/\d+)", port)
    ):
        raise Refused("PORT_NOT_BOUND")
    return port


def status(d):
    from serial.tools.list_ports import comports

    port = port_name(d)
    if os.name == "nt":
        present = any(p.device.casefold() == port.casefold() for p in comports())
    else:
        present = os.path.exists(port) and stat.S_ISCHR(os.stat(port).st_mode)
    return {"port_present": present, "measurement_verified": False}


@contextmanager
def connection(d, timeout):
    try:
        import serial
    except ImportError as exc:
        raise Refused("INSTALL_BENCH_EXTRA") from exc

    port = port_name(d)
    if os.name == "posix" and (not os.path.exists(port) or not stat.S_ISCHR(os.stat(port).st_mode)):
        raise Refused("PORT_NOT_BOUND")
    if sys.platform == "darwin" and port.startswith(("/dev/cu.", "/dev/tty.")):
        # The open file check matters for a port already owned by another application.
        suffix = port.split(".", 1)[1]
        busy = subprocess.run(
            ["/usr/sbin/lsof", "-t", "/dev/cu." + suffix, "/dev/tty." + suffix],
            capture_output=True,
            timeout=4,
        )
        if busy.stdout.strip() or busy.returncode not in (0, 1):
            raise Refused("PORT_BUSY")
    try:
        with serial.Serial(
            port,
            baudrate=d["baudrate"],
            bytesize=8,
            parity="N",
            stopbits=1,
            timeout=timeout,
            write_timeout=timeout,
            exclusive=True if sys.platform.startswith("linux") else None,
        ) as stream:
            if sys.platform == "darwin":
                import fcntl
                import termios

                fcntl.ioctl(stream.fileno(), termios.TIOCEXCL)
            stream.reset_input_buffer()
            yield stream
    except (OSError, serial.SerialException) as exc:
        raise Refused("SERIAL_UNAVAILABLE") from exc


def read_weight(d, max_age_ms):
    timeout = d["timeout_ms"] / 1000
    previous = None
    with connection(d, timeout) as stream:
        for i in range(d["stable_samples"]):
            if d["mode"] == "answer":
                if i:
                    time.sleep(0.20)
                if stream.write(b"R") != 1:
                    raise Refused("SERIAL_UNAVAILABLE")
            frame = stream.read_until(b"\r\n", size=65)
            if (
                i == 0
                and d["mode"] == "continuous"
                and frame.endswith(b"\r\n")
                and not frame.startswith((b"ST,", b"US,", b"OL,"))
                and len(frame) <= 64
            ):
                # The first read can start in the middle of a continuous frame.
                frame = stream.read_until(b"\r\n", size=65)
            observed = time.monotonic()
            sampled = now()
            if not frame.endswith(b"\r\n"):
                raise Refused("INCOMPLETE_FRAME")
            units = net_units(frame)
            if previous is not None and previous != units:
                raise Refused("UNSTABLE")
            previous = units
    if (time.monotonic() - observed) * 1000 > max_age_ms:
        raise Refused("SAMPLE_STALE")
    return {
        "reading_id": str(uuid4()),
        "net_g": f"{units // 10000}.{units % 10000:04d}",
        "stable": True,
        "sampled_at": sampled,
    }


def scan(d, timeout_ms):
    timeout = timeout_ms / 1000
    deadline = time.monotonic() + timeout
    with connection(d, timeout) as stream:
        stream.timeout = max(0, deadline - time.monotonic())
        frame = stream.read_until(b"\n", size=1027)
    if not frame.endswith(b"\n") or time.monotonic() > deadline:
        raise Refused("NO_CODE")
    try:
        code = frame[:-1].removesuffix(b"\r").decode("utf-8")
    except UnicodeError as exc:
        raise Refused("INVALID_FRAME") from exc
    if not code.isprintable() or not 1 <= len(code) <= 256:
        raise Refused("INVALID_FRAME")
    return {"code": code, "observed_at": now()}
