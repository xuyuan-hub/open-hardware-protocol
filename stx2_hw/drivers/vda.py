"""A narrow VDA 5050 2.1.0 MQTT client for observation and startPause."""

import json
from datetime import UTC, datetime
from time import monotonic
from urllib.parse import urlsplit

from paho.mqtt import client as mqtt

from .basic import Refused, env

VERSION = "2.1.0"


def prefix(d):
    return f"uagv/v2/{d['manufacturer']}/{d['serial']}/"


def valid(d, state):
    try:
        stamp = datetime.fromisoformat(state["timestamp"])
        age = (datetime.now(UTC) - stamp).total_seconds()
        return (
            state["version"] == VERSION
            and state["serialNumber"] == d["serial"]
            and state["manufacturer"] == d["manufacturer"]
            and -1 <= age <= 35
            and type(state["driving"]) is bool
            and isinstance(state["actionStates"], list)
        )
    except (TypeError, KeyError, ValueError):
        return False


def pause(d, rid, header):
    return {
        "headerId": header,
        "timestamp": datetime.now(UTC).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
        "version": VERSION,
        "serialNumber": d["serial"],
        "manufacturer": d["manufacturer"],
        "actions": [{"actionId": rid, "actionType": "startPause", "blockingType": "HARD"}],
    }


def exchange(d, rid=None, next_header=None):
    """Called on a worker thread. Never reconnect or resubmit an ambiguous command."""
    u = urlsplit(d["endpoint"])
    c = mqtt.Client(mqtt.CallbackAPIVersion.VERSION2, protocol=mqtt.MQTTv311, reconnect_on_failure=False)
    c.connect_timeout = 5
    if u.scheme == "mqtts":
        c.tls_set()
    if "user_env" in d:
        c.username_pw_set(env(d, "user_env"), env(d, "password_env"))
    topic = prefix(d)
    fresh = []

    def connected(client, userdata, flags, reason, properties):
        if reason.is_failure:
            raise Refused("MQTT_NOT_CONNECTED")
        client.subscribe(topic + "state", qos=0)

    def message(client, userdata, msg):
        if msg.topic != topic + "state" or msg.retain or len(msg.payload) > 2**20:
            return
        try:
            state = json.loads(msg.payload)
        except ValueError:
            return
        if valid(d, state):
            fresh.append(state)

    c.on_connect = connected
    c.on_message = message
    c.connect(u.hostname, u.port or (8883 if u.scheme == "mqtts" else 1883))
    deadline = monotonic() + 35
    sent = False
    try:
        while monotonic() < deadline:
            if c.loop(timeout=0.3) != mqtt.MQTT_ERR_SUCCESS:
                break
            if not fresh:
                continue
            s = fresh.pop()
            fresh.clear()
            if not rid:
                return {k: s.get(k) for k in ("timestamp", "driving", "paused", "operatingMode")}
            if not sent:
                safety = s.get("safetyState", {})
                if (
                    s.get("operatingMode") != "AUTOMATIC"
                    or s.get("paused") is not False
                    or safety.get("eStop") != "NONE"
                    or safety.get("fieldViolation") is not False
                    or "pause" not in d["permit"]
                ):
                    raise Refused("NOT_READY")
                body = pause(d, rid, next_header(topic + "instantActions"))
                info = c.publish(topic + "instantActions", json.dumps(body), qos=0, retain=False)
                if info.rc != mqtt.MQTT_ERR_SUCCESS:
                    raise RuntimeError("UNCONFIRMED")
                deadline = monotonic() + 35
                sent = True
                continue
            for a in s["actionStates"]:
                if a.get("actionId") != rid:
                    continue
                if a.get("actionStatus") == "FAILED":
                    raise Refused("DEVICE_REJECTED")
                if a.get("actionStatus") == "FINISHED" and s.get("paused") is True and not s["driving"]:
                    return {"command": "pause", "accepted": True}
        if sent:
            raise RuntimeError("UNCONFIRMED")
        raise Refused("NO_FRESH_STATE")
    finally:
        c.disconnect()
