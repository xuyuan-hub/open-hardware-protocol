"""Smoke test the production updater in an empty per-user directory on a hosted runner."""
import hashlib
import http.client
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

digests = {
    "darwin": ("macos", "fb68dfd52ecd9e9262e4b7dfb95a465dc2298a7ce33bb2d5ec3c24056e0e17f7",
               "95cd552aaf512449308d0df8ba25beb221a8ca22e56e78533084a7a27f3a6c26"),
    "win32": ("windows-x64", "848ac274acfc1904034b7a23338cf38cb1f8521894a3db9a33eced221ebd25e3",
              "bf736c3a7b2acf470ffa8e46cdff9525f82c4b93917bec4f4319ec6606e1adeb"),
    "linux": ("linux-x64", "75a960142bda9b4de19a2694e5647112f4ff5d8c0774663903e1e7a40a12bbb1",
              "c0ec9f486c9f9e8a2aad0067d307d822e58694ebe16792de7591e930b61d2313")
}

def verify(path, expected):
    if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
        raise RuntimeError("unexpected contents of " + path.name)

def gateway_check(home, root, env):
    directory = root/"bin"
    gateway = directory/"open-hardware"
    local = directory/"open-hardware-local"
    for command in [gateway, local]:
        result = subprocess.check_output([command, "--version"],env=env,text=True,timeout=10).strip()
        assert result=="open-hardware-protocol 2.3.3",result
    probe = subprocess.check_output([local, "discover"],env=env,text=True,timeout=45)
    discovered = json.loads(probe)
    assert discovered["version"] == "2.3.3" and isinstance(discovered["devices"],list)
    print("OHP native read-only discovery responded.",flush=True)
    cfg=Path("examples/bench.json").resolve()
    if cfg.exists():
        result=subprocess.check_output([gateway,"--config",cfg,"--check"],env=env,text=True,timeout=10)
        assert json.loads(result)["version"]=="2.3.3"
    process=subprocess.Popen([gateway],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,env=env)
    try:
        def rpc(i,method,params):
            req={"jsonrpc":"2.0","method":method,"params":params}
            if i: req['id']=i
            process.stdin.write(json.dumps(req)+"\n")
            process.stdin.flush()
            if i: return json.loads(process.stdout.readline())["result"]
        hello=rpc(1,"initialize",{"protocolVersion":"2025-06-18"})
        assert hello["serverInfo"]["version"]=="2.3.3"
        rpc(None,"notifications/initialized",{})
        assert rpc(2,"ping",{})=={}
        assert len(rpc(3,"tools/list",{})['tools'])>1
        process.stdin.close()
        assert process.wait(timeout=10)==0
    finally:
        if process.poll() is None: process.kill()
    print("Managed gateway and helper 2.3.3. Native MCP initialize, ping, tools/list OK.",flush=True)


def ready():
    connection = http.client.HTTPConnection("127.0.0.1", 18764, timeout=20)
    try:
        connection.request("POST", "/v1/discover", headers={
            "Origin": "https://tslab.sjtu.edu.cn", "X-Scientex-OHP": "1"})
        response = connection.getresponse()
        data = json.loads(response.read())
        return (response.status == 200 and data["autoUpdate"] and (sys.platform != "darwin" or data.get("managedGateway")) and
                (data["version"], data["ohpVersion"]) == ("1.3.1", "2.3.3"))
    except (OSError, http.client.HTTPException):
        return False
    finally:
        connection.close()

def run(home):
    platform, old, new = digests[sys.platform]
    windows = sys.platform == "win32"
    url = "https://tslab.sjtu.edu.cn/inventory/downloads/ohp/scientex-ohp-1.3.0-" + platform + ".bin"
    exe = "scientex-ohp.exe" if windows else "scientex-ohp"
    launcher = home / exe
    root = home / ("Scientex/OHP" if windows else ".scientex-hardware/ohp")
    cache = root / "updates/1.3.1"
    curl = r"C:\Windows\System32\curl.exe" if windows else "/usr/bin/curl"
    subprocess.run([curl, "-q", "-fsS", "--max-time", "60", "--retry", "2",
                    "--proto", "=https", url, "-o", str(launcher)], check=True)
    verify(launcher, old)
    launcher.chmod(0o700)
    env = {k: os.environ[k] for k in ("PATH","SYSTEMROOT","WINDIR","TEMP","TMP","USERPROFILE",
                                      "COMSPEC","PATHEXT","PSModulePath") if k in os.environ}
    env.update(HOME=str(home), LOCALAPPDATA=str(home))
    print("Verified published 1.3.0 binary for", platform, flush=True)
    for offline in [False, True]:
        if offline:
            env["https_proxy"] = "http://127.0.0.1:1"
        proc = subprocess.Popen([str(launcher), "--background"], env=env)
        try:
            start = time.monotonic()
            deadline = start + 92
            announced = False
            while time.monotonic() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError("launcher exited")
                if (cache / "failed").exists():
                    raise RuntimeError("candidate downloaded but launcher reported startup failure")
                if (cache / exe).exists() and not announced:
                    print("Signed update cached after", round(time.monotonic() - start), "seconds", flush=True)
                    announced = True
                if (cache / exe).exists() and ready():
                    verify(cache / exe, new)
                    verify(cache / "release.json", "3addc05c8075320e91dea33236e452559712f159fff6ee82c42e7ba33fc4cc28")
                    if sys.platform == "darwin":
                        gateway_check(home,root,env)
                    print("Offline restart" if offline else "Unattended upgrade", platform,
                          "1.3.1 / OHP 2.3.3 verified.", flush=True)
                    break
                time.sleep(1)
            else:
                if announced or offline:
                    raise RuntimeError("update was cached but did not start")
                # Check the same public feed separately. Do not populate any launcher cache.
                for part in ["stable.json","scientex-ohp-1.3.1-"+platform+".bin"]:
                    subprocess.run([curl, "-q", "-fsS", "--connect-timeout","6","--max-time","60",
                                    "--proto","=https","-H","Cache-Control: no-cache",
                                    "https://tslab.sjtu.edu.cn/inventory/downloads/ohp/"+part, "-o",os.devnull,
                                    "-w", part+" status=%{http_code} bytes=%{size_download} seconds=%{time_total}\\n"],env=env)
                raise TimeoutError("no update in the cache after 92 seconds")
        finally:
            proc.terminate()
            proc.wait(timeout=10)
            time.sleep(2)

for attempt in range(2):
    try:
        print("Testing with a clean home, attempt",attempt+1,flush=True)
        with tempfile.TemporaryDirectory() as directory:
            run(Path(directory))
        break
    except TimeoutError:
        if attempt: raise
        print("The download did not reach the staging directory. Repeating once.",flush=True)
