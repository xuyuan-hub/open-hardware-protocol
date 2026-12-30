"""Use real clients against loopback protocol doubles. No external equipment required."""

import asyncio
import json
import tempfile
import time
import unittest
from contextlib import asynccontextmanager
from datetime import UTC, datetime
from pathlib import Path
from uuid import uuid4

from mcp.shared.memory import create_connected_server_and_client_session
from websockets.asyncio.server import serve

from stx2_hw import PROTOCOL
from stx2_hw.drivers import vda
from stx2_hw.protocol import load
from stx2_hw.server import Gateway
from stx2_hw.station import station


def machine(driver, endpoint):
    d = next(x for x in load("examples/station.json")["devices"] if x["driver"] == driver)
    d["endpoint"] = endpoint
    for key in list(d):
        if key.endswith("_env"):
            del d[key]
    return {"protocol": PROTOCOL, "devices": [d]}


def request(target, **params):
    return dict(target_id=target, revision=1, params=params, request_id=str(uuid4()))


@asynccontextmanager
async def listener(handler, scheme="http"):
    server = await asyncio.start_server(handler, "127.0.0.1", 0)
    async with server:
        yield f"{scheme}://127.0.0.1:{server.sockets[0].getsockname()[1]}"


def http_device(requests, fail=False):
    async def handle(reader, writer):
        try:
            header = (await reader.readuntil(b"\r\n\r\n")).decode().split("\r\n")
            method, path, _ = header[0].split()
            headers = {k.lower(): v.strip() for k, v in (x.split(":", 1) for x in header if ":" in x)}
            body = await reader.readexactly(int(headers.get("content-length", "0")))
            requests.append((method, path, json.loads(body) if body else None))
            if fail and method == "POST":
                return
            if method == "GET":
                data = (
                    {"state": "Printing"}
                    if path == "/api/job"
                    else {"result": {"status": {"print_stats": {"state": "paused"}}}}
                )
            else:
                data = None if path == "/api/job" else {"result": "ok"}
            status = "204 No Content" if data is None else "200 OK"
            payload = json.dumps(data).encode() if data else b""
            writer.write(
                f"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {len(payload)}\r\nConnection: close\r\n\r\n".encode()
                + payload
            )
            await writer.drain()
        finally:
            writer.close()

    return handle


def ros_device(messages, arm=False, cancel=False, start=0.0):
    async def handle(ws):
        async for raw in ws:
            x = json.loads(raw)
            messages.append(x)
            reply = {"id": x["id"]}
            if x["op"] == "call_service":
                values = (
                    {
                        "action_servers": [
                            "/navigate_to_pose",
                            "/joint_trajectory_controller/follow_joint_trajectory",
                        ]
                    }
                    if x["service"] == "/rosapi/action_servers"
                    else {
                        "type": "control_msgs/action/FollowJointTrajectory"
                        if arm
                        else "nav2_msgs/action/NavigateToPose"
                    }
                )
                reply.update(op="service_response", service=x["service"], result=True, values=values)
            elif x["op"] == "subscribe":
                sec, nsec = divmod(time.time_ns(), 10**9)
                reply.update(
                    op="publish",
                    topic=x["topic"],
                    msg={
                        "header": {"stamp": {"sec": sec, "nanosec": nsec}},
                        "name": ["joint_2", "joint_1"],
                        "position": [start, 0.0],
                    },
                )
            elif x["op"] == "unsubscribe":
                continue
            else:
                reply["action"] = x["action"]
                if cancel and x["op"] == "send_action_goal":
                    reply.update(op="action_feedback", values={})
                else:
                    reply.update(
                        op="action_result", status=5 if cancel else 4, result=True, values={"error_code": 0}
                    )
            await ws.send(json.dumps(reply))

    return handle


async def mqtt_packet(reader):
    kind = (await reader.readexactly(1))[0]
    length = 0
    for shift in (0, 7, 14, 21):
        b = (await reader.readexactly(1))[0]
        length |= (b & 127) << shift
        if b < 128:
            return kind, await reader.readexactly(length)
    raise AssertionError("MQTT length")


def mqtt_frame(topic, x, retained=False):
    payload = len(topic).to_bytes(2, "big") + topic + json.dumps(x).encode()
    length = len(payload)
    size = bytearray()
    while length >= 128:
        size.append(128 + (length & 127))
        length >>= 7
    return bytes([0x31 if retained else 0x30]) + size + bytes([length]) + payload


