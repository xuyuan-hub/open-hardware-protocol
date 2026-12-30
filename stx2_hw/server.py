"""Single-operator, local stdio gateway. No remotely writable registry."""

import asyncio
from datetime import UTC, datetime, timedelta

from mcp.server.lowlevel import Server

from . import bench
from .drivers import basic, camera, labels, ros, serial_io, vda
from .journal import Journal, now
from .protocol import binding_for, check, describe, load, tool_map
from .station import station


class Gateway:
    def __init__(self, config, database, enable_control=False):
        self.caps, self.targets, self.devices = station(config)
        self.enabled = enable_control
        self.tools = tool_map(self.caps, self.targets, False)
        if not self.enabled:
            self.tools = {k: t for k, t in self.tools.items() if t.annotations.readOnlyHint}
        self.journal = Journal(database)
        self.pool_locks = {}
        self.artifacts = database.with_suffix(".artifacts")
        self.serial_locks = {}
        self.pending = {}
        self.cancel = {}
        self.schema = load("schemas/status.schema.json")

    async def status(self, tid):
        d = self.devices[tid]
        kind = d["driver"]
        details = {}
        reason = None
        try:
            if kind == "label_pool":
                group = labels.members(self.devices, tid)
                rows = await asyncio.gather(*(asyncio.to_thread(labels.status, x) for x in group))
                details = {"members": [{"target_id": d["target_id"], **row} for d, row in zip(group, rows)]}
                if not any(row["accepting"] for row in rows):
                    reason = "NO_READY_PRINTER"
            elif kind in bench.PRINTERS:
                details = await asyncio.to_thread(labels.status, d)
                if not details["accepting"]:
                    reason = details["reason"]
            elif kind in bench.SERIAL:
                details = await asyncio.to_thread(serial_io.status, d)
                if not details["port_present"]:
                    reason = "PORT_NOT_BOUND"
            elif kind == "uvc":
                details = await asyncio.to_thread(camera.status, d)
                if details["camera_present"] is not True:
                    reason = (
                        "CAMERA_NOT_BOUND" if details["camera_present"] is False else "PRESENCE_UNVERIFIED"
                    )
            elif kind in ("octoprint", "moonraker"):
                details = await basic.printer(d)
            elif kind == "ur_dashboard":
                details = await basic.ur(d)
            elif kind == "vda5050":
                details = await asyncio.to_thread(vda.exchange, d)
            else:
                details = await ros.status(d)
        except basic.Refused as exc:
            reason = str(exc)
        except Exception:
            # Never include private endpoints, credentials or controller text in a tool error.
            reason = "STATUS_UNAVAILABLE"
        observed = datetime.now(UTC)

        def stamp(date):
            return date.isoformat(timespec="milliseconds").replace("+00:00", "Z")

        result = {
            "target_id": tid,
            "revision": d["revision"],
            "source": kind,
            "agent_online": True,
            "online": True if not reason else None,
            "ready": reason is None,
            "reason": reason,
            "observed_at": stamp(observed),
            "valid_until": stamp(observed + timedelta(seconds=5)),
            "details": details,
        }
        check(self.schema, result)
        return result

    async def weight(self, d, params):
        tid = d["target_id"]
        try:
            async with self.serial_locks.setdefault(tid, asyncio.Lock()):
                result = await asyncio.to_thread(serial_io.read_weight, d, params["max_age_ms"])
        except basic.Refused as exc:
            raise ValueError(str(exc)) from None
        except Exception:
            raise ValueError("SERIAL_UNAVAILABLE") from None
        receipt = {
            "target_id": tid,
            "revision": d["revision"],
            "actual_device_id": tid,
            "simulation": False,
            "observed_at": now(),
            "capability": "weight_read_v1",
            "state": "completed",
            "evidence": "stable_serial_frames",
            "result": result,
        }
        check(self.tools["weight_read_v1"].outputSchema, receipt)
        return receipt

    async def print_label(self, receipt, params, update):
        pool = receipt["target_id"]
        async with self.pool_locks.setdefault(pool, asyncio.Lock()):
            if not self.journal.claim_label(receipt):
                return
            receipt.update(state="running", result=None)
            printer = await asyncio.to_thread(labels.select, self.devices, pool, params)
            if printer is None:
                update("queued", "waiting_for_printer", labels.result(params), False)
                return
            document = await asyncio.to_thread(labels.render, printer, params)
            receipt["actual_device_id"] = printer["target_id"]
            update("running", "spool_submission")
            number = await asyncio.to_thread(labels.submit, printer, document, receipt["request_id"])
            update("submitted", "spool_receipt", labels.result(params, printer, number), False)

    async def execute(self, receipt, params, signal):
        rid = receipt["request_id"]
        d = self.devices[receipt["target_id"]]
        kind = d["driver"]

        def update(state, evidence, result=None, hold=True):
            receipt.update(state=state, observed_at=now(), evidence=evidence, result=result)
            check(self.tools[receipt["capability"]].outputSchema, receipt)
            self.journal.save(receipt, hold)

        try:
            if kind == "label_pool":
                await self.print_label(receipt, params, update)
                return
            if kind in ("uvc", "serial_scanner"):
                try:
                    if receipt["capability"] == "scan_once_v1":
                        scanner = camera.scan if kind == "uvc" else serial_io.scan
                        result = await asyncio.to_thread(scanner, d, params["timeout_ms"])
                        evidence = "single_scan"
                    else:
                        result = await asyncio.to_thread(camera.capture, d, params, self.artifacts)
                        evidence = "local_image"
                except basic.Refused:
                    raise
                except ImportError as exc:
                    raise basic.Refused("INSTALL_BENCH_EXTRA") from exc
                except Exception as exc:
                    raise basic.Refused("ACQUISITION_FAILED") from exc
                state = "completed"
            elif kind in ("nav2", "ros_arm"):
                state, evidence, result = await ros.run(d, rid, params, signal, update)
            elif kind == "vda5050":
                result = await asyncio.to_thread(vda.exchange, d, rid, self.journal.next_header)
                state, evidence = "completed", "vehicle_paused"
            else:
                handler = basic.ur if kind == "ur_dashboard" else basic.printer
                result = await handler(d, params["command"])
                state, evidence = "submitted", "controller_response"
            update(state, evidence, result, False)
        except basic.Refused as exc:
            update("failed", str(exc), hold=False)
        except (Exception, asyncio.CancelledError):
            # Cancelling a waiter before it has claimed the row must not overwrite
            # an acknowledgement from another worker.
            if kind != "label_pool" or receipt["state"] != "queued":
                update("review", "OUTCOME_UNKNOWN")
        finally:
            self.pending.pop(rid, None)
            self.cancel.pop(rid, None)

    async def invoke(self, name, data):
        if name not in self.tools:
            raise ValueError("CONTROL_DISABLED" if not self.enabled else "UNKNOWN_TOOL")
        check(self.tools[name].inputSchema, data)
        if name == "discover_devices":
            targets = []
            for t in self.targets.values():
                names = [b["name"] for b in t["bindings"]]
                if "capability" not in data or data["capability"] in names:
                    targets.append(
                        {
                            **{
                                k: t[k]
                                for k in (
                                    "target_id",
                                    "target_kind",
                                    "title",
                                    "revision",
                                    "device_type",
                                )
                            },
                            "station_id": t.get("station_id"),
                            "via_pool": t.get("via_pool"),
                            "location": t["location"]["label"],
                            "capabilities": names,
                        }
                    )
            return {"simulation": False, "control_enabled": self.enabled, "targets": targets}
        if name in ("get_device_job", "cancel_device_job"):
            job = self.journal.fetch(data["request_id"])
            if name == "cancel_device_job":
                rid = job["request_id"]
                if not self.caps[job["capability"]]["cancellable"]:
                    raise ValueError("UNSUPPORTED")
                if rid not in self.cancel:
                    raise ValueError("NO_ACTIVE_SESSION")
                self.cancel[rid].set()
                return {**job, "cancel_requested": True}
            if job["capability"] == "label_print_v1" and job["state"] == "submitted":
                await asyncio.to_thread(labels.refresh, self.devices, job)
            return job
        tid = data["target_id"]
        if tid not in self.targets:
            raise ValueError("NOT_FOUND")
        t = self.targets[tid]
        if name == "describe_device":
            return {"simulation": False, "control_enabled": self.enabled, "target": describe(t, self.caps)}
        if name == "read_device_status":
            return {"simulation": False, "control_enabled": self.enabled, "status": await self.status(tid)}
        if data["revision"] != t["revision"]:
            raise ValueError("REVISION_CHANGED")
        b = binding_for(t, name)
        check(b.get("inputConstraints", {}), data["params"])
        if name == "weight_read_v1":
            return await self.weight(self.devices[tid], data["params"])
        receipt, is_new = self.journal.reserve(name, data)
        if is_new and receipt["request_id"] not in self.pending:
            rid = receipt["request_id"]
            if name != "label_print_v1":
                receipt.update(state="queued", evidence="local_journal")
                self.journal.save(receipt, True)
            signal = self.cancel[rid] = asyncio.Event()
            self.pending[rid] = asyncio.create_task(self.execute(receipt.copy(), data["params"], signal))
        return receipt

    def server(self):
        server = Server("open-hardware-protocol")

        @server.list_tools()
        async def tools():
            return list(self.tools.values())

        @server.call_tool(validate_input=False)
        async def invoke(name, data):
            return await self.invoke(name, data)

        return server
