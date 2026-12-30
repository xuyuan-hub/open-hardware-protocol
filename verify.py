"""Run the local contract and MCP regression cases. No hardware connection."""

import asyncio
from copy import deepcopy
from uuid import uuid4

from mcp.shared.memory import create_connected_server_and_client_session

from stx2_hw.demo import build_demo
from stx2_hw.protocol import check, load, load_catalog
from stx2_hw.station import registration


def reject(operation, expected):
    try:
        operation()
    except ValueError as error:
        assert expected in str(error), error
        return
    raise AssertionError(f"unexpected success, expected {expected}")


async def verify():
    entries = load("examples/registrations.json")
    caps, targets = load_catalog(
        entries + [registration(d) for d in load("examples/station.json")["devices"]]
    )
    samples = load("examples/calls.json")
    print(f"Catalog: {len(targets)} targets, {len(caps)} capabilities")
    reject(lambda: load_catalog(entries + [entries[0]]), "TARGET_CONFLICT")
    bad = deepcopy(entries)
    bad[0]["bindings"][0]["version"] = "2.0.0"
    reject(lambda: load_catalog(bad), "BINDING_CONFLICT")
    bad = deepcopy(entries)
    bad[0]["bindings"][0]["inputConstraints"] = {"properties": {"shell": {}}}
    reject(lambda: load_catalog(bad), "UNKNOWN_PARAM")
    bad[0]["bindings"][0]["inputConstraints"] = {"$ref": "https://invalid.example/schema"}
    reject(lambda: load_catalog(bad), "INVALID_CONSTRAINT")
    bad = deepcopy(entries)
    bad[0]["token"] = "must-not-pass"
    reject(lambda: load_catalog(bad), "INVALID_ARGUMENT")
    bad = deepcopy(entries)
    bad[1]["via_pool"] = "sample-scale-01"
    reject(lambda: load_catalog(bad), "BAD_POOL")
    bad_status = {**load("examples/printer-status.json"), "online": None}
    reject(lambda: check(load("schemas/status.schema.json"), bad_status), "INVALID_ARGUMENT")
    reject(lambda: check(caps["weight_read_v1"]["outputSchema"], {"net_g": 59.65}), "INVALID_ARGUMENT")
    print("Catalog/status/output rejection cases: 8 passed")

    async with create_connected_server_and_client_session(build_demo()) as client:
        tools = {t.name: t for t in (await client.list_tools()).tools}
        assert len(tools) == len(caps) + 5
        calls = 0
        rejected = 0

        async def invoke(name, args, error=None):
            nonlocal calls, rejected
            calls += 1
            res = await client.call_tool(name, args)
            if error:
                assert res.isError and error in res.content[0].text, (error, res)
                rejected += 1
                return
            assert not res.isError and res.structuredContent["simulation"], res
            return res.structuredContent

        cameras = (await invoke("discover_devices", {"capability": "camera_capture_v1"}))["targets"]
        assert len(cameras) == 2
        replies = []
        for c in samples:
            name, args = c["name"], c["arguments"]
            ref = {"target_id": args["target_id"]}
            desc = (await invoke("describe_device", ref))["target"]
            status = (await invoke("read_device_status", ref))["status"]
            check(load("schemas/status.schema.json"), status)
            assert args["revision"] == desc["revision"] == status["revision"]
            binding = next(b for b in desc["bindings"] if b["name"] == name)
            check(binding["effectiveInputSchema"], args["params"])
            result = await invoke(name, args)
            check(tools[name].outputSchema, result)
            replies.append(result)
        assert replies[0]["result"]["physical_output"] == "unknown"
        assert replies[0]["actual_device_id"] == "sample-printer-01"
        assert replies[3]["result"]["width_px"] == 1920 and replies[4]["result"]["width_px"] == 3840
        assert replies[5]["result"]["readback_pct"] is None
        assert replies[-1]["state"] == "running" and replies[-1]["progress"]["counted"] == 0

        async def variant(i, error="INVALID_ARGUMENT", **overrides):
            c = deepcopy(samples[i])
            args = c["arguments"]
            if "request_id" in args:
                args["request_id"] = str(uuid4())
            args["params"].update(overrides)
            return await invoke(c["name"], args, error)

        p = samples[0]["arguments"]
        request = {"request_id": p["request_id"]}
        assert (await invoke("label_print_v1", p)) == replies[0]
        assert (await invoke("get_device_job", request)) == replies[0]
        await invoke(
            "label_print_v1", {**p, "params": {**p["params"], "codes": ["DIFFERENT"]}}, "REQUEST_CONFLICT"
        )
        await invoke("cancel_device_job", request, "UNSUPPORTED")
        await invoke("get_device_job", {"request_id": str(uuid4())}, "NOT_FOUND")
        await invoke(
            "label_print_v1",
            {**p, "request_id": str(uuid4()), "target_id": "sample-printer-01"},
            "NOT_BOUND",
        )
        swapped = await variant(0, None, paper={"width_mm": 20, "feed_mm": 30})
        assert swapped["state"] == "queued" and swapped["actual_device_id"] is None
        await variant(0, None, paper={"width_mm": 30.01, "feed_mm": 20})
        await variant(0, paper={"width_mm": 30.001, "feed_mm": 20})
        await variant(0, codes=[])
        await variant(0, paper={"width_mm": 30, "feed_mm": "20"})
        await variant(1, max_age_ms=2001)
        await variant(2, timeout_ms=4000)
        await variant(3, exposure={"mode": "manual"})
        await variant(3, exposure={"mode": "auto", "time_us": 5000})
        await variant(3, exposure={"mode": "manual", "time_us": 5010})
        await variant(3, exposure={"mode": "manual", "time_us": 30000})
        await variant(3, format="png")
        await variant(3, output_path="/example")
        await variant(4, exposure={"mode": "manual", "time_us": 5000})
        await variant(5, brightness_pct=85)
        await variant(5, brightness_pct=43)
        await variant(5, channel="unbound")
        await variant(5, brightness_pct=0)
        await variant(7, target_count=1, tolerance=1)
        await invoke(
            "camera_capture_v1",
            {**samples[3]["arguments"], "revision": 2, "request_id": str(uuid4())},
            "REVISION_CHANGED",
        )
        e = samples[6]["arguments"]
        assert (await invoke("input_changed_v1", {**e, "cursor": replies[6]["next_cursor"]}))[
            "result"
        ] is None
        await invoke("input_changed_v1", {**e, "cursor": "old"}, "CURSOR_EXPIRED")
        counter = {"request_id": samples[-1]["arguments"]["request_id"]}
        await invoke("cancel_device_job", counter)
        assert (await invoke("get_device_job", counter))["state"] == "cancelled"
        print(
            f"MCP: {len(tools)} tools, {calls} calls ({rejected} expected rejections), {len(replies)} example calls passed"
        )

    # Same type of device, new station binding. Tool list stays constant.
    new = deepcopy(targets["sample-side-01"])
    new.update(target_id="sample-side-02", station_id="sample-extra", title="新增相机")
    async with create_connected_server_and_client_session(build_demo(entries + [new])) as client2:
        tool_names = {t.name for t in (await client2.list_tools()).tools}
        assert tool_names == set(tools)
        found = await client2.call_tool("discover_devices", {"capability": "camera_capture_v1"})
        assert len(found.structuredContent["targets"]) == 3
        call = {**samples[3]["arguments"], "target_id": "sample-side-02", "request_id": str(uuid4())}
        assert (await client2.call_tool("camera_capture_v1", call)).structuredContent[
            "actual_device_id"
        ] == "sample-side-02"
    print("Reloaded registry: 3 cameras share 1 tool. Simulation only. PASS")


if __name__ == "__main__":
    asyncio.run(verify())
