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
    "win32": [
        "windows-x64",
        "2f8bd03b3dea776344b17f1519af197872f5198a576cafb73ec000abdbf1cc6c",
        "057346b8c82af710d823ff3914727bd193975bb862c4f64683627d182339daec"
    ],
    "darwin": [
        "macos",
        "c563d12eea696babbcedc5e99b0bc58d47adab308fd8122479ff5a84d654d307",
        "3d05ede16d672a204321865eb347aa33d2cdab41865126f9f08da862743f1457"
    ],
    "linux": [
        "linux-x64",
        "29ce004e9a4dfc1d35da00c09839050f3d4a5e5add7b83432d869aa3c3253e87",
        "62631e898174f4b844919615730d759a5df60672b63eb0ab26774995d011555d"
    ]
}

def verify(path, expected):
    if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
        raise RuntimeError("unexpected contents of " + path.name)

def gateway_check(home, root, env):
    directory = root/"bin"
    gateway = directory/"open-hardware"
    local = directory/"open-hardware-local"
    if sys.platform=="win32":
        gateway=directory/"open-hardware-2.4.0.exe"
    for command in ([gateway] if sys.platform=="win32" else [gateway, local]):
        result = subprocess.check_output([command, "--version"],env=env,text=True,encoding="utf-8",timeout=10).strip()
        assert result=="open-hardware-protocol 2.4.0",result
    if sys.platform!="win32":
        probe = subprocess.check_output([local, "discover"],env=env,text=True,encoding="utf-8",timeout=45)
        discovered = json.loads(probe)
        assert discovered["version"] == "2.4.0" and isinstance(discovered["devices"],list)
        print("OHP native read-only discovery responded.",flush=True)
    cfg=Path("examples/bench.json").resolve()
    if cfg.exists():
        result=subprocess.check_output([gateway,"--config",cfg,"--check"],env=env,text=True,encoding="utf-8",timeout=10)
        assert json.loads(result)["version"]=="2.4.0"
    process=subprocess.Popen([gateway],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,encoding="utf-8",env=env)
    try:
        def rpc(i,method,params):
            req={"jsonrpc":"2.0","method":method,"params":params}
            if i: req['id']=i
            process.stdin.write(json.dumps(req)+"\n")
            process.stdin.flush()
            if i: return json.loads(process.stdout.readline())["result"]
        hello=rpc(1,"initialize",{"protocolVersion":"2025-06-18"})
        assert hello["serverInfo"]["version"]=="2.4.0"
        rpc(None,"notifications/initialized",{})
        assert rpc(2,"ping",{})=={}
        assert len(rpc(3,"tools/list",{})['tools'])>1
        process.stdin.close()
        assert process.wait(timeout=10)==0
    finally:
        if process.poll() is None: process.kill()
    print("Managed gateway 2.4.0. Native MCP initialize, ping, tools/list OK.",flush=True)


def ready():
    connection = http.client.HTTPConnection("127.0.0.1", 18764, timeout=20)
    try:
        connection.request("POST", "/v1/discover", headers={
            "Origin": "https://tslab.sjtu.edu.cn", "X-OHP": "1"})
        response = connection.getresponse()
        data = json.loads(response.read())
        return (response.status == 200 and data["autoUpdate"] and data.get("managedGateway") and
                (data["version"], data["ohpVersion"]) == ("1.6.0", "2.4.0"))
    except (OSError, http.client.HTTPException):
        return False
    finally:
        connection.close()


