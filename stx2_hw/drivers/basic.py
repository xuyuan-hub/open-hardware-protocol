"""HTTP and line-oriented transports. Device URLs and secrets come from local config only."""

import asyncio
import os
from urllib.parse import urlsplit

import httpx


class Refused(Exception):
    """The driver knows the requested command has not been accepted."""


def env(cfg, key):
    if key not in cfg:
        return None
    value = os.getenv(cfg[key])
    if not value:
        raise Refused(
            "BINDING_MISSING"
            if key in {"port_env", "queue_env", "device_uri_env", "camera_env"}
            else "CREDENTIAL_UNAVAILABLE"
        )
    return value


def allowed(state, actions):
    return [key for key, states in actions.items() if state in states]


async def printer(d, command=None):
    key = env(d, "key_env")
    url = d["endpoint"].rstrip("/")
    octo = d["driver"] == "octoprint"
    async with httpx.AsyncClient(
        timeout=6, trust_env=False, follow_redirects=False, headers={"X-Api-Key": key} if key else {}
    ) as client:
        path = "/api/job" if octo else "/printer/objects/query?print_stats=state"
        try:
            info = (await client.get(url + path)).raise_for_status().json()
            state = (info["state"] if octo else info["result"]["status"]["print_stats"]["state"]).lower()
        except (httpx.HTTPError, KeyError, TypeError, AttributeError, ValueError) as exc:
            raise Refused("STATUS_UNAVAILABLE") from exc
        if state not in {
            "printing",
            "paused",
            "operational",
            "ready",
            "standby",
            "complete",
            "cancelled",
            "cancelling",
            "pausing",
            "resuming",
            "starting",
            "finishing",
        }:
            raise Refused("NOT_READY")
        options = allowed(
            state, {"pause": {"printing"}, "resume": {"paused"}, "cancel": {"printing", "paused"}}
        )
        if command is None:
            return {"state": state, "commands": [x for x in d["permit"] if x in options]}
        if command not in options or command not in d["permit"]:
            raise Refused("NOT_READY")
        if octo:
            body = {"command": "cancel"} if command == "cancel" else {"command": "pause", "action": command}
            r = await client.post(url + "/api/job", json=body)
            if r.status_code != 204:
                raise RuntimeError("UNCONFIRMED")
        else:
            r = await client.post(url + "/printer/print/" + command)
            if r.status_code != 200 or r.json().get("result") != "ok":
                raise RuntimeError("UNCONFIRMED")
        return {"command": command, "accepted": True}


async def ur(d, command=None):
    u = urlsplit(d["endpoint"])
    async with asyncio.timeout(8):
        reader, writer = await asyncio.open_connection(u.hostname, u.port or 29999, limit=4096)
        try:
            greeting = await reader.readline()
            if not greeting.lower().startswith(b"connected: universal robots dashboard server"):
                raise Refused("UNEXPECTED_ENDPOINT")

            async def send(value):
                writer.write((value + "\n").encode("ascii"))
                await writer.drain()
                return (await reader.readuntil(b"\n")).decode("utf-8").strip()

            state = (await send("programState")).split()[0]
            if state not in ("PLAYING", "PAUSED", "STOPPED"):
                raise Refused("NOT_READY")
            options = allowed(state, {"pause": {"PLAYING"}, "stop": {"PLAYING", "PAUSED"}})
            if command is None:
                return {"state": state, "commands": [x for x in d["permit"] if x in options]}
            if command not in options or command not in d["permit"]:
                raise Refused("NOT_READY")
            ack = await send(command)
            if ack != {"pause": "Pausing program", "stop": "Stopped"}[command]:
                raise RuntimeError("UNCONFIRMED")
            return {"command": command, "accepted": True}
        finally:
            writer.close()
            await writer.wait_closed()
