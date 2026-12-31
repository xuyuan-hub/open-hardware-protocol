"""OS fixtures only. Do not enumerate devices or print."""
from unittest import TestCase
from native.usb_identity import _cups, _instance, usb


class TestIdentity(TestCase):
    def test_windows_and_cups_derive_the_same_identity(self):
        uid = "ohp:usb:v1:1de64a134a004be5606598dc1c0fa6a26844e9c53c3eed432d73d6dfeb5120b3"
        self.assertEqual(_instance(r"USB\VID_ABCD&PID_0102\ZX-1902", 0x10), uid)
        self.assertEqual(_cups("usb://one/label?serial=zx%2D1902", [(0xabcd, 0x102, "ZX-1902")]), uid)
        self.assertNotEqual(usb(0xabcd, 0x102, "ZX-1903"), uid)
        self.assertNotEqual(usb(0xabcd, 0x103, "ZX-1902"), uid)

    def test_no_guesses_from_location_or_serial_collision(self):
        self.assertIsNone(_instance(r"USB\VID_ABCD&PID_0102\ZX-1902", 0))
        self.assertIsNone(_instance(r"USB\VID_ABCD&PID_0102\3&12345678&0&3", 0x10))
        self.assertIsNone(_instance(r"USBPRINT\LABEL\123456", 0x10))
        devices = [(123, 45, "ABC-123")]
        self.assertIsNone(_cups("usb://one/label?serial=ABC-123", devices * 2))
        for uri in ("usb://one/label", "usb://one?serial=other", "ipp://one?serial=ABC-123",
                    "usb://one?serial=ABC-123&serial=ABC-123"):
            self.assertIsNone(_cups(uri, devices))
        for placeholder in ["000000", "123456789", "none", "", "unknown"]:
            self.assertIsNone(usb(123, 45, placeholder))
