"""Synthetic offline checks of receipt integrity, not product/browser behaviors."""
from copy import deepcopy
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import browser_receipt as receipt

CANDIDATE = "a" * 40
TREE = "b" * 40
IDS = ["chat-approve", "chat-decline", "chat-continue", "chat-interrupt",
       "chat-loss", "chat-reopen", "chat-revoked"]
ASSETS = ["index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm"]


def pin(path):
    # Fixture only. In production the reviewer, not this tool, owns the pins.
    raw = path.read_bytes()
    return {"bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()}


class ReceiptIntegrity(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="dreaming-receipt-fixture-")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.packet = self.root / "packet"
        self.dist = self.root / "dist"
        self.drivers = self.root / "drivers"
        for directory in (self.packet, self.dist, self.drivers):
            directory.mkdir()
        self.paths = {
            "server": self.root / "server",
            "fixture": self.root / "fixture",
            "driver": self.drivers / "core_journey.py",
            "helper": self.drivers / "browser.py",
            "video": self.packet / "journey.webm",
        }
        for name in ASSETS:
            self.paths[name] = self.dist / name
        for name, path in self.paths.items():
            path.write_bytes(("synthetic bytes only: " + name).encode())
        self.manifest_path = self.root / "independently-reviewed.json"
        self.report_path = self.packet / "cases.json"
        self.reviewed = dict(schema=1, kind="dreaming-core-journey-receipt", candidate=CANDIDATE,
                             tree=TREE, profile="release", platform="Linux-synthetic", browser="Synthetic",
                             caseIds=IDS, **{name: pin(self.paths[name]) for name in
                                            ("server", "fixture", "driver", "helper", "video")},
                             assets={name: pin(self.paths[name]) for name in ASSETS})
        self.report = dict(candidate=CANDIDATE, profile="release", platform="Linux-synthetic",
                           browser="Synthetic", requirement="CORE_A 6.7.5, 6.7.7 (paired browser subset), 10–11",
                           setup="Temporary Unicode Git project, paired browser, no Mission",
                           mode="Rust + WASM + stdio fixture; no model, no Windows, no tool execution",
                           server=self.reviewed["server"]["sha256"], fixture=self.reviewed["fixture"]["sha256"],
                           assets={name: self.reviewed["assets"][name]["sha256"] for name in ASSETS},
                           cases=[], complete=True, pageErrors=[],
                           video=dict(file="journey.webm", sha256=self.reviewed["video"]["sha256"],
                                      viewport={"width": 1370, "height": 900},
                                      timebase="approx. monotonic seconds after new_page, not latency"))
        for i, cid in enumerate(IDS):
            self.report["cases"].append(dict(id=cid, steps="fixture", oracle="expected",
                                            expected="expected", actual=dict(states=["synthetic"],
                                            answers=[], pending=0, conversations=1, composer=1, pairing=0),
                                            verdict="PASS", startSeconds=i, endSeconds=i + 1))
        self.repin_report(self.report)

    def repin_manifest(self, data):
        # Exercise semantic rejection even when a malformed synthetic input
        # has a correctly supplied out-of-band digest.
        self.manifest_path.write_text(json.dumps(data), encoding="utf-8")
        self.manifest_sha = pin(self.manifest_path)["sha256"]

    def repin_report(self, data, *, raw=None):
        if raw is None:
            raw = json.dumps(data).encode("utf-8")
        self.report_path.write_bytes(raw)
        self.reviewed["report"] = pin(self.report_path)
        self.repin_manifest(self.reviewed)

    def verify(self, **changes):
        kwargs = dict(reviewed_manifest=self.manifest_path, manifest_sha256=self.manifest_sha,
                      candidate=CANDIDATE, tree=TREE, packet=self.packet, server=self.paths["server"],
                      fixture=self.paths["fixture"], dist=self.dist, drivers=self.drivers)
        return receipt.verify(**{**kwargs, **changes})

    def test_reviewed_complete_packet(self):
        self.assertEqual(self.verify(), {"candidate": CANDIDATE, "tree": TREE, "caseIds": IDS})

    def test_actual_artifacts_must_match_pins_even_if_report_matches(self):
        for name, path in self.paths.items():
            with self.subTest(artifact=name):
                original = path.read_bytes()
                path.write_bytes(bytes([original[0] ^ 1]) + original[1:])
                with self.assertRaisesRegex(ValueError, "Digest mismatch"):
                    self.verify()
                path.write_bytes(original)
        self.assertEqual(self.verify()["caseIds"], IDS)

    def test_truncated_report_and_video(self):
        for path in (self.report_path, self.paths["video"]):
            with self.subTest(name=path.name):
                original = path.read_bytes()
                path.write_bytes(original[:-1])
                with self.assertRaisesRegex(ValueError, "File size mismatch"):
                    self.verify()
                path.write_bytes(original)

    def test_empty_or_oversized_actual_video(self):
        path = self.paths["video"]
        path.write_bytes(b"")
        with self.assertRaisesRegex(ValueError, "Empty or oversized"):
            self.verify()
        with path.open("wb") as stream:
            stream.truncate(receipt.VIDEO_LIMIT + 1)
        with self.assertRaisesRegex(ValueError, "Empty or oversized"):
            self.verify()
        self.reviewed["video"]["bytes"] = 0
        self.repin_manifest(self.reviewed)
        with self.assertRaisesRegex(ValueError, "Invalid pinned size"):
            self.verify()

    def test_manifest_must_match_separate_expected_digest(self):
        original = self.manifest_sha
        self.manifest_path.write_bytes(self.manifest_path.read_bytes() + b"\n")
        with self.assertRaisesRegex(ValueError, "independently reviewed digest"):
            self.verify(manifest_sha256=original)
        with self.assertRaisesRegex(ValueError, "Invalid hash"):
            self.verify(manifest_sha256="not-a-pin")

    def test_stale_manifest_or_expected_ref(self):
        for field, value in (("candidate", "c" * 40), ("tree", "d" * 40)):
            with self.subTest(field=field):
                changed = {**self.reviewed, field: value}
                self.repin_manifest(changed)
                with self.assertRaisesRegex(ValueError, "Candidate or tree"):
                    self.verify()
                self.repin_manifest(self.reviewed)
                with self.assertRaisesRegex(ValueError, "Candidate or tree"):
                    self.verify(**{field: value})

    def test_manifest_plan_and_asset_inventory_exact(self):
        variants = [
            ({**self.reviewed, "caseIds": IDS[:-1]}, "case plan"),
            ({**self.reviewed, "caseIds": IDS[::-1]}, "case plan"),
            ({**self.reviewed, "schema": True}, "Unsupported"),
            ({**self.reviewed, "assets": {k: v for k, v in self.reviewed["assets"].items()
                                        if k != "index.html"}}, "asset pins"),
            ({**self.reviewed, "assets": {**self.reviewed["assets"], "../surprise": self.reviewed["server"]}},
             "asset pins"),
        ]
        for changed, reason in variants:
            with self.subTest(reason=reason):
                self.repin_manifest(changed)
                with self.assertRaisesRegex(ValueError, reason):
                    self.verify()

    def test_incomplete_or_scope_mismatch_even_with_repin(self):
        for key, value in (("complete", False), ("complete", 1), ("pageErrors", ["SyntheticError"]),
                           ("candidate", "c" * 40), ("profile", "debug"),
                           ("platform", "Windows-synthetic"), ("mode", "model"),
                           ("server", "f" * 64), ("fixture", "f" * 64)):
            with self.subTest(key=key):
                self.repin_report({**self.report, key: value})
                with self.assertRaises(ValueError):
                    self.verify()

    def test_partial_duplicate_reordered_and_failed_cases(self):
        cases = self.report["cases"]
        variants = [
            cases[:-1],
            [*cases[:-1], cases[0]],
            cases[::-1],
            [*cases[:-1], {**cases[-1], "verdict": "FAIL"}],
            [*cases[:-1], {**cases[-1], "verdict": "NOT_RUN"}],
        ]
        for changed in variants:
            with self.subTest(ids=[c["id"] for c in changed]):
                self.repin_report({**self.report, "cases": changed})
                with self.assertRaisesRegex(ValueError, "Missing or extra cases|Unexpected case ID"):
                    self.verify()

    def test_empty_or_malformed_oracle_and_observation(self):
        for fields in ({"expected": "other"}, {"oracle": ""}, {"actual": {}},
                       {"actual": {**self.report["cases"][0]["actual"], "pending": True}},
                       {"actual": {**self.report["cases"][0]["actual"], "answers": "not-list"}}):
            with self.subTest(fields=fields):
                changed = deepcopy(self.report)
                changed["cases"][0].update(fields)
                self.repin_report(changed)
                with self.assertRaisesRegex(ValueError, "oracle|case observation"):
                    self.verify()

    def test_invalid_time_ranges(self):
        for field, value in (("startSeconds", True), ("startSeconds", 1),
                             ("endSeconds", 0), ("endSeconds", -1), ("endSeconds", float("nan")),
                             ("endSeconds", float("inf")), ("endSeconds", 10 ** 309)):
            with self.subTest(field=field, value=value):
                changed = deepcopy(self.report)
                changed["cases"][0][field] = value
                self.repin_report(changed)
                with self.assertRaisesRegex(ValueError, "time range|Nonfinite"):
                    self.verify()

    def test_malformed_and_duplicate_json(self):
        original = self.report_path.read_bytes()
        malformed = (b"[1,2]", b"\xff", b"{", original.replace(b'"complete": true',
                     b'"complete": false, "complete": true'),
                     original.replace(b'"pending": 0', b'"pending": 1, "pending": 0', 1))
        for raw in malformed:
            with self.subTest(raw_kind=len(raw)):
                self.repin_report(self.report, raw=raw)
                with self.assertRaises(ValueError):
                    self.verify()
        self.repin_report(self.report)
        self.manifest_path.write_bytes(self.manifest_path.read_bytes().replace(
            b'"schema": 1', b'"schema": 2, "schema": 1'))
        self.manifest_sha = pin(self.manifest_path)["sha256"]
        with self.assertRaisesRegex(ValueError, "Repeated JSON key"):
            self.verify()

    def test_receipt_file_names_and_hashes_not_authority(self):
        for video in ({**self.report["video"], "file": "../other.webm"},
                      {**self.report["video"], "sha256": "f" * 64},
                      {**self.report["video"], "viewport": {"width": 1370.0, "height": 900}}):
            with self.subTest(video=video):
                self.repin_report({**self.report, "video": video})
                with self.assertRaisesRegex(ValueError, "video"):
                    self.verify()
        self.repin_report({**self.report, "assets": {**self.report["assets"], "boot.js": "f" * 64}})
        with self.assertRaisesRegex(ValueError, "asset inventory"):
            self.verify()

    def test_missing_symlink_hardlink_and_traversal_rejected(self):
        server = self.paths["server"]
        copy = self.root / "copy.bin"
        copy.write_bytes(server.read_bytes())
        self.assertEqual(self.verify(server=copy)["caseIds"], IDS)
        with self.assertRaises(ValueError):
            self.verify(server=self.root / "missing")
        link = self.root / "symlink"
        link.symlink_to(copy)
        with self.assertRaises(ValueError):
            self.verify(server=link)
        linked_directory = self.root / "linked-dir"
        linked_directory.symlink_to(self.dist, target_is_directory=True)
        with self.assertRaises(ValueError):
            self.verify(dist=linked_directory)
        hardlink = self.root / "hardlink"
        os.link(copy, hardlink)
        with self.assertRaises(ValueError):
            self.verify(server=hardlink)
        with self.assertRaisesRegex(ValueError, "Unsafe explicit path"):
            self.verify(server=self.dist / ".." / "server")
        with self.assertRaises(ValueError):
            self.verify(server=self.dist)
        fifo = self.root / "pipe"
        os.mkfifo(fifo)
        with self.assertRaises(ValueError):
            self.verify(server=fifo)

    def test_cli_outputs_only_integrity_scope_and_nonzero_rejection(self):
        args = [sys.executable, "-B", str(Path(receipt.__file__).resolve()),
                str(self.manifest_path), "--manifest-sha256", self.manifest_sha,
                "--candidate", CANDIDATE, "--tree", TREE, "--packet", str(self.packet),
                "--server", str(self.paths["server"]), "--dist", str(self.dist),
                "--fixture", str(self.paths["fixture"]), "--drivers", str(self.drivers)]
        completed = subprocess.run(args, capture_output=True, text=True, timeout=10)
        self.assertEqual(completed.returncode, 0, completed.stderr)
        self.assertIn("not execution", completed.stdout)
        self.paths["fixture"].write_bytes(b"tamper")
        failed = subprocess.run(args, capture_output=True, text=True, timeout=10)
        self.assertNotEqual(failed.returncode, 0)
        self.assertNotIn("Integrity matched", failed.stdout)


if __name__ == "__main__":
    unittest.main()
