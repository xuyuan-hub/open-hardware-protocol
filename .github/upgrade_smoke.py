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
    "darwin": ("macos", "d3e3cc11b16e35bcf508099e3e8fe2b9780bd848eb9e8598230192d9a535f60e",
               "62fe71d4c20854c85fbb49c777659b3bdfe7f432bdb50f26428af5948defbf95"),
    "win32": ("windows-x64", "51dcca22d8055d762988a70b261ff8c9d40d5d6526fd665692d99fa870bc436c",
              "ef60b86c571d8419ee6a94444b617cd6652afe8a2ea543e77aeec21047b36a1d"),
    "linux": ("linux-x64", "4577488c2be333af366da474903860f3b55925ceb814704df6611653faecdc1d",
              "b03103d03d388b7d2d8a0936f3fc7129d5e8c89fdbae8ee2a1ea072a0be21c67")
}

def verify(path, expected):
    if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
        raise RuntimeError("unexpected contents of " + path.name)

def ready():
    connection = http.client.HTTPConnection("127.0.0.1", 18764, timeout=20)
    try:
        connection.request("POST", "/v1/discover", headers={
            "Origin": "https://tslab.sjtu.edu.cn", "X-Scientex-OHP": "1"})
        response = connection.getresponse()
        data = json.loads(response.read())
        return (response.status == 200 and data["autoUpdate"] and
                (data["version"], data["ohpVersion"]) == ("1.2.1", "2.3.1"))
    except (OSError, http.client.HTTPException):
        return False
    finally:
        connection.close()

def run(home):
    platform, old, new = digests[sys.platform]
    windows = sys.platform == "win32"
    url = "https://tslab.sjtu.edu.cn/inventory/downloads/ohp/scientex-ohp-1.2.0-" + platform + ".bin"
    exe = "scientex-ohp.exe" if windows else "scientex-ohp"
    launcher = home / exe
    root = home / ("Scientex/OHP" if windows else ".scientex-hardware/ohp")
    cache = root / "updates/1.2.1"
    curl = r"C:\Windows\System32\curl.exe" if windows else "/usr/bin/curl"
    subprocess.run([curl, "-q", "-fsS", "--max-time", "60", "--retry", "2",
                    "--proto", "=https", url, "-o", str(launcher)], check=True)
    verify(launcher, old)
    launcher.chmod(0o700)
    env = {k: os.environ[k] for k in ("PATH","SYSTEMROOT","WINDIR","TEMP","TMP","USERPROFILE",
                                      "COMSPEC","PATHEXT","PSModulePath") if k in os.environ}
    env.update(HOME=str(home), LOCALAPPDATA=str(home))
    print("Verified published 1.2.0 binary for", platform, flush=True)
    for offline in [False, True]:
        if offline:
            env["https_proxy"] = "http://127.0.0.1:1"
        proc = subprocess.Popen([str(launcher), "--background"], env=env)
        try:
            deadline = time.monotonic() + 100
            while time.monotonic() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError("launcher exited")
                if (cache / exe).exists() and ready():
                    verify(cache / exe, new)
                    verify(cache / "release.json", "a72d93114854054c4de017c767eacdd9870a055ca19cd8a96dc9cab3d0abefdc")
                    print("Offline restart" if offline else "Unattended upgrade", platform,
                          "1.2.1 / OHP 2.3.1 verified.", flush=True)
                    break
                time.sleep(1)
            else:
                raise RuntimeError("timed out waiting for the updated worker")
        finally:
            proc.terminate()
            proc.wait(timeout=10)
            time.sleep(2)

with tempfile.TemporaryDirectory() as directory:
    run(Path(directory))
