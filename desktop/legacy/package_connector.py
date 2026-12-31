"""Package the optional command-line connector from an OHP source checkout."""
from pathlib import Path
import sys
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED

here = Path(__file__).resolve().parent
root = here.parents[1]
if len(sys.argv) != 2:
    raise SystemExit("Usage: python3 package_connector.py /path/to/Scientex-Printer.zip")

files = {p.name: p.read_bytes() for p in (
    here / "connect.py", here / "recognize.py", here / "station.py", here / "cups.json",
    here / "windows.json", here / "换机说明.txt", root / "native/winprint.py", root / "LICENSE",
)}
for action, flag in (("登记硬件标识"," --enroll"), ("连接打印机","")):
    files[action+".command"] = ('#!/bin/sh\ncd "$(dirname "$0")" || exit 1\n'
                              'export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"\n'
                              f'exec python3 connect.py{flag}\n').encode()
    files[action+".cmd"] = (f'@echo off\r\ncd /d "%~dp0"\r\npython connect.py{flag}\r\npause\r\n').encode()
with ZipFile(sys.argv[1], "w") as package:
    for name, data in files.items():
        entry = ZipInfo(name)
        entry.create_system = 3
        entry.external_attr = (0o100755 if name.endswith(".command") else 0o100644) << 16
        package.writestr(entry, data, compress_type=ZIP_DEFLATED)