def offline_switch(root,proc):
    settings=root/"platforms.conf"
    other={"page":"https://lab.example.invalid/equipment","api":"/devices/v2"}
    previous="https://tslab.sjtu.edu.cn"
    loopback="http://127.0.0.1:18764"
    def read(origin):
        c=http.client.HTTPConnection("127.0.0.1",18764,timeout=20)
        try:
            c.request("POST","/v1/discover",headers={"Origin":origin,"X-OHP":"1"})
            response=c.getresponse()
            data=response.read()
            return response.status, json.loads(data) if response.status==200 else {}
        finally:
            c.close()
    for profile in [other,None]:
        temp=root/"test.conf"
        temp.write_text(json.dumps({"active":profile,"saved":[other]}))
        temp.replace(settings)
        end=time.monotonic()+40
        while time.monotonic()<end:
            assert proc.poll() is None
            try:
                if json.loads((root/"running.conf").read_text())==profile:
                    break
            except OSError:
                pass
            time.sleep(.2)
        else:
            raise RuntimeError("did not switch profile")
        assert read(previous)[0]==403
        assert read("https://lab.example.invalid")[0]==(200 if profile else 403)
        if profile is None:
            status,data=read(loopback)
            assert status==200 and data["version"]=="1.6.0" and not data["autoUpdate"]
    print("One platform at a time, old page blocked, local discovery works offline.",flush=True)

def run(home):
    platform, old, new = digests[sys.platform]
    windows = sys.platform == "win32"
    url = "https://tslab.sjtu.edu.cn/inventory/downloads/ohp/scientex-ohp-1.5.0-" + platform + ".bin"
    exe = "scientex-ohp.exe" if windows else "scientex-ohp"
    launcher = home / exe
    root = home / ("Scientex/OHP" if windows else ".scientex-hardware/ohp")
    cache = root / "updates/1.6.0"
    curl = r"C:\Windows\System32\curl.exe" if windows else "/usr/bin/curl"
    subprocess.run([curl, "-q", "-fsS", "--max-time", "60", "--retry", "2",
                    "--proto", "=https", url, "-o", str(launcher),
                    "-w","Launcher DNS=%{time_namelookup} TCP=%{time_connect} TLS=%{time_appconnect} total=%{time_total}\\n"], check=True)
    verify(launcher, old)
    # The release may still be switching when a runner becomes available.
    feed = url.rsplit("/",1)[0]+"/stable.json"
    for _ in range(24):
        current=subprocess.run([curl,"-q","-fsS","--max-time","12","--proto","=https",
                                "-H","Cache-Control: no-cache",feed],stdout=subprocess.PIPE)
        if not current.returncode and hashlib.sha256(current.stdout).hexdigest()=="d0a6d31d94c47f36788e8228fc655bc09f48fd44e03f63931bc1241faa8f8919":
            break
        time.sleep(6)
    else:
        raise RuntimeError("new signed public feed unavailable")
    launcher.chmod(0o700)
    env = {k: os.environ[k] for k in ("PATH","SYSTEMROOT","WINDIR","TEMP","TMP","USERPROFILE",
                                      "COMSPEC","PATHEXT","PSModulePath") if k in os.environ}
    env.update(HOME=str(home), LOCALAPPDATA=str(home))
    print("Verified published 1.5.0 binary for", platform, flush=True)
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
                    verify(cache / "release.json", "d0a6d31d94c47f36788e8228fc655bc09f48fd44e03f63931bc1241faa8f8919")
                    gateway_check(home,root,env)
                    if offline:
                        offline_switch(root,proc)
                    print("Offline restart" if offline else "Unattended upgrade", platform,
                          "1.6.0 / OHP 2.4.0 verified.", flush=True)
                    break
                time.sleep(1)
            else:
                if announced or offline:
                    raise RuntimeError("update was cached but did not start")
                # Check the same public feed separately. Do not populate any launcher cache.
                for part in ["stable.json","scientex-ohp-1.6.0-"+platform+".bin"]:
                    subprocess.run([curl, "-q", "-fsS", "--connect-timeout","24","--max-time","60",
                                    "--proto","=https","-H","Cache-Control: no-cache",
                                    "https://tslab.sjtu.edu.cn/inventory/downloads/ohp/"+part, "-o",os.devnull,
                                    "-w", part+" status=%{http_code} bytes=%{size_download} DNS=%{time_namelookup} TCP=%{time_connect} TLS=%{time_appconnect} total=%{time_total}\\n"],env=env)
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
