"""Synthetic offline Details receipt checks, never execution or media decoding."""
from copy import deepcopy
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

import browser_receipt as common
import details_focus_receipt as focus

CANDIDATE = "a" * 40
TREE = "b" * 40
CASE_ID = "details-settings-html-modal-ownership"
ASSETS = ["index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm"]


def pin(path):
    raw = path.read_bytes()
    return {"bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()}


def exposed(role, modal=None):
    return dict(present=True, exposed=True, role=role, named=True, modal=modal)


class DetailsIntegrity(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="dreaming-details-receipt-fixture-")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.packet = self.root / "packet"
        self.dist = self.root / "dist"
        self.drivers = self.root / "drivers"
        for directory in (self.packet, self.dist, self.drivers):
            directory.mkdir()
        self.paths = {
            "server": self.root / "server",
            "driver": self.drivers / "details_focus_ownership.py",
            "helper": self.drivers / "browser.py",
            "video": self.packet / "journey.webm",
        }
        self.paths.update({name: self.dist / name for name in ASSETS})
        for name, path in self.paths.items():
            path.write_bytes(("synthetic bytes only: " + name).encode())
        # The production pin is immutable. Substitute it only in these pure
        # synthetic tests; no private source or actual driver execution.
        self.author_pin = focus.APPROVED_DRIVER.copy()
        guard = mock.patch.object(focus, "APPROVED_DRIVER", pin(self.paths["driver"]))
        guard.start()
        self.addCleanup(guard.stop)
        self.manifest_path = self.root / "reviewed.json"
        self.report_path = self.packet / "cases.json"
        self.reviewed = dict(schema=1, kind="dreaming-details-focus-receipt", candidate=CANDIDATE,
                             tree=TREE, profile="release", platform="Linux-synthetic", browser="Synthetic",
                             caseIds=[CASE_ID], **{name: pin(self.paths[name]) for name in
                                                  ("server", "driver", "helper", "video")},
                             assets={name: pin(self.paths[name]) for name in ASSETS})
        self.report = dict(candidate=CANDIDATE, profile="release", platform="Linux-synthetic",
                           server=self.reviewed["server"]["sha256"], driver=self.reviewed["driver"]["sha256"],
                           assets={name: self.reviewed["assets"][name]["sha256"] for name in ASSETS},
                           mode="Local paired Chromium, HTML-native modality and AX only; no OS/WebView2/AT/provider",
                           observations=dict(docked=exposed("complementary"),
                                             settingsDocked=dict(settings=exposed("dialog", True),
                                                                 details=dict(present=False, exposed=False)),
                                             settingsOverlay=dict(settings=exposed("dialog", True),
                                                                  details=dict(present=True, exposed=False,
                                                                               role=None, named=False, modal=None)),
                                             exposedAfterSettings=exposed("dialog", True),
                                             redocked=exposed("complementary", False)),
                           stage="complete", complete=True, browser="Synthetic", pageErrors=[],
                           case=dict(id=CASE_ID, expected="Native HTML Settings remains topmost through resize; "
                                     "closing exposes and focuses Details", startSeconds=1.25, endSeconds=4.75,
                                     actual=dict(settingsKeptFocus=True, settingsStayedExposed=True,
                                                 detailsUnderlyingAXUnexposed=True, detailsReturnedFocus=True,
                                                 redockedFocusRetained=True, unchangedPanel=True, posts=0,
                                                 preferencesUnchanged=True), verdict="PASS"),
                           video=dict(file="journey.webm", sha256=self.reviewed["video"]["sha256"],
                                      size=self.reviewed["video"]["bytes"],
                                      timebase="approx. monotonic seconds before new_page; not latency"))
        self.repin_report(self.report)

    def repin_manifest(self, data):
        self.manifest_path.write_text(json.dumps(data), encoding="utf-8")
        self.manifest_sha = pin(self.manifest_path)["sha256"]

    def repin_report(self, data, *, raw=None):
        self.report_path.write_bytes(json.dumps(data).encode("utf-8") if raw is None else raw)
        self.reviewed["report"] = pin(self.report_path)
        self.repin_manifest(self.reviewed)

    def verify(self, **changes):
        kwargs = dict(reviewed_manifest=self.manifest_path, manifest_sha256=self.manifest_sha,
                      candidate=CANDIDATE, tree=TREE, packet=self.packet, server=self.paths["server"],
                      dist=self.dist, drivers=self.drivers)
        return focus.verify(**{**kwargs, **changes})

    def test_reviewed_one_case(self):
        self.assertEqual(self.verify(), {"candidate": CANDIDATE, "tree": TREE, "caseIds": [CASE_ID]})

    def test_exact_approved_driver_not_user_selectable(self):
        self.assertEqual(self.author_pin, {
            "bytes": 11312,
            "sha256": "2a42b19047c26f373fd0cef6e6fc0dbdade803bacd286a5bd5a8130625d1d375",
        })
        # CLI/default production rejects the synthetic, independently pinned
        # driver rather than accepting any caller-chosen source hash.
        with mock.patch.object(focus, "APPROVED_DRIVER", self.author_pin):
            with self.assertRaisesRegex(ValueError, "exact approved Details source"):
                self.verify()
        changed = {**self.reviewed, "driver": {**self.reviewed["driver"], "sha256": "f" * 64}}
        self.repin_manifest(changed)
        with self.assertRaisesRegex(ValueError, "exact approved Details source"):
            self.verify()

    def test_actual_empty_clip_rejected_even_if_receipt_claims_complete(self):
        self.paths["video"].write_bytes(b"")
        with self.assertRaisesRegex(ValueError, "Empty or oversized file"):
            self.verify()
        # A consistent but empty video + report + manifest is not accepted.
        self.reviewed["video"] = pin(self.paths["video"])
        changed = deepcopy(self.report)
        changed["video"].update(size=0, sha256=self.reviewed["video"]["sha256"])
        self.repin_report(changed)
        with self.assertRaisesRegex(ValueError, "Invalid pinned size"):
            self.verify()

    def test_video_report_size_hash_and_fixed_filename(self):
        for fields in ({"size": 0}, {"size": -1}, {"size": True},
                       {"size": float(self.report["video"]["size"])},
                       {"size": self.report["video"]["size"] + 1},
                       {"sha256": "f" * 64}, {"file": "../other.webm"}, {"timebase": "latency"}):
            with self.subTest(fields=fields):
                changed = deepcopy(self.report)
                changed["video"].update(fields)
                self.repin_report(changed)
                with self.assertRaisesRegex(ValueError, "Receipt video mismatch"):
                    self.verify()

    def test_actual_bytes_all_named_artifacts(self):
        for name, path in self.paths.items():
            with self.subTest(artifact=name):
                raw = path.read_bytes()
                path.write_bytes(bytes([raw[0] ^ 1]) + raw[1:])
                with self.assertRaisesRegex(ValueError, "Digest mismatch"):
                    self.verify()
                path.write_bytes(raw)
        self.assertEqual(self.verify()["caseIds"], [CASE_ID])

    def test_partial_report_and_oversized_clip_not_accepted(self):
        raw = self.report_path.read_bytes()
        self.report_path.write_bytes(raw[:-1])
        with self.assertRaisesRegex(ValueError, "File size mismatch"):
            self.verify()
        tampered = raw.replace(b'"complete": true', b'"complete": null')
        self.assertEqual(len(tampered), len(raw))
        self.assertNotEqual(tampered, raw)
        self.report_path.write_bytes(tampered)
        with self.assertRaisesRegex(ValueError, "Digest mismatch: report"):
            self.verify()
        self.report_path.write_bytes(raw)
        with self.paths["video"].open("wb") as stream:
            stream.truncate(common.VIDEO_LIMIT + 1)
        with self.assertRaisesRegex(ValueError, "Empty or oversized file"):
            self.verify()

    def test_completion_and_exact_scope_even_if_re_pinned(self):
        for key, value in (("complete", False), ("complete", 1), ("stage", "setup"),
                           ("pageErrors", ["SyntheticError"]), ("candidate", "c" * 40),
                           ("profile", "debug"), ("platform", "Windows-synthetic"),
                           ("mode", "different"), ("driver", "f" * 64), ("server", "f" * 64)):
            with self.subTest(field=key):
                self.repin_report({**self.report, key: value})
                with self.assertRaises(ValueError):
                    self.verify()

    def test_exact_case_facts_and_range(self):
        mutations = ({"id": "different"}, {"verdict": "NOT_RUN"}, {"expected": "new oracle"},
                     {"actual": {}}, {"actual": {**self.report["case"]["actual"], "posts": 1}},
                     {"actual": {**self.report["case"]["actual"], "posts": False}},
                     {"actual": {**self.report["case"]["actual"], "settingsKeptFocus": False}},
                     {"actual": {**self.report["case"]["actual"], "settingsStayedExposed": 1}},
                     {"startSeconds": True}, {"endSeconds": 1.25}, {"endSeconds": float("nan")},
                     {"endSeconds": float("inf")})
        for changes in mutations:
            with self.subTest(changes=changes):
                row = {**self.report["case"], **changes}
                self.repin_report({**self.report, "case": row})
                with self.assertRaises(ValueError):
                    self.verify()

    def test_exact_observation_coverage_and_consistency(self):
        for key, replacement in (
                ("docked", exposed("dialog")),
                ("settingsDocked", dict(settings=exposed("dialog", True), details=exposed("dialog", True))),
                ("settingsOverlay", dict(settings=exposed("dialog", True),
                                         details=dict(present=False, exposed=True))),
                ("settingsOverlay", dict(settings=dict(present=False, exposed=False),
                                         details=dict(present=False, exposed=False))),
                ("exposedAfterSettings", exposed("dialog", False)),
                ("redocked", exposed("complementary", True)),
                ("redocked", {**exposed("complementary"), "modal": 0})):
            with self.subTest(stage=key, replacement=replacement):
                changed = deepcopy(self.report)
                changed["observations"][key] = replacement
                self.repin_report(changed)
                with self.assertRaises(ValueError):
                    self.verify()
        changed = deepcopy(self.report)
        del changed["observations"]["settingsOverlay"]
        self.repin_report(changed)
        with self.assertRaisesRegex(ValueError, "Details observations"):
            self.verify()

    def test_reviewed_manifest_digest_source_case_and_assets(self):
        original = self.manifest_path.read_bytes()
        self.manifest_path.write_bytes(original + b"\n")
        with self.assertRaisesRegex(ValueError, "independently reviewed digest"):
            self.verify()
        self.manifest_path.write_bytes(original)
        for key, value in (("candidate", "c" * 40), ("tree", "d" * 40),
                           ("caseIds", []), ("caseIds", [CASE_ID, CASE_ID]),
                           ("assets", {name: entry for name, entry in self.reviewed["assets"].items()
                                        if name != "app.css"})):
            with self.subTest(key=key):
                self.repin_manifest({**self.reviewed, key: value})
                with self.assertRaises(ValueError):
                    self.verify()
        self.repin_manifest(self.reviewed)
        with self.assertRaisesRegex(ValueError, "Candidate or tree"):
            self.verify(tree="d" * 40)

    def test_duplicate_json_and_no_extra_schema(self):
        raw = self.report_path.read_bytes()
        self.repin_report(self.report, raw=raw.replace(b'"complete": true', b'"complete": false, "complete": true'))
        with self.assertRaisesRegex(ValueError, "Repeated JSON key"):
            self.verify()
        self.repin_report({**self.report, "cases": []})
        with self.assertRaisesRegex(ValueError, "Invalid fields"):
            self.verify()
        self.repin_report(self.report)
        self.manifest_path.write_bytes(self.manifest_path.read_bytes().replace(
            b'"schema": 1', b'"schema": 2, "schema": 1'))
        self.manifest_sha = pin(self.manifest_path)["sha256"]
        with self.assertRaisesRegex(ValueError, "Repeated JSON key"):
            self.verify()

    def test_no_symlink_hardlink_or_traversal_even_for_matching_bytes(self):
        alternative = self.root / "linked-server"
        alternative.symlink_to(self.paths["server"])
        with self.assertRaises(ValueError):
            self.verify(server=alternative)
        with self.assertRaisesRegex(ValueError, "Unsafe explicit path"):
            self.verify(server=self.dist / ".." / "server")
        actual_video = self.paths["video"]
        moved = self.root / "moved.webm"
        actual_video.rename(moved)
        with self.assertRaises(ValueError):
            self.verify()
        os.link(moved, actual_video)
        with self.assertRaises(ValueError):
            self.verify()
        actual_video.unlink()
        actual_video.symlink_to(moved)
        with self.assertRaises(ValueError):
            self.verify()

    def test_cli_refuses_nonapproved_synthetic_driver(self):
        args = [sys.executable, "-B", str(Path(focus.__file__).resolve()),
                str(self.manifest_path), "--manifest-sha256", self.manifest_sha,
                "--candidate", CANDIDATE, "--tree", TREE, "--packet", str(self.packet),
                "--server", str(self.paths["server"]), "--dist", str(self.dist),
                "--drivers", str(self.drivers)]
        result = subprocess.run(args, capture_output=True, text=True, timeout=10)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("exact approved Details source", result.stderr)
        self.assertNotIn("Integrity matched", result.stdout)


if __name__ == "__main__":
    unittest.main()
