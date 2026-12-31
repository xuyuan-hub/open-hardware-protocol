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
    "darwin": ("macos", "da95204043b3778e389c017d51ab0fa9fb8290896c75b1f8cc6f61c58aab34e5",
               "c563d12eea696babbcedc5e99b0bc58d47adab308fd8122479ff5a84d654d307"),
    "win32": ("windows-x64", "472a6b7c2995bbce3cf1a6dac6dde9e250fc54b1c13fe35288daaeb51ce74817",
              "2f8bd03b3dea776344b17f1519af197872f5198a576cafb73ec000abdbf1cc6c"),
    "linux": ("linux-x64", "b01d824f2f9c49c138ab02e47c1bdc374e828931e360481d67c5d71af56e4f7f",
              "29ce004e9a4dfc1d35da00c09839050f3d4a5e5add7b83432d869aa3c3253e87")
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
        assert result=="open-hardware-protocol 2.3.5",result
    probe = subprocess.check_output([local, "discover"],env=env,text=True,timeout=45)
    discovered = json.loads(probe)
    assert discovered["version"] == "2.3.5" and isinstance(discovered["devices"],list)
    print("OHP native read-only discovery responded.",flush=True)
    cfg=Path("examples/bench.json").resolve()
    if cfg.exists():
        result=subprocess.check_output([gateway,"--config",cfg,"--check"],env=env,text=True,timeout=10)
        assert json.loads(result)["version"]=="2.3.5"
    process=subprocess.Popen([gateway],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,env=env)
    try:
        def rpc(i,method,params):
            req={"jsonrpc":"2.0","method":method,"params":params}
            if i: req['id']=i
            process.stdin.write(json.dumps(req)+"\n")
            process.stdin.flush()
            if i: return json.loads(process.stdout.readline())["result"]
        hello=rpc(1,"initialize",{"protocolVersion":"2025-06-18"})
        assert hello["serverInfo"]["version"]=="2.3.5"
        rpc(None,"notifications/initialized",{})
        assert rpc(2,"ping",{})=={}
        assert len(rpc(3,"tools/list",{})['tools'])>1
        process.stdin.close()
        assert process.wait(timeout=10)==0
    finally:
        if process.poll() is None: process.kill()
    print("Managed gateway and helper 2.3.5. Native MCP initialize, ping, tools/list OK.",flush=True)


def ready():
    connection = http.client.HTTPConnection("127.0.0.1", 18764, timeout=20)
    try:
        connection.request("POST", "/v1/discover", headers={
            "Origin": "https://tslab.sjtu.edu.cn", "X-Scientex-OHP": "1"})
        response = connection.getresponse()
        data = json.loads(response.read())
        return (response.status == 200 and data["autoUpdate"] and (sys.platform != "darwin" or data.get("managedGateway")) and
                (data["version"], data["ohpVersion"]) == ("1.5.0", "2.3.5"))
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
            assert status==200 and data["version"]=="1.5.0" and not data["autoUpdate"]
    print("One platform at a time, old page blocked, local discovery works offline.",flush=True)

def run(home):
    platform, old, new = digests[sys.platform]
    windows = sys.platform == "win32"
    url = "https://tslab.sjtu.edu.cn/inventory/downloads/ohp/scientex-ohp-1.4.1-" + platform + ".bin"
    exe = "scientex-ohp.exe" if windows else "scientex-ohp"
    launcher = home / exe
    root = home / ("Scientex/OHP" if windows else ".scientex-hardware/ohp")
    cache = root / "updates/1.5.0"
    curl = r"C:\Windows\System32\curl.exe" if windows else "/usr/bin/curl"
    subprocess.run([curl, "-q", "-fsS", "--max-time", "60", "--retry", "2",
                    "--proto", "=https", url, "-o", str(launcher),
                    "-w","Launcher DNS=%{time_namelookup} TCP=%{time_connect} TLS=%{time_appconnect} total=%{time_total}\\n"], check=True)
    verify(launcher, old)
    launcher.chmod(0o700)
    env = {k: os.environ[k] for k in ("PATH","SYSTEMROOT","WINDIR","TEMP","TMP","USERPROFILE",
                                      "COMSPEC","PATHEXT","PSModulePath") if k in os.environ}
    env.update(HOME=str(home), LOCALAPPDATA=str(home))
    print("Verified published 1.4.1 binary for", platform, flush=True)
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
                    verify(cache / "release.json", "14f31d32c53cf48e5824d7d4228c4d942ce4da1b1dc7d8707e83ca6d75903f58")
                    if sys.platform == "darwin":
                        gateway_check(home,root,env)
                    if offline:
                        offline_switch(root,proc)
                    print("Offline restart" if offline else "Unattended upgrade", platform,
                          "1.5.0 / OHP 2.3.5 verified.", flush=True)
                    break
                time.sleep(1)
            else:
                if announced or offline:
                    raise RuntimeError("update was cached but did not start")
                # Check the same public feed separately. Do not populate any launcher cache.
                for part in ["stable.json","scientex-ohp-1.5.0-"+platform+".bin"]:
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
