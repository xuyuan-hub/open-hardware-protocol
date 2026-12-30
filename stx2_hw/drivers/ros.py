"""ROS 2 actions through rosbridge. No shell, free-form trajectories or raw velocity commands."""

import asyncio
import json
import math
import time
from uuid import uuid4

from websockets.asyncio.client import connect

from .basic import Refused, env

TYPES = {"nav2": "nav2_msgs/action/NavigateToPose", "ros_arm": "control_msgs/action/FollowJointTrajectory"}


def socket(d):
    token = env(d, "key_env")
    return connect(
        d["endpoint"],
        additional_headers={"Authorization": "Bearer " + token} if token else None,
        open_timeout=5,
        close_timeout=2,
        max_size=2**20,
        proxy=None,
    )


async def send(ws, **message):
    await ws.send(json.dumps(message, allow_nan=False))


async def service(ws, path, args):
    uid = str(uuid4())
    await send(ws, op="call_service", id=uid, service=path, args=args)
    while True:
        reply = json.loads(await ws.recv())
        if (
            reply.get("id") == uid
            and reply.get("op") == "service_response"
            and reply.get("service") == path
        ):
            if reply.get("result") is not True:
                raise Refused("ROSAPI_UNAVAILABLE")
            return reply["values"]


async def probe(ws, d):
    action = d["action"]
    available = await service(ws, "/rosapi/action_servers", {})
    if action not in available["action_servers"]:
        raise Refused("NO_ACTION_SERVER")
    type_name = (await service(ws, "/rosapi/action_type", {"action": action}))["type"]
    expected = TYPES[d["driver"]]
    if type_name not in (expected, expected.replace("/action/", "/")):
        raise Refused("ACTION_TYPE_MISMATCH")
    return {"action_type": expected, "controller_visible": True, "physical_ready_verified": False}


async def status(d):
    async with asyncio.timeout(10), socket(d) as ws:
        return await probe(ws, d)


def near_start(d, preset, msg):
    names = msg["name"]
    positions = msg["position"]
    t = msg["header"]["stamp"]
    age = time.time() - t["sec"] - t["nanosec"] * 1e-9
    if len(set(names)) != len(names) or len(positions) != len(names) or not -0.1 <= age <= 1.0:
        return False
    values = dict(zip(names, positions))
    return all(
        type(values.get(joint)) in (int, float) and abs(values[joint] - target) <= 0.02
        for joint, target in zip(d["joints"], preset["start_rad"])
    )


async def check_start(ws, d, preset):
    topic = d["joint_topic"]
    await send(
        ws,
        op="subscribe",
        id="start",
        topic=topic,
        type="sensor_msgs/msg/JointState",
        qos={"reliability": "best_effort", "durability": "volatile", "depth": 1, "history": "keep_last"},
    )
    while True:
        incoming = json.loads(await ws.recv())
        if incoming.get("op") == "publish" and incoming.get("topic") == topic:
            if not near_start(d, preset, incoming["msg"]):
                await ws.close(code=1000)
                raise Refused("START_POSE_MISMATCH")
            await send(ws, op="unsubscribe", id="start", topic=topic)
            return


def goal(d, preset):
    if d["driver"] == "nav2":
        half = preset["yaw_rad"] / 2
        return {
            "pose": {
                "header": {"frame_id": "map"},
                "pose": {
                    "position": {"x": preset["x_m"], "y": preset["y_m"], "z": 0.0},
                    "orientation": {"x": 0.0, "y": 0.0, "z": math.sin(half), "w": math.cos(half)},
                },
            }
        }
    points = []
    for point in preset["points"]:
        sec, ms = divmod(point["after_ms"], 1000)
        points.append(
            {
                "positions": point["positions_rad"],
                "time_from_start": {"sec": sec, "nanosec": ms * 1_000_000},
            }
        )
    return {"trajectory": {"joint_names": d["joints"], "points": points}}


async def run(d, rid, params, cancel, update):
    action = d["action"]
    preset = d["presets"][next(iter(params.values()))]
    async with socket(d) as ws:
        async with asyncio.timeout(12):
            await probe(ws, d)
            if d["driver"] == "ros_arm":
                await check_start(ws, d, preset)
        if cancel.is_set():
            return "cancelled", "not_dispatched", None
        await send(
            ws,
            op="send_action_goal",
            action=action,
            action_type=TYPES[d["driver"]],
            id=rid,
            args=goal(d, preset),
            feedback=True,
        )
        update("submitted", "goal_sent")
        requested = False
        async with asyncio.timeout(300):
            while True:
                if cancel.is_set() and not requested:
                    await send(ws, op="cancel_action_goal", action=action, id=rid)
                    requested = True
                    update("running", "cancel_requested")
                try:
                    message = json.loads(await asyncio.wait_for(ws.recv(), 0.2))
                except TimeoutError:
                    continue
                if message.get("id") != rid or message.get("action") != action:
                    continue
                if message.get("op") == "action_feedback" and not requested:
                    update("running", "action_feedback")
                if message.get("op") != "action_result":
                    continue
                status = message.get("status")
                if message.get("result") is not True or status not in (4, 5, 6):
                    raise RuntimeError("UNCONFIRMED")
                result = message["values"]
                error = result.get("error_code")
                if d["driver"] == "ros_arm" and error is None:
                    raise RuntimeError("UNCONFIRMED")
                state = {4: "completed" if error in (None, 0) else "failed", 5: "cancelled", 6: "failed"}[
                    status
                ]
                return state, "action_result", {**params, "goal_status": status, "error_code": error}
