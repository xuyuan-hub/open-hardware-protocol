"""Portable OHP 2.0 query-profile conformance test. No Rust imports or hardware."""
import json
import subprocess
import sys
import time
import uuid

PROTOCOL = "open-hardware-protocol/2.0"


def call(program, name, args, delta=30000, protocol=PROTOCOL):
    req = dict(protocol=protocol, id=str(uuid.uuid4()), deadline_ms=int(1000*time.time())+delta,
               name=name, arguments=args)
    reply = subprocess.run(program, input=json.dumps(req), capture_output=True, text=True,
                           timeout=15, check=True)
    data = json.loads(reply.stdout)
    assert data["protocol"] == PROTOCOL and data["id"] == req["id"]
    assert ("error" in data) != ("result" in data)
    return data


def check(program):
    result = call(program,"discover_devices",{"capability":"weight_read_v2"})["result"]
    assert result["simulation"] is True, "use the offline simulator"
    target = result["targets"][0]
    key = {"target_id":target["target_id"]}
    info = call(program,"describe_device",key)["result"]
    assert info["revision"] == target["revision"]
    assert any(b["name"] == "weight_read_v2" and b["version"].startswith("2.")
               for b in info["bindings"])
    assert call(program,"read_device_status",key)["result"]["ready"]
    params = dict(**key,revision=target["revision"],params={"max_age_ms":1000})
    value = call(program,"weight_read_v2",params)["result"]
    assert value["capability"] == "weight_read_v2" and value["target_id"] == key["target_id"]
    assert value["simulation"] and value["state"] == "completed" and float(value["result"]["net_g"])>0
    for change, code, recovery in [
            ({"delta":-1},"EXPIRED","stop"),
            ({"protocol":"open-hardware-protocol/999"},"PROTOCOL_MISMATCH","negotiate"),
            ({"revision":target["revision"]+1},"REVISION_CHANGED","rediscover"),
            ({"extra":"unexpected"},"INVALID_ARGUMENT","stop")]:
        opts = {k:change.pop(k) for k in list(change) if k in ("delta","protocol")}
        err = call(program,"weight_read_v2",{**params,**change},**opts)["error"]
        assert err == dict(code=code,recovery=recovery), err
    print("OHP 2.0 simulated scale profile passed")


if __name__ == "__main__":
    check(sys.argv[1:])
