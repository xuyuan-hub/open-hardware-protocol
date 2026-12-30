"""Host-side idempotency and per-target exclusion shared by MCP processes."""

import hashlib
import json
import sqlite3
from contextlib import contextmanager
from datetime import UTC, datetime
from uuid import UUID


def now():
    return datetime.now(UTC).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def serialize(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False)


class Journal:
    def __init__(self, path):
        self.path = path
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        with self.db() as db:
            db.execute(
                "CREATE TABLE IF NOT EXISTS jobs (id TEXT PRIMARY KEY,target TEXT,body TEXT,reply TEXT,held INTEGER)"
            )
            db.execute("CREATE TABLE IF NOT EXISTS headers (topic TEXT PRIMARY KEY,seq INTEGER)")

    @contextmanager
    def db(self):
        db = sqlite3.connect(self.path)
        try:
            with db:
                db.execute("BEGIN IMMEDIATE")
                yield db
        finally:
            db.close()

    def next_header(self, topic):
        with self.db() as db:
            db.execute(
                "INSERT INTO headers VALUES(?,0) ON CONFLICT(topic) DO UPDATE SET seq=(seq+1)%4294967296",
                (topic,),
            )
            return db.execute("SELECT seq FROM headers WHERE topic=?", (topic,)).fetchone()[0]

    def fetch(self, rid):
        with self.db() as db:
            row = db.execute("SELECT reply FROM jobs WHERE id=?", (str(UUID(rid)),)).fetchone()
            if not row:
                raise ValueError("NOT_FOUND")
            return json.loads(row[0])

    def reserve(self, name, data):
        tid = data["target_id"]
        rid = str(UUID(data["request_id"]))
        body = serialize([name, {**data, "request_id": rid}])
        label = name == "label_print_v1"
        if label:
            # Avoid retaining the actual list of codes in the journal.
            body = "label-sha256:" + hashlib.sha256(body.encode()).hexdigest()
        with self.db() as db:
            previous = db.execute("SELECT body,reply,held FROM jobs WHERE id=?", (rid,)).fetchone()
            if previous:
                if previous[0] != body:
                    raise ValueError("REQUEST_CONFLICT")
                stored = json.loads(previous[1])
                return stored, label and not previous[2] and stored["state"] == "queued"
            if not label and db.execute("SELECT 1 FROM jobs WHERE target=? AND held=1", (tid,)).fetchone():
                raise ValueError("DEVICE_BUSY")
            out = {
                "simulation": False,
                "request_id": rid,
                "target_id": tid,
                "actual_device_id": None if label else tid,
                "revision": data["revision"],
                "capability": name,
                "observed_at": now(),
                "state": "review",
                "evidence": "dispatch_pending",
                "result": None,
            }
            if label:
                out.update(state="queued", evidence="local_queue")
            db.execute(
                "INSERT INTO jobs VALUES(?,?,?,?,?)", (rid, tid, body, serialize(out), int(not label))
            )
            return out, True

    def claim_label(self, receipt):
        """Single atomic winner even across processes. A crash while sending must block a replay."""
        rid = receipt["request_id"]
        with self.db() as db:
            raw, held = db.execute("SELECT reply,held FROM jobs WHERE id=?", (rid,)).fetchone()
            if held or json.loads(raw)["state"] != "queued":
                return False
            if db.execute(
                "SELECT 1 FROM jobs WHERE target=? AND held=1", (receipt["target_id"],)
            ).fetchone():
                return False
            claimed = {
                **receipt,
                "state": "running",
                "evidence": "selecting_printer",
                "observed_at": now(),
                "result": None,
            }
            db.execute("UPDATE jobs SET held=1,reply=? WHERE id=?", (serialize(claimed), rid))
            return True

    def save(self, reply, held):
        with self.db() as db:
            db.execute(
                "UPDATE jobs SET reply=?,held=? WHERE id=?",
                (serialize(reply), int(held), reply["request_id"]),
            )

    def release(self, rid):
        """Operator-only reconciliation after checking the physical controller independently."""
        rid = str(UUID(rid))
        with self.db() as db:
            row = db.execute("SELECT reply FROM jobs WHERE id=? AND held=1", (rid,)).fetchone()
            if not row:
                raise ValueError("NO_HELD_JOB")
            reply = json.loads(row[0])
            reply.update(state="review", observed_at=now(), evidence="operator_released")
            db.execute("UPDATE jobs SET held=0,reply=? WHERE id=?", (serialize(reply), rid))
