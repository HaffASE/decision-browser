"""Offline regressions for optional OpenSSL serial cleanup."""
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent / "gate"))
from https_gate import OwnedHttpsReceiver


class SerialCleanupTests(unittest.TestCase):
    def receiver(self, temporary, missing=None, serial=False):
        receiver = OwnedHttpsReceiver(Path(temporary) / "receiver", lambda body: None)
        material = receiver.output_dir / "tls"
        material.mkdir(mode=0o700)
        for filename in ("ca.key", "server.key", "server.csr"):
            if filename != missing:
                (material / filename).write_bytes(b"owned offline mock material")
        if serial:
            (material / "ca.srl").write_text("01\n")
        return receiver, material

    def test_absent_optional_serial_completes_after_required_removal(self):
        with tempfile.TemporaryDirectory(prefix="t19-cleanup-") as temp:
            receiver, material = self.receiver(temp)
            receiver._after_close()
            self.assertTrue(receiver.private_material_removed)
            self.assertEqual(list(material.iterdir()), [])
            self.assertIsNone(receiver.server)

    def test_present_optional_serial_is_removed(self):
        with tempfile.TemporaryDirectory(prefix="t19-cleanup-") as temp:
            receiver, material = self.receiver(temp, serial=True)
            receiver._after_close()
            self.assertTrue(receiver.private_material_removed)
            self.assertEqual(list(material.iterdir()), [])

    def test_missing_required_private_material_remains_an_error(self):
        for name in ("ca.key", "server.key", "server.csr"):
            with self.subTest(name=name), tempfile.TemporaryDirectory(prefix="t19-cleanup-") as temp:
                receiver, material = self.receiver(temp, missing=name)
                with self.assertRaises(FileNotFoundError):
                    receiver._after_close()
                self.assertFalse(receiver.private_material_removed)


if __name__ == "__main__":
    unittest.main(verbosity=2)
