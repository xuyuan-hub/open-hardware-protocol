"""Driver integration without touching printers, physical serial ports or live cameras."""

import asyncio
import io
import json
import os
import plistlib
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch
from uuid import uuid4

from mcp.shared.memory import create_connected_server_and_client_session

from stx2_hw.drivers import camera, cups, label_pdf, serial_io
from stx2_hw.drivers.basic import Refused
from stx2_hw.protocol import load
from stx2_hw.server import Gateway
from stx2_hw.station import station

try:
    import pypdfium2 as pdf
    import serial  # noqa: F401
    import zxingcpp
    from PIL import Image
except ImportError as exc:
    raise unittest.SkipTest("Install .[bench,test] for local peripheral tests") from exc


def request(target, **params):
    return {"target_id": target, "revision": 1, "params": params, "request_id": str(uuid4())}


def label(w=30, h=20):
    return request("label-pool", paper={"width_mm": w, "feed_mm": h}, codes=["ABC-1234"])


def result(data=b"", code=0):
    return subprocess.CompletedProcess([], code, data, b"")


class Bench(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.db = Path(folder.name) / "demo.sqlite3"
        self.config = load("examples/bench.json")
        self.settings = {
            "EXAMPLE_QUEUE_1": "Private_Printer_X",
            "EXAMPLE_QUEUE_2": "Private_Printer_Y",
            "EXAMPLE_SCALE": "COM15",
            "EXAMPLE_SCANNER": "COM16",
            "EXAMPLE_CAMERA": "test-private-uid",
        }
        env = patch.dict(os.environ, self.settings)
        env.start()
        self.addCleanup(env.stop)
        self.g = Gateway(self.config, self.db, True)

    async def finish(self, g, args):
        rid = args["request_id"]
        if rid in g.pending:
            await asyncio.wait_for(asyncio.shield(g.pending[rid]), 6)
        return await g.invoke("get_device_job", {"request_id": rid})

    async def submit(self, tool, args):
        await self.g.invoke(tool, args)
        return await self.finish(self.g, args)

    async def test_directory_privacy_and_permissions(self):
        for osname in ("bench", "bench-linux", "bench-windows"):
            station(load(f"examples/{osname}.json"))
        g = Gateway(self.config, self.db)
        self.assertIn("weight_read_v1", g.tools)
        for name in ("camera_capture_v1", "scan_once_v1", "label_print_v1"):
            self.assertNotIn(name, g.tools)
        found = (await g.invoke("discover_devices", {}))["targets"]
        self.assertEqual(len(found), 6)
        self.assertIsNone(found[0]["station_id"])
        self.assertEqual(found[2]["via_pool"], "label-pool")
        for device in found:
            desc = await g.invoke("describe_device", {"target_id": device["target_id"]})
            public = json.dumps(desc)
            for k, v in self.settings.items():
                self.assertNotIn(k, public)
                self.assertNotIn(v, public)
        with patch.dict(os.environ, {"EXAMPLE_QUEUE_1": self.settings["EXAMPLE_QUEUE_2"]}):
            with self.assertRaisesRegex(ValueError, "duplicate endpoint"):
                station(self.config)
        self.config["devices"][3]["arbitrary_serial_command"] = "not allowed"
        with self.assertRaisesRegex(ValueError, "fields"):
            station(self.config)

    async def test_cups_mcp_pool_selection_ipp_and_replay(self):
        sent = []
        args = label(20, 10)
        args["params"]["codes"] *= 2
        rid = args["request_id"]

        def fake(*cmd, data=None, **kw):
            if cmd[0].endswith("/lpoptions"):
                self.assertEqual(cmd[2], "Private_Printer_Y")
                return result(
                    b"printer-state=3 printer-is-accepting-jobs=true device-uri=ipp://printer.invalid"
                )
            if cmd[0].endswith("/ipptool"):
                attrs = {
                    "job-id": 57,
                    "job-name": f"STX2 {rid}",
                    "job-printer-uri": "ipp://localhost/printers/Private_Printer_Y",
                    "job-state": 9,
                }
                return result(plistlib.dumps({"Tests": [{"ResponseAttributes": [attrs]}]}))
            sent.append(cmd)
            self.assertIn("media=w57h29", cmd)
            self.assertIn("print-scaling=none", cmd)
            self.assertEqual(cmd[2], "Private_Printer_Y")
            self.assertEqual(len(pdf.PdfDocument(data)), 2)
            return result(b"request id is Private_Printer_Y-57")

        with patch.object(cups, "run", side_effect=fake):
            async with create_connected_server_and_client_session(self.g.server()) as session:
                msg = await session.call_tool("label_print_v1", args)
                self.assertFalse(msg.isError, msg)
                self.assertIsNone(msg.structuredContent["actual_device_id"])
                r = await self.finish(self.g, args)
            self.assertEqual(r["actual_device_id"], "label-2", r)
            self.assertEqual(
                r["result"],
                {
                    "pages": 2,
                    "printer_number": 2,
                    "queue": "label-2",
                    "spool_job": "label-2-57",
                    "status": "submitted",
                    "cups_state": "completed",
                    "physical_output": "unknown",
                },
            )
            self.assertNotIn("Private_Printer", json.dumps(r))
            self.assertIsNone(cups.job_state(self.g.devices["label-2"], "57", str(uuid4())))
            reopened = Gateway(self.config, self.db, True)
            await reopened.invoke("label_print_v1", args)
            self.assertEqual(len(sent), 1)
            with self.assertRaisesRegex(ValueError, "REQUEST_CONFLICT"):
                await reopened.invoke("label_print_v1", {**args, "params": label()["params"]})
        self.assertNotIn(b"ABC-1234", self.db.read_bytes())

    async def test_exact_paper_no_fallback_recover_offline(self):
        args = label()
        with (
            patch.object(cups, "probe", side_effect=Refused("OFFLINE")),
            patch.object(cups, "submit") as send,
        ):
            r = await self.submit("label_print_v1", args)
            self.assertEqual(r["state"], "queued")
            self.assertEqual(r["evidence"], "waiting_for_printer")
            self.assertIsNone(r["actual_device_id"])
            send.assert_not_called()
        with (
            patch.object(cups, "probe", return_value="system_queue"),
            patch.object(cups, "submit", return_value="86") as send,
            patch.object(cups, "job_state", return_value=None),
        ):
            r = await self.submit("label_print_v1", label(20, 30))
            self.assertEqual(r["state"], "queued")
            send.assert_not_called()
            # Both clients attempt the same waiting job after the queue becomes available.
            other = Gateway(self.config, self.db, True)
            await asyncio.gather(*(g.invoke("label_print_v1", args) for g in (other, self.g)))
            await asyncio.gather(*(self.finish(g, args) for g in (other, self.g)))
            send.assert_called_once()
            self.assertEqual(self.g.journal.fetch(args["request_id"])["actual_device_id"], "label-1")

    async def test_ambiguous_spool_result_blocks_retry(self):
        args = label()
        with (
            patch.object(cups, "probe", return_value="system_queue"),
            patch.object(cups, "submit", side_effect=TimeoutError) as send,
        ):
            r = await self.submit("label_print_v1", args)
            self.assertEqual((r["state"], r["actual_device_id"]), ("review", "label-1"))
            await self.submit("label_print_v1", args)
            self.assertEqual((await self.submit("label_print_v1", label()))["state"], "queued")
            send.assert_called_once()

    async def test_print_layout_and_code_limits(self):
        args = label()
        args["params"]["codes"] *= 51
        with self.assertRaises(ValueError):
            await self.g.invoke("label_print_v1", args)
        args = label()
        args["params"]["layout"] = {"angle": -90, "qr": 100, "gap": 2}
        with patch.object(cups, "probe", return_value="system_queue"), patch.object(cups, "submit") as send:
            r = await self.submit("label_print_v1", args)
            self.assertEqual(r["evidence"], "LAYOUT_INVALID")
            send.assert_not_called()

    def test_pdf_round_trip(self):
        for size in [(30, 20), (20, 10), (25, 25)]:
            params = label(*size)["params"]
            with pdf.PdfDocument(label_pdf.render(params)) as doc:
                for dpi in (203, 300):
                    page = doc[0]
                    self.assertEqual(tuple(round(x / label_pdf.PT, 3) for x in page.get_size()), size)
                    view = page.render(scale=dpi / 72).to_pil()
                    self.assertEqual([c.text for c in zxingcpp.read_barcodes(view)], params["codes"])
                    page.close()

    def test_usb_binding_and_rejects_changed_uri(self):
        d = self.g.devices["label-1"]
        resp = b"printer-state=3 printer-is-accepting-jobs=true device-uri=usb://Test/Demo?serial=FAKE0001"
        with (
            patch.object(cups, "run", return_value=result(resp)),
            patch.object(cups, "usb_attached", return_value=False),
        ):
            with self.assertRaisesRegex(Refused, "USB_UNAVAILABLE"):
                cups.probe(d)
            with self.assertRaisesRegex(Refused, "PRINTER_CHANGED"):
                cups.probe({**d, "device_uri_env": "EXAMPLE_CAMERA"})

    async def test_camera_capture_and_replay(self):
        args = request("camera-1", preset="standard", exposure={"mode": "auto"}, format="png")
        img = Image.new("RGB", (1280, 720), "white")
        buffer = io.BytesIO()
        img.save(buffer, "JPEG")
        with (
            patch.object(camera, "source", return_value="fake-uid"),
            patch.object(camera, "HELPER", Path(__file__)),
            patch.object(camera.subprocess, "run", return_value=result(buffer.getvalue())) as call,
        ):
            r = await self.submit("camera_capture_v1", args)
            self.assertEqual(r["state"], "completed", r)
            photo = self.g.artifacts / (r["result"]["artifact_id"] + ".png")
            with Image.open(photo) as image:
                self.assertEqual(image.size, (1280, 720))
                self.assertEqual(image.format, "PNG")
            if os.name == "posix":
                self.assertEqual(photo.stat().st_mode & 0o777, 0o600)
            self.assertNotIn(str(self.db.parent), json.dumps(r))
            self.assertEqual((await self.g.invoke("camera_capture_v1", args))["result"], r["result"])
            call.assert_called_once()

    async def test_camera_constraints_dark_and_wrong_resolution(self):
        args = request("camera-1", preset="standard", exposure={"mode": "auto"}, format="jpeg")
        for bad in [
            {"preset": "other"},
            {"exposure": {"mode": "manual", "time_us": 300}},
            {"path": "test"},
        ]:
            with self.assertRaises(ValueError):
                await self.g.invoke("camera_capture_v1", {**args, "params": {**args["params"], **bad}})
        for size, reason in [((1280, 720), "FRAME_DARK"), ((320, 180), "PRESET_UNAVAILABLE")]:
            b = io.BytesIO()
            Image.new("L", size).save(b, "PNG")
            with (
                patch.object(camera, "source", return_value="test"),
                patch.object(camera, "HELPER", Path(__file__)),
                patch.object(camera.subprocess, "run", return_value=result(b.getvalue())),
            ):
                r = await self.submit("camera_capture_v1", {**args, "request_id": str(uuid4())})
                self.assertEqual(r["evidence"], reason)
        self.assertFalse(self.g.artifacts.exists())

    async def test_camera_single_and_ambiguous_code(self):
        picture = Image.new("RGB", (1280, 720), "white")
        for i, code in enumerate(("CODE-ABC", "CODE-XYZ")):
            data = label_pdf.render({"codes": [code], "paper": {"width_mm": 30, "feed_mm": 20}})
            with pdf.PdfDocument(data) as doc:
                picture.paste(doc[0].render(scale=4).to_pil(), (100 + i * 520, 120))
            with patch.object(camera, "frame", return_value=(picture, "2026-01-01T00:00:00Z")):
                r = await self.submit("scan_once_v1", request("camera-1", timeout_ms=5000))
            if i:
                self.assertEqual(r["evidence"], "AMBIGUOUS_CODE", r)
            else:
                self.assertEqual(r["result"]["code"], code)
        self.assertFalse(self.g.artifacts.exists())

    def test_anheng_parser(self):
        self.assertEqual(serial_io.net_units(b"ST,NT,+ 0.0012345 kg\r\n"), 12345)
        for data, reason in [
            (b"OL,NT,---", "OVERLOAD"),
            (b"US,NT,+3g", "UNSTABLE"),
            (b"ST,TR,+1g", "NOT_NET"),
            (b"ST,NT,+0g", "WAIT_EMPTY"),
            (b"ST,NT,-0.1g", "NOT_NET"),
            (b"ST,NT,+0.00001g", "PRECISION_UNSUPPORTED"),
            (b"BAD", "INVALID_FRAME"),
        ]:
            with self.assertRaisesRegex(Refused, reason):
                serial_io.net_units(data + b"\r\n")

    async def test_scale_stream_alignment_and_instability(self):
        reader = Mock()
        d = self.g.devices["scale-1"]
        with patch.object(serial_io, "connection") as fake:
            fake.return_value.__enter__.return_value = reader
            reader.read_until.side_effect = [b"20g\r\n", b"ST,NT,+1g\r\n", b"ST,NT,+2g\r\n"]
            with self.assertRaisesRegex(Refused, "UNSTABLE"):
                serial_io.read_weight(d, 1000)
            reader.write.assert_not_called()
            reader.read_until.side_effect = [b"ST,NT,+12.3400g\r\n"] * 2
            with patch.object(serial_io, "time", monotonic=Mock(side_effect=[1, 2, 4])):
                with self.assertRaisesRegex(Refused, "SAMPLE_STALE"):
                    serial_io.read_weight(d, 1000)

    @unittest.skipUnless(os.name == "posix", "requires a POSIX pseudo-terminal")
    async def test_scale_pty_read_only_mcp(self):
        import select

        master, slave = os.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        os.environ["EXAMPLE_SCALE"] = os.ttyname(slave)
        self.config["devices"][3]["mode"] = "answer"
        g = Gateway(self.config, self.db)

        def instrument():
            for _ in range(2):
                self.assertTrue(select.select([master], [], [], 3)[0])
                self.assertEqual(os.read(master, 1), b"R")
                os.write(master, b"ST,NT,+  0.0425010 kg\r\n")

        async with create_connected_server_and_client_session(g.server()) as session:
            server = asyncio.create_task(asyncio.to_thread(instrument))
            msg = await session.call_tool(
                "weight_read_v1", {"target_id": "scale-1", "revision": 1, "params": {"max_age_ms": 500}}
            )
            self.assertFalse(msg.isError, msg)
            await server
            self.assertEqual(msg.structuredContent["result"]["net_g"], "42.5010")
            self.assertNotIn("request_id", msg.structuredContent)

    async def test_passive_scanner(self):
        with patch.object(serial_io, "connection") as fake:
            stream = fake.return_value.__enter__.return_value
            stream.read_until.return_value = b"MY-ID-123\r\n"
            r = await self.submit("scan_once_v1", request("scanner-1", timeout_ms=3000))
            self.assertEqual(r["result"]["code"], "MY-ID-123")
            stream.write.assert_not_called()

    async def test_windows_gdi_submission_and_wrong_paper(self):
        g = Gateway(load("examples/bench-windows.json"), self.db, True)
        gui = Mock()
        api = Mock()
        api.GetPrinter.return_value = {"Status": 0, "pDevMode": SimpleNamespace(Copies=1)}
        api.StartDoc.return_value = 42
        cap = SimpleNamespace(
            PHYSICALWIDTH=0,
            PHYSICALHEIGHT=1,
            LOGPIXELSX=2,
            LOGPIXELSY=3,
            PHYSICALOFFSETX=4,
            PHYSICALOFFSETY=5,
        )
        dims = [240, 160, 203, 203, 3, 4]
        api.GetDeviceCaps.side_effect = lambda dc, index: dims[index]
        with (
            patch.dict(sys.modules, {"win32con": cap, "win32print": api, "win32gui": gui}),
            patch("PIL.ImageWin.Dib") as dib,
        ):
            args = label()
            await g.invoke("label_print_v1", args)
            r = await self.finish(g, args)
            self.assertEqual(r["state"], "submitted", r)
            self.assertEqual(r["result"]["spool_job"], "label-1-42")
            dib.return_value.draw.assert_called_once_with(gui.CreateDC.return_value, (-3, -4, 237, 156))
            api.EndDoc.assert_called_once()
            dims[:2] = [160, 240]
            args = label()
            await g.invoke("label_print_v1", args)
            r = await self.finish(g, args)
            self.assertEqual(r["state"], "queued")
            api.StartDoc.assert_called_once()

    def test_video_worker_binds_local_device_and_releases(self):
        from stx2_hw.drivers import uvc_worker

        for backend, source, expected, flag in [
            ("v4l2", "/dev/video7", "/dev/video7", 200),
            ("dshow", "2", 2, 700),
        ]:
            cv = Mock(CAP_V4L2=200, CAP_DSHOW=700)
            cam = cv.VideoCapture.return_value
            cam.read.return_value = (True, SimpleNamespace(shape=(720, 1280, 3)))
            cv.imencode.return_value = (True, Mock(tobytes=lambda: b"image"))
            out = io.BytesIO()
            with (
                patch.dict(sys.modules, {"cv2": cv}),
                patch.object(uvc_worker, "time", monotonic=Mock(side_effect=[0, 1])),
                patch.object(sys, "stdout", SimpleNamespace(buffer=out)),
                patch.object(sys, "argv", ["uvc", backend, source, "1280", "720"]),
            ):
                uvc_worker.main()
            self.assertEqual(out.getvalue(), b"image")
            cv.VideoCapture.assert_called_once_with(expected, flag)
            cam.release.assert_called_once()
        with patch.object(sys, "argv", ["uvc", "v4l2", "https://example.invalid/a", "1280", "720"]):
            with self.assertRaises(SystemExit):
                uvc_worker.main()

    async def test_camera_discovery_without_capture(self):
        info = {"permission": 3, "devices": [{"id": "test-private-uid", "sizes": [[1280, 720]]}]}
        with (
            patch.object(sys, "platform", "darwin"),
            patch.object(camera, "mac_list", return_value=info),
            patch.object(camera, "frame") as frame,
        ):
            state = await self.g.status("camera-1")
            self.assertTrue(state["ready"])
            self.assertEqual(state["details"]["available_presets"], ["standard"])
            self.assertNotIn("test-private-uid", json.dumps(state))
            info["permission"] = 2
            self.assertEqual((await self.g.status("camera-1"))["reason"], "CAMERA_PERMISSION_REQUIRED")
            frame.assert_not_called()
