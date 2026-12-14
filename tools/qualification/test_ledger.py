"""Offline controls for the historical evidence index, not product behavior counts."""
from copy import deepcopy
from pathlib import Path
import unittest

import ledger

MANIFEST = Path(__file__).resolve().parents[2] / "docs/core/9c817ea2.json"


class ManifestControls(unittest.TestCase):
    def setUp(self):
        self.data = ledger.decode(MANIFEST.read_bytes())
        self.web = self.data["pairedBrowser"]["runs"]
        self.chat = self.web[0]["cases"]
        self.host = self.data["linuxHost"]["cases"]

    def test_scope(self):
        self.assertEqual(ledger.inspect(self.data), {
            ("chromium-ui", "PASS"): 11, ("paired-api", "PASS"): 1, ("linux-host", "PASS"): 8,
        })

    def test_duplicate_key(self):
        with self.assertRaises(ValueError):
            ledger.decode('{"verdict":"FAIL","verdict":"PASS"}')

    def test_renamed_repeat(self):
        duplicate = deepcopy(self.host[0])
        duplicate["id"] = "different-id"
        self.host.append(duplicate)
        with self.assertRaisesRegex(ValueError, "Repeated"):
            ledger.inspect(self.data)

    def test_api_cannot_become_ui(self):
        self.web[1]["cases"][-1]["surface"] = "chromium-ui"
        with self.assertRaisesRegex(ValueError, "classification"):
            ledger.inspect(self.data)

    def test_missing_range(self):
        self.chat[1]["startSeconds"] = self.chat[1]["endSeconds"]
        with self.assertRaisesRegex(ValueError, "timecode"):
            ledger.inspect(self.data)

    def test_no_live_inference(self):
        self.data["gates"][0]["verdict"] = "PASS"
        with self.assertRaisesRegex(ValueError, "Unsupported"):
            ledger.inspect(self.data)

    def test_added_gate(self):
        self.data["gates"].append(dict(id="WINDOWS-WEBVIEW2", verdict="PASS", reason="authority"))
        with self.assertRaisesRegex(ValueError, "unsupported gate"):
            ledger.inspect(self.data)

    def test_wrong_driver(self):
        self.web[0]["script"] = self.web[1]["script"]
        with self.assertRaisesRegex(ValueError, "Wrong driver"):
            ledger.inspect(self.data)

    def test_dropped_recording(self):
        self.web.pop()
        with self.assertRaisesRegex(ValueError, "unsupported recording"):
            ledger.inspect(self.data)

    def test_missing_video_digest(self):
        self.web[0]["video"]["sha256"] = "not-recorded"
        with self.assertRaisesRegex(ValueError, "hash"):
            ledger.inspect(self.data)

    def test_original_overrun(self):
        self.data["performance"]["proxyResult"] = "PASS"
        with self.assertRaisesRegex(ValueError, "overrun"):
            ledger.inspect(self.data)


if __name__ == "__main__":
    unittest.main()