def broker(messages):
    async def handle(reader, writer):
        try:
            kind, _ = await mqtt_packet(reader)
            if kind != 0x10:
                return
            writer.write(b"\x20\x02\x00\x00")
            kind, payload = await mqtt_packet(reader)
            messages.append((kind, payload[4:-1]))
            writer.write(b"\x90\x03" + payload[:2] + b"\x00")
            topic = b"uagv/v2/DemoMaker/DEMO1/state"
            state = {
                "manufacturer": "DemoMaker",
                "serialNumber": "DEMO1",
                "version": "2.1.0",
                "timestamp": datetime.now(UTC).isoformat(),
                "driving": True,
                "paused": False,
                "safetyState": {"eStop": "NONE", "fieldViolation": False},
                "operatingMode": "AUTOMATIC",
                "actionStates": [],
            }
            writer.write(mqtt_frame(topic, {**state, "paused": True}, True))
            writer.write(mqtt_frame(topic, state))
            kind, payload = await mqtt_packet(reader)
            n = int.from_bytes(payload[:2], "big")
            msg = json.loads(payload[n + 2 :])
            messages.append((kind, payload[2 : 2 + n], msg))
            incoming = msg["actions"][0]
            state.update(
                driving=False,
                paused=True,
                actionStates=[{"actionId": incoming["actionId"], "actionStatus": "FINISHED"}],
            )
            writer.write(mqtt_frame(topic, state))
            await writer.drain()
            await reader.read()
        finally:
            writer.close()

    return handle


