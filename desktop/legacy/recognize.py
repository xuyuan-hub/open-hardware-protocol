"""A local OHP hardware observation starts a request. Only the web administrator can approve."""
import json
import re
from pathlib import Path
import shutil
import secrets
import socket
import subprocess
import sys
import time
import webbrowser
from urllib.error import HTTPError, URLError

if __package__:
    from . import station
else:
    import station


def printers(gateway):
    # Use the same installation as --gateway. No independent OS-specific matching here.
    command = shutil.which(gateway) or gateway
    helper = Path(command).with_name("open-hardware-local.exe" if sys.platform == "win32" else "open-hardware-local")
    try:
        result = subprocess.run([str(helper), "discover"], check=True, timeout=22,
                                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        inventory = json.loads(result.stdout)
    except (OSError, subprocess.SubprocessError, ValueError) as exc:
        raise RuntimeError("无法读取设备。请确认已安装 OHP 2.3 或更高版本及 open-hardware-local。") from exc
    return [(d["queue"], d["hardware_id"]) for d in inventory["devices"]
            if d["kind"] == "label_printer" and d["hardware_id"]]


def identify(queue, gateway):
    matches = [uid for name, uid in printers(gateway) if name == queue]
    return matches[0] if len(matches) == 1 else None


def select(queue, gateway):
    available = [(name, uid) for name, uid in printers(gateway) if not queue or name == queue]
    if not available:
        raise RuntimeError("无法读取唯一的 USB 标识。请检查打印机连接和驱动。如设备不支持，请用 --manual 手动连接。")
    if len(available) > 1:
        for n, (name, _) in enumerate(available, start=1):
            print(n, name)
        selection = input("请选择本机要连接的打印机序号：").strip()
        if selection not in {str(i+1) for i in range(len(available))}:
            raise RuntimeError("请选择列表中的打印机。")
        return available[int(selection)-1]
    return available[0]


def request(path, queue, enroll, gateway):
    queue, uid = select(queue, gateway)
    host = socket.gethostname()[:64]
    agent, key = "relay-"+secrets.token_hex(12), secrets.token_urlsafe(32)
    response = station.post(agent, key, "register", {"computer": host, "enroll": enroll,
                            "connection": "Windows GDI" if sys.platform == "win32" else "CUPS",
                            "hardware_id": uid})
    ticket = response["ticket"]
    if not re.fullmatch("[a-f0-9]{32}", ticket):
        raise RuntimeError("未取得确认链接。")
    state = dict(agent=agent, key=key, queue=queue, hardware_id=uid, ticket=ticket,
                 expires=time.time()+600, enroll=enroll)
    station.write_private(path, json.dumps(state))
    return state


def wait(path, state, gateway):
    url = station.ORIGIN + "/inventory/lab?tab=devices&connect=" + state["ticket"]
    print("请在 Scientex 核对电脑名称和设备，点击确认。", url, flush=True)
    webbrowser.open(url)
    while time.time() < state["expires"]:
        uid = identify(state["queue"], gateway)
        try:
            response = station.post(state["agent"], state["key"], "poll", {"identifying": uid})
        except HTTPError:
            raise
        except (URLError, TimeoutError, ConnectionError):
            time.sleep(3)
            continue
        if uid != state["hardware_id"]:
            raise RuntimeError("设备已断开或已更换，请核对后重新连接。")
        if response["approved"]:
            if state["enroll"]:
                print("硬件标识已登记，当前连接保持不变。")
                path.unlink()
                return None
            return {**{k: state[k] for k in ("agent","key","queue","hardware_id")},
                    "paper": response["paper"], "number": response["number"], "name": response["name"]}
        time.sleep(3)
    raise RuntimeError("本次请求已过期，请重新运行程序。")
