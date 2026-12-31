"""Exercise the legacy client without a server, a bound queue or a real print."""
import base64
from hashlib import sha256
from io import BytesIO
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
from unittest import TestCase, skipUnless
from unittest.mock import Mock, patch
from uuid import uuid4

import connect
import recognize
import station

PAPER = {"width_mm": 30, "feed_mm": 20}


class ConnectorTests(TestCase):
    def test_campus_client_headers(self):
        key = "k" * 43
        opener = Mock()
        opener.open.return_value = BytesIO(b'{"job":null}')
        with patch.object(station, "build_opener", return_value=opener):
            self.assertIsNone(station.post("office-pc", key, "poll", {})["job"])
        request = opener.open.call_args.args[0]
        self.assertEqual(request.full_url, request.get_header("Origin") + "/inventory/api/v1/hardware/v2/poll")
        self.assertEqual(request.get_header("Authorization"), "Bearer " + key)
        self.assertEqual(request.get_header("X-ohp-station"), "office-pc")

    @skipUnless(shutil.which("open-hardware"), "add the built gateway to PATH")
    def test_gateway_profiles(self):
        env = os.environ.copy()
        env.pop("OHP_OFFICE_QUEUE", None)
        for name in ("cups", "windows"):
            template = Path(__file__).with_name(name + ".json")
            for control in (False, True):
                with self.subTest(driver=name, control=control), TemporaryDirectory() as tmp:
                    path = Path(tmp) / "bench.json"
                    command = ["open-hardware", "--config", str(path)]
                    config = json.loads(template.read_text(encoding="utf-8"))
                    if control:
                        config = connect.configure(template, dict(number=1, agent="relay-" + "a"*24, paper=PAPER))
                        command.append("--enable-control")
                    path.write_text(json.dumps(config), encoding="utf-8")
                    with subprocess.Popen(command, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                          encoding="utf-8") as proc:
                        gateway = station.Gateway(proc)
                        profile, enabled = gateway.profile("office-labels")
                        self.assertEqual(enabled, control)
                        self.assertNotIn("OHP_OFFICE_QUEUE", json.dumps(profile))
                        member = profile["pool"]["bindings"][0]["facts"]["members"][0]
                        self.assertEqual(member["printer_number"], 1 if control else 2)
                        self.assertFalse(connect.ready(gateway, config["devices"][1]))

    def test_selects_only_printers_identified_by_the_same_gateway(self):
        uid = "ohp:usb:v1:" + "a" * 64
        devices = [
            {"kind": "label_printer", "queue": "USB001", "hardware_id": None},
            {"kind": "label_printer", "queue": "USB002", "hardware_id": uid},
            {"kind": "camera", "queue": "", "hardware_id": uid},
        ]
        with TemporaryDirectory() as tmp, patch.object(subprocess, "run") as run:
            gateway = str(Path(tmp) / "open-hardware")
            run.return_value.stdout = json.dumps({"devices": devices}).encode()
            self.assertEqual(recognize.select(None, gateway), ("USB002", uid))
            command = run.call_args.args[0]
            self.assertEqual(Path(command[0]).parent, Path(tmp))
            self.assertEqual(Path(command[0]).stem, "open-hardware-local")
            self.assertEqual(command[1:], ["discover"])
            self.assertTrue(run.call_args.kwargs["check"])
            self.assertIsNone(recognize.identify("USB001", gateway))
            with self.assertRaises(RuntimeError):
                recognize.select("USB001", gateway)

    def test_original_pdf_is_submitted_once(self):
        gateway = Mock()
        device = {"target_id": "office-printer-2", "printer_number": 2, "paper": PAPER}
        gateway.call.return_value = {"ready": True, "target_id": device["target_id"], "details": device}
        pdf = b"%PDF-1.4 test"
        job = dict(id=str(uuid4()), claim=str(uuid4()), paper=PAPER, digest=sha256(pdf).hexdigest(),
                   pdf=base64.b64encode(pdf).decode())
        with patch.object(connect, "submit", return_value="14") as driver:
            receipt = connect.dispatch(gateway, device, job)["receipt"]
            self.assertEqual(receipt["spool_job"], "office-printer-2-14")
            for invalid in (dict(job, digest="bad"), dict(job, paper=dict(PAPER, width_mm=50))):
                self.assertEqual(connect.dispatch(gateway, device, invalid)["receipt"]["status"], "review")
            driver.assert_called_once_with(device, pdf, job["id"])
