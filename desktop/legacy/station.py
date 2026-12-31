"""Scientex printer connector for an installed Open Hardware Protocol v2.1+ gateway.
Uses Python 3.11+ standard library only. Never forwards local drivers or queue bindings.
"""
import argparse
from getpass import getpass
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import time
from urllib.error import HTTPError, URLError
from urllib.request import build_opener, HTTPRedirectHandler, Request

ORIGIN = "https://tslab.sjtu.edu.cn"
SERVER = ORIGIN + "/inventory/api/v1/hardware/v2"
PROTOCOL = "open-hardware-protocol/2.0"
PRINT = "label_print_v2"


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


class Gateway:
    def __init__(self, process):
        self.process = process
        self.serial = 0
        self.rpc("initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                                "clientInfo": {"name": "scientex-station", "version": "1"}})
        self.rpc("notifications/initialized", {}, notify=True)

    def rpc(self, method, params, notify=False):
        self.serial += 1
        req = {"jsonrpc": "2.0", "method": method, "params": params}
        if not notify:
            req["id"] = self.serial
        print(json.dumps(req), file=self.process.stdin, flush=True)
        if notify:
            return
        line = self.process.stdout.readline()
        if not line:
            raise RuntimeError("本机网关已退出，请检查配置。")
        reply = json.loads(line)
        if reply.get("id") != self.serial or "error" in reply:
            raise RuntimeError("本机网关未能处理请求。")
        return reply["result"]

    def call(self, name, **arguments):
        result = self.rpc("tools/call", {"name": name, "arguments": arguments})
        if result.get("isError"):
            raise RuntimeError("本机网关拒绝了 " + name)
        return result["structuredContent"]

    def profile(self, pool_id):
        info = self.call("discover_devices", capability=PRINT)
        if info["protocol"] != PROTOCOL or info["simulation"]:
            raise RuntimeError("请使用真实设备配置。")
        pool = self.call("describe_device", target_id=pool_id)
        binding = next((b for b in pool["bindings"] if b["name"] == PRINT), None)
        if not binding:
            raise RuntimeError("请将 --pool 设为打印机池的 target_id。")
        pool["bindings"] = [{k: binding[k] for k in ("name", "version", "inputConstraints", "facts")}]
        devices = [self.call("describe_device", target_id=m["target_id"]) for m in binding["facts"]["members"]]
        if len({d["station_id"] for d in devices}) != 1:
            raise RuntimeError("同一打印机池的设备必须属于同一工位。")
        return {"pool": pool, "devices": devices}, info["control_enabled"]

    def dispatch(self, job, pool, control):
        if not control or job["target_id"] != pool["target_id"] or job["revision"] != pool["revision"]:
            raise RuntimeError("任务授权或版本不符。")
        value = self.call(PRINT, **job)
        while value["state"] == "running":
            time.sleep(.25)
            value = self.call("get_device_job", request_id=job["request_id"])
        if value["state"] == "queued":
            # Readiness changed after claiming. Never issue a second unattended print.
            value.update(state="review", evidence="NO_READY_PRINTER", result=None)
        return value


def post(station, key, action, packet):
    request = Request(SERVER + "/" + action, data=json.dumps(packet, ensure_ascii=False).encode(),
                      headers={"Origin": ORIGIN, "X-OHP-Station": station, "Authorization": "Bearer "+key,
                               "Content-Type": "application/json"})
    with build_opener(NoRedirect).open(request, timeout=15) as response:
        return json.load(response)


def write_private(path, data):
    tmp = path.with_suffix(".tmp-" + secrets.token_hex(6))
    with os.fdopen(os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as fp:
        fp.write(data)
        fp.flush()
        os.fsync(fp.fileno())
    tmp.replace(path)


def run(gateway, args):
    profile, control = gateway.profile(args.pool)
    station = profile["devices"][0]["station_id"]
    folder = Path.home() / ".scientex-hardware"
    folder.mkdir(mode=0o700, exist_ok=True)
    token = folder / (station+".token")
    pending = folder / (station+".receipt")
    if args.action == "pair":
        if pending.exists():
            raise RuntimeError("有未送达的回执，请先运行 run。")
        key = secrets.token_urlsafe(32)
        code = getpass("一次性配对码：").strip()
        post(station, key, "register", {"profile": profile, "code": code})
        write_private(token, key)
        print("已登记", station)
    else:
        if not token.is_file():
            raise RuntimeError("请先执行 pair。")
        key = token.read_text().strip()
    print("工位", station, "允许打印" if control else "只上报状态")
    while True:
        if pending.exists():
            post(station, key, "receipt", json.loads(pending.read_text(encoding="utf-8")))
            pending.unlink()
        reports = [gateway.call("read_device_status", target_id=d["target_id"]) for d in profile["devices"]]
        job = post(station, key, "poll", {"snapshots": reports, "control_enabled": control})["job"]
        if job:
            receipt = gateway.dispatch(job, profile["pool"], control)
            write_private(pending, json.dumps(receipt))
            continue
        if args.action == "pair" or args.once:
            for report in reports:
                print(report["target_id"], "可用" if report["ready"] else "未就绪")
            return
        time.sleep(3)


def main():
    parser = argparse.ArgumentParser(description="登记或连接本机标签打印机")
    parser.add_argument("action", choices=("pair", "run"))
    parser.add_argument("--gateway", default="open-hardware")
    parser.add_argument("--config", required=True)
    parser.add_argument("--pool", required=True, help="本机配置中的打印机池 target_id")
    parser.add_argument("--enable-control", action="store_true")
    parser.add_argument("--once", action="store_true", help="只上报一次状态，不领任务")
    args = parser.parse_args()
    cmd = [args.gateway, "--config", args.config]
    if args.enable_control and args.action == "run" and not args.once:
        cmd.append("--enable-control")
    with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          text=True, encoding="utf-8") as process:
        gateway = Gateway(process)
        while True:
            try:
                return run(gateway, args)
            except (URLError, TimeoutError, ConnectionError) as e:
                if args.action != "run" or args.once or (isinstance(e, HTTPError) and e.code < 500):
                    raise
                print("暂时连不上服务器，10 秒后重连。", file=sys.stderr)
                time.sleep(10)


if __name__ == "__main__":
    try:
        main()
    except HTTPError as e:
        code = json.loads(e.read(2048)).get("detail") if e.headers.get_content_type() == "application/json" else e.code
        raise SystemExit(f"服务器未受理请求（{code}）。")
    except (RuntimeError, OSError) as e:
        raise SystemExit(str(e))
    except KeyboardInterrupt:
        pass
