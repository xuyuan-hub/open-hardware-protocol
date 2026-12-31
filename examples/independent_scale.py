"""Independent OHP one-shot scale simulator using only the Python standard library."""
import datetime
import json
import sys
import time
import uuid
from pathlib import Path

version = "open-hardware-protocol/2.0"
device = "independent-scale"
cap = json.loads((Path(__file__).resolve().parents[1]/"capabilities/weight_read_v2.json").read_text())
now = datetime.datetime.now(datetime.timezone.utc)
def stamp(delta=0):
    return (now+datetime.timedelta(seconds=delta)).isoformat().replace("+00:00","Z")


def handle(c):
    def error(code, recovery="stop"):
        return {"error":{"code":code,"recovery":recovery}}
    if c.get("protocol") != version:
        return error("PROTOCOL_MISMATCH","negotiate")
    if set(c) != {"protocol","id","deadline_ms","name","arguments"}:
        return error("INVALID_ARGUMENT")
    if c["deadline_ms"] <= time.time()*1000:
        return error("EXPIRED")
    if c["deadline_ms"] > time.time()*1000+300000:
        return error("INVALID_DEADLINE")
    name, a = c["name"], c["arguments"]
    summary = dict(target_id=device, target_kind="device", station_id="offline", via_pool=None,
                   title="Demo scale", device_type="scale", revision=1)
    if name == "discover_devices":
        item = dict(**summary, location="office", capabilities=[cap["name"]])
        matches = all((v in item["capabilities"] if k=="capability" else item.get(k)==v) for k,v in a.items())
        return {"result":dict(protocol=version,simulation=True,control_enabled=False,
                              targets=[item] if matches else [])}
    if a.get("target_id") != device:
        return error("NOT_FOUND","rediscover")
    if name == "describe_device":
        binding = {k:v for k,v in cap.items() if k not in ("target_kind","inputSchema")}
        binding["effectiveInputSchema"] = cap["inputSchema"]
        summary.pop("via_pool")
        return {"result":dict(**summary,protocol=version,location={"label":"office"},manufacturer=None,
                              model=None,description="Demo",connection="simulation",bindings=[binding])}
    if name == "read_device_status":
        return {"result":dict(target_id=device,revision=1,agent_online=True,online=True,ready=True,
                              observed_at=stamp(),valid_until=stamp(10),source="simulation",reason=None,details={})}
    if name != cap["name"]:
        return error("UNKNOWN_TOOL","rediscover")
    if set(a) != {"target_id","revision","params"} or a["params"] != {"max_age_ms":1000}:
        return error("INVALID_ARGUMENT")
    if a["revision"] != 1:
        return error("REVISION_CHANGED","rediscover")
    return {"result":dict(target_id=device,actual_device_id=device,simulation=True,capability=name,
                          revision=1,observed_at=stamp(),state="completed",evidence="simulated_observation",
                          result=dict(net_g="1.2500",reading_id=str(uuid.uuid4()),stable=True,sampled_at=stamp()))}


request=json.load(sys.stdin)
print(json.dumps(dict(protocol=version,id=request["id"],**handle(request))))
