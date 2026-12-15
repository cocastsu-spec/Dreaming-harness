"""C1.2 protocol control only. Never times the app or calls a live provider."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from browser import isolated
from p20_provider import install_fixture


class Contract(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.project = self.home / "Dreaming demo β"
        self.project.mkdir()
        self.fixture = install_fixture(self.home)

    def run_turn(self, label, previous=None):
        params = dict(model="fixture", sandbox="read-only")
        if previous:
            params["threadId"] = previous
        requests = [
            ("initialize", {}), ("initialized", {}), ("account/read", {}),
            ("thread/resume" if previous else "thread/start", params),
            ("turn/start", dict(input=[dict(text=label)])),
        ]
        payload = "".join(json.dumps(dict(method=m, params=p, id=i)) + "\n"
                          for i, (m, p) in enumerate(requests))
        return subprocess.run([sys.executable, "-I", self.fixture], cwd=self.project, env=isolated(self.home),
                              capture_output=True, text=True, input=payload, timeout=12)

    def check_turn(self, label, previous=None, prior_turn=None):
        proc = self.run_turn(label, previous)
        self.assertEqual(proc.returncode, 0)
        rows = [json.loads(row) for row in proc.stdout.splitlines()]
        thread = rows[2]["result"]["thread"]
        if previous:
            self.assertEqual(thread["id"], previous)
        self.assertEqual(thread["status"], {"type": "idle"})
        self.assertEqual(thread["turns"], [] if not previous else [
            dict(id="turn-" + prior_turn, status="completed", items=[])
        ])
        turn = dict(id="turn-" + label, status="inProgress", items=[])
        self.assertEqual(rows[3]["result"]["turn"], turn)
        self.assertEqual(rows[4]["params"]["turn"], turn)
        self.assertEqual(rows[-1]["params"]["turn"], dict(turn, status="completed"))
        self.assertEqual(rows[-1]["params"]["threadId"], thread["id"])
        stamps = json.loads((self.home / (label + ".json")).read_text())
        self.assertEqual((stamps["threadId"], stamps["turnId"]), (thread["id"], turn["id"]))
        self.assertEqual(len(stamps["preWrite"]), {"foreground": 20, "background": 48}.get(label, 1))
        self.assertGreaterEqual(stamps["preWrite"][0], stamps["turnReceived"])
        return thread["id"]

    def test_latest_turn_belongs_to_the_requested_thread(self):
        first = self.check_turn("alpha")
        self.assertNotEqual(first, self.check_turn("beta"))
        self.check_turn("foreground", first, "alpha")
        self.check_turn("background", first, "foreground")

    def test_no_stamp_never_acknowledges_a_resume(self):
        proc = self.run_turn("foreground", "unknown")
        self.assertNotEqual(proc.returncode, 0)
        self.assertFalse((self.home / "foreground.json").exists())
        self.assertNotIn("turn-foreground", proc.stdout)


if __name__ == "__main__":
    unittest.main()