class Integration(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.db = Path(tmp.name) / "actions.db"

    async def done(self, g, r):
        rid = r["request_id"]
        if rid in g.pending:
            await asyncio.wait_for(asyncio.shield(g.pending[rid]), timeout=6)
        return await g.invoke("get_device_job", {"request_id": rid})

    async def test_octoprint_mcp_and_replay(self):
        requests = []
        async with listener(http_device(requests)) as url:
            config = machine("octoprint", url)
            g = Gateway(config, self.db, True)
            async with create_connected_server_and_client_session(g.server()) as client:
                arg = request("print-a", command="pause")
                invocation = await client.call_tool("print3d_control_v1", arg)
                self.assertFalse(invocation.isError, invocation)
                self.assertEqual(invocation.structuredContent["state"], "queued")
                job = await self.done(g, arg)
                self.assertEqual(job["state"], "submitted", job)
                receipt = await client.call_tool("get_device_job", {"request_id": arg["request_id"]})
                self.assertEqual(receipt.structuredContent, job)
            reopened = Gateway(config, self.db, True)
            self.assertEqual(await reopened.invoke("print3d_control_v1", arg), job)
            with self.assertRaisesRegex(ValueError, "REQUEST_CONFLICT"):
                await reopened.invoke("print3d_control_v1", {**arg, "params": {"command": "cancel"}})
            self.assertEqual(
                requests,
                [("GET", "/api/job", None), ("POST", "/api/job", {"command": "pause", "action": "pause"})],
            )

    async def test_moonraker(self):
        calls = []
        async with listener(http_device(calls)) as url:
            g = Gateway(machine("moonraker", url), self.db, True)
            r = await g.invoke("print3d_control_v1", request("print-b", command="resume"))
            self.assertEqual((await self.done(g, r))["state"], "submitted")
            self.assertEqual(
                calls,
                [
                    ("GET", "/printer/objects/query?print_stats=state", None),
                    ("POST", "/printer/print/resume", None),
                ],
            )

    async def test_unknown_does_not_resend(self):
        calls = []
        async with listener(http_device(calls, True)) as url:
            g = Gateway(machine("octoprint", url), self.db, True)
            args = request("print-a", command="cancel")
            r = await g.invoke("print3d_control_v1", args)
            self.assertEqual((await self.done(g, r))["state"], "review")
            self.assertEqual((await g.invoke("print3d_control_v1", args))["state"], "review")
            with self.assertRaisesRegex(ValueError, "DEVICE_BUSY"):
                await g.invoke("print3d_control_v1", request("print-a", command="pause"))
            self.assertEqual(len(calls), 2)
            g.journal.release(r["request_id"])
            self.assertEqual(len(calls), 2)

    async def test_ur_dashboard(self):
        lines = []

        async def handle(r, w):
            w.write(b"Connected: Universal Robots Dashboard Server\n")
            for reply in [b"PLAYING /test.urp\n", b"Pausing program\n"]:
                lines.append(await r.readline())
                w.write(reply)
                await w.drain()
            w.close()

        async with listener(handle, "tcp") as url:
            g = Gateway(machine("ur_dashboard", url), self.db, True)
            r = await g.invoke("arm_program_v1", request("arm-a", command="pause"))
            self.assertEqual((await self.done(g, r))["state"], "submitted")
            self.assertEqual(lines, [b"programState\n", b"pause\n"])

    async def test_ros_navigation_and_cancel(self):
        messages = []
        async with serve(ros_device(messages, cancel=True), "127.0.0.1", 0) as ws:
            g = Gateway(machine("nav2", f"ws://127.0.0.1:{ws.sockets[0].getsockname()[1]}"), self.db, True)
            r = await g.invoke("mobile_navigate_v1", request("carrier-b", destination="dock"))
            ref = {"request_id": r["request_id"]}
            async with asyncio.timeout(3):
                while (await g.invoke("get_device_job", ref))["state"] != "running":
                    await asyncio.sleep(0.02)
            accepted = await g.invoke("cancel_device_job", ref)
            self.assertTrue(accepted["cancel_requested"])
            self.assertNotEqual(accepted["state"], "cancelled")
            self.assertEqual((await self.done(g, r))["state"], "cancelled")
            self.assertEqual(messages[2]["args"]["pose"]["pose"]["position"]["x"], 1.2)
            self.assertEqual(messages[3]["op"], "cancel_action_goal")
            self.assertEqual(messages[2]["id"], messages[3]["id"])

    async def test_arm_start_guard_and_action(self):
        for start, expected in [(1.0, "failed"), (0.0, "completed")]:
            messages = []
            async with serve(ros_device(messages, arm=True, start=start), "127.0.0.1", 0) as ws:
                g = Gateway(
                    machine("ros_arm", f"ws://127.0.0.1:{ws.sockets[0].getsockname()[1]}"), self.db, True
                )
                r = await g.invoke("arm_trajectory_v1", request("arm-b", trajectory="inspect"))
                self.assertEqual((await self.done(g, r))["state"], expected)
                goals = [m for m in messages if m["op"] == "send_action_goal"]
                if start:
                    self.assertFalse(goals)
                else:
                    self.assertEqual(
                        goals[0]["args"]["trajectory"]["points"][0]["time_from_start"],
                        {"sec": 4, "nanosec": 0},
                    )

    async def test_mqtt(self):
        messages = []
        async with listener(broker(messages), "mqtt") as url:
            config = machine("vda5050", url)
            g = Gateway(config, self.db, True)
            r = await g.invoke("vehicle_pause_v1", request("carrier-a", command="pause"))
            job = await self.done(g, r)
            self.assertEqual(job["state"], "completed", job)
            self.assertEqual(messages[0], (0x82, b"uagv/v2/DemoMaker/DEMO1/state"))
            kind, topic, obj = messages[1]
            self.assertEqual((kind, topic), (0x30, b"uagv/v2/DemoMaker/DEMO1/instantActions"))
            self.assertEqual(obj["actions"][0]["actionType"], "startPause")
            self.assertEqual(obj["actions"][0]["actionId"], r["request_id"])
            self.assertEqual(g.journal.next_header(topic.decode()), obj["headerId"] + 1)
            self.assertFalse(
                vda.valid(
                    config["devices"][0],
                    {**obj, "timestamp": "2001-01-01T00:00:00Z", "driving": True, "actionStates": []},
                )
            )

    async def test_limits_and_redaction(self):
        cfg = machine("nav2", "wss://robot.example.invalid")
        g = Gateway(cfg, self.db)
        self.assertNotIn("mobile_navigate_v1", g.tools)
        data = await g.invoke("describe_device", {"target_id": "carrier-b"})
        self.assertNotIn("example.invalid", json.dumps(data))
        self.assertNotIn("x_m", json.dumps(data))
        args = request("carrier-b", destination="dock")
        with self.assertRaisesRegex(ValueError, "CONTROL_DISABLED"):
            await g.invoke("mobile_navigate_v1", args)
        g = Gateway(cfg, self.db, True)
        for altered in (
            {"params": {"destination": "hidden"}},
            {"params": {"destination": "dock", "x_m": 8}},
            {"revision": 2},
        ):
            with self.assertRaises(ValueError):
                await g.invoke("mobile_navigate_v1", {**args, **altered})
        cfg["devices"][0]["unexpected_env"] = "FOO"
        with self.assertRaises(ValueError):
            station(cfg)
