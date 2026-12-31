"""Move a Scientex label printer to this workstation. Requires the local OHP v2.3 gateway."""
import argparse
import base64
from getpass import getpass
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError, URLError

if __package__:
    from . import recognize, station
else:
    import recognize, station

WINDOWS = sys.platform == "win32"
CONFIG = "windows.json" if WINDOWS else "cups.json"


def configure(template, registration):
    config = json.loads(template.read_text(encoding="utf-8"))
    device = config["devices"][1]
    number = registration["number"]
    device.update(target_id=f"label-{number}", printer_number=number, title=f"{number:02} 号标签机",
                  station_id=registration["agent"], paper={k: float(v) for k, v in registration["paper"].items()})
    return config


def submit(device, pdf, request_id):
    # Original PDFs are already laid out by Scientex. Do not turn them back into label codes.
    if WINDOWS:
        import winprint
        winprint.probe(device)
        return winprint.submit(device, pdf, request_id)
    queue = os.environ[device["queue_env"]]
    w, h = (device["paper"][k]*72/25.4 for k in ("width_mm", "feed_mm"))
    size = f"Custom.{w:.6f}x{h:.6f}"
    cmd = ["/usr/bin/lp", "-d", queue, "-n", "1", "-t", f"Scientex {request_id}"]
    for opt in (f"media={size}", f"PageSize={size}", "orientation-requested=3", "print-scaling=none",
                "job-sheets=none,none", "number-up=1", "AutoRotate=0", "ImageRotateAngle=0"):
        cmd.extend(["-o", opt])
    result = subprocess.run(cmd + ["-"], input=pdf, stdout=subprocess.PIPE, check=True,
                            timeout=35, env={**os.environ, "LC_ALL": "C"})
    match = re.search(r"(?:^|\s)" + re.escape(queue) + r"-([1-9][0-9]{0,9})(?:\s|$)", result.stdout.decode())
    if not match:
        raise RuntimeError("未收到打印任务号")
    return match[1]


def ready(gateway, device, expected=None):
    report = gateway.call("read_device_status", target_id=device["target_id"])
    details = report["details"]
    if expected and report["ready"]:
        if details.get("hardware_id") != expected:
            return False
    return (report["ready"] is True and report["target_id"] == device["target_id"]
            and details["printer_number"] == device["printer_number"]
            and all(float(details["paper"][k]) == v for k, v in device["paper"].items()))


def dispatch(gateway, device, job, expected=None):
    queue = device["target_id"]
    receipt = {"queue": queue, "claim": job["claim"]}
    try:
        pdf = base64.b64decode(job["pdf"], validate=True)
        if (not pdf.startswith(b"%PDF-") or sha256(pdf).hexdigest() != job["digest"]
                or {k: float(v) for k, v in job["paper"].items()} != device["paper"]
                or not ready(gateway, device, expected)):
            raise RuntimeError("文件、纸张或设备状态不符")
        spool = submit(device, pdf, job["id"])
        if not re.fullmatch("[1-9][0-9]{0,9}", spool):
            raise RuntimeError("打印任务号无效")
        receipt.update(status="submitted", spool_job=f"{queue}-{spool}")
    except Exception:
        # Submission may have succeeded. Only the receipt can be retried.
        receipt.update(status="review", detail="请检查打印机、系统队列和实际出纸情况")
    return {"shared_job": job["id"], "receipt": receipt}


