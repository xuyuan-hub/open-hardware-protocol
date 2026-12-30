"""Operator-only setup. These commands are not MCP tools."""

import argparse
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

from . import bench
from .drivers import camera, labels
from .protocol import check
from .station import station


def build():
    if sys.platform != "darwin":
        raise SystemExit("AVFoundation requires macOS")
    folder = camera.HELPER.parent
    folder.mkdir(exist_ok=True, mode=0o700)
    with tempfile.TemporaryDirectory(dir=folder) as temp:
        binary = Path(temp) / "uvc"
        subprocess.run(["/usr/bin/swiftc", "-O", camera.SOURCE, "-o", binary], check=True)
        os.chmod(binary, 0o700)
        binary.replace(camera.HELPER)
    print("Built the local UVC helper. No image captured.")


def inventory(category):
    if category == "ports":
        from serial.tools.list_ports import comports

        return [p.device for p in comports()]
    if category == "queues":
        if sys.platform == "win32":
            import win32print as spool

            return [
                r[2] for r in spool.EnumPrinters(spool.PRINTER_ENUM_LOCAL | spool.PRINTER_ENUM_CONNECTIONS)
            ]
        result = subprocess.run(
            ["/usr/bin/lpstat", "-p"],
            capture_output=True,
            text=True,
            timeout=8,
            env={**os.environ, "LC_ALL": "C"},
            check=True,
        )
        return [line.split()[1] for line in result.stdout.splitlines() if line.startswith("printer ")]
    if sys.platform == "darwin":
        return camera.mac_list()
    if sys.platform.startswith("linux"):
        return [str(p) for pattern in ("video[0-9]*", "v4l/by-id/*") for p in Path("/dev").glob(pattern)]
    raise SystemExit("Configure the checked DirectShow index locally. Enumeration by capture is disabled.")


def preview(config, printer, code, output):
    caps, _, devices = station(json.loads(config.read_text(encoding="utf-8")))
    d = devices.get(printer)
    if not d or d["driver"] not in bench.PRINTERS:
        raise SystemExit("Supply a label printer target_id, not a pool.")
    params = {"paper": d["paper"], "codes": [code]}
    check(caps["label_print_v1"]["inputSchema"], params)
    data = labels.render(d, params)
    with output.open("xb") as f:
        f.write(data)
    print("Wrote a single PDF preview. No printer contacted.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="op", required=True)
    sub.add_parser("build-camera", help="compile bundled AVFoundation helper on macOS 14+")
    sub.add_parser("list", help="show private local identifiers").add_argument(
        "category", choices=["queues", "ports", "cameras"]
    )
    p = sub.add_parser("preview", help="produce a sample PDF without submitting it")
    p.add_argument("config", type=Path)
    p.add_argument("printer")
    p.add_argument("output", type=Path)
    p.add_argument("--code", default="EXAMPLE-01")
    args = parser.parse_args()
    if args.op == "build-camera":
        build()
    elif args.op == "list":
        print(json.dumps(inventory(args.category), ensure_ascii=False, indent=2))
    else:
        preview(args.config, args.printer, args.code, args.output)


if __name__ == "__main__":
    main()