def run(gateway, config, registration, pending):
    profile, control = gateway.profile(config["devices"][0]["target_id"])
    device = config["devices"][1]
    if not control or [d["station_id"] for d in profile["devices"]] != [registration["agent"]]:
        raise RuntimeError("请检查本机 OHP 网关和打印权限。")
    agent, key = registration["agent"], registration["key"]
    expected = registration.get("hardware_id")
    was_ready = None
    while True:
        try:
            if pending.exists():
                station.post(agent, key, "receipt", json.loads(pending.read_text(encoding="utf-8")))
                pending.unlink()
            online = ready(gateway, device, expected)
            payload = {"shared_ready": online}
            if expected:
                payload["hardware_id"] = expected if online else None
            reply = station.post(agent, key, "poll", payload)
            if expected and online and not was_ready and reply.get("detached"):
                # Reconnecting to a former computer still requires a fresh admin decision.
                return
            job = reply["job"]
            if job:
                station.write_private(pending, json.dumps(dispatch(gateway, device, job, expected)))
                continue
            if was_ready != online:
                print("打印机已就绪。" if online else "打印机未就绪，请检查设备、连接和标签纸。")
                was_ready = online
            time.sleep(3)
        except (URLError, TimeoutError, ConnectionError) as exc:
            if isinstance(exc, HTTPError) and exc.code < 500:
                raise
            print("暂时连不上服务器，10 秒后重试。")
            time.sleep(10)


def main():
    parser = argparse.ArgumentParser(description="将已有的 Scientex 标签打印机连接到本机")
    parser.add_argument("--gateway", default="open-hardware")
    parser.add_argument("--queue", help="本机打印队列名")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--enroll", action="store_true", help="只登记原打印机的硬件标识")
    mode.add_argument("--pair", action="store_true", help="重新识别本机设备")
    mode.add_argument("--manual", action="store_true", help="无硬件标识时使用连接码")
    args = parser.parse_args()
    folder = Path.home() / ".scientex-hardware"
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    settings, pending = folder / "printer.json", folder / "printer.receipt"
    approval = folder / ("enroll.pending" if args.enroll else "connection.pending")
    if not args.enroll and not shutil.which(args.gateway):
        raise RuntimeError("请安装 OHP 网关，或用 --gateway 指定程序路径。")
    if args.enroll or args.pair or args.manual or not settings.exists() or approval.exists():
        if pending.exists() and not args.enroll:
            raise RuntimeError("仍有打印回执未上传，请先不带 --pair 运行。")
        if not args.manual:
            state = json.loads(approval.read_text()) if approval.exists() else None
            if not state or args.pair or state["expires"] <= time.time():
                state = recognize.request(approval, args.queue, args.enroll, args.gateway)
            result = recognize.wait(approval, state, args.gateway)
            if result is None:
                return
            station.write_private(settings, json.dumps(result))
            approval.unlink()
    if args.manual:
        queue = args.queue or input("本机打印机队列名：").strip()
        if not queue or not queue.isprintable() or (not WINDOWS and not re.fullmatch(r"[A-Za-z0-9._-]{1,128}", queue)):
            raise RuntimeError("请检查系统队列名。")
        agent, key = "relay-"+secrets.token_hex(12), secrets.token_urlsafe(32)
        host = socket.gethostname()[:64]
        code = getpass("连接码：").strip()
        registration = station.post(agent, key, "register", {"computer": host, "connection_code": code,
                                     "connection": "Windows GDI" if WINDOWS else "CUPS"})
        registration.update(agent=agent, key=key, queue=queue)
        station.write_private(settings, json.dumps(registration))
        approval.unlink(missing_ok=True)
        print("请在网页上核对电脑名称", host)
    while True:
        registration = json.loads(settings.read_text(encoding="utf-8"))
        config = configure(Path(__file__).with_name(CONFIG), registration)
        os.environ[config["devices"][1]["queue_env"]] = registration["queue"]
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "printer.json"
            path.write_text(json.dumps(config), encoding="utf-8")
            cmd = [args.gateway, "--config", str(path), "--enable-control"]
            with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8") as process:
                run(station.Gateway(process), config, registration, pending)
        state = recognize.request(approval, registration["queue"], False, args.gateway)
        result = recognize.wait(approval, state, args.gateway)
        station.write_private(settings, json.dumps(result))
        approval.unlink()


if __name__ == "__main__":
    try:
        main()
    except HTTPError as exc:
        raise SystemExit("授权已失效，请重新识别设备或使用新连接码。" if exc.code == 401
                         else f"连接失败（HTTP {exc.code}），请检查设备登记状态。")
    except (RuntimeError, OSError) as exc:
        raise SystemExit(str(exc))
    except KeyboardInterrupt:
        pass
