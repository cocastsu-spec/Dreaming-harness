"""Synthetic offline L6-080 receipt checks, never UI or media execution."""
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
import worktree_context_receipt as context

CANDIDATE = "a" * 40
TREE = "b" * 40
SOURCE = "520135759ce7fbfb041c6b69827c72f95923df6f"
ASSETS = ["index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm"]
HELPERS = ["browser.py", "worktree_cleanup_preview.py", "worktrees_manager.py"]


def pin(path):
    raw = path.read_bytes()
    return {"bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()}


class WorktreeReceipt(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="dreaming-worktree-receipt-fixture-")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.packet, self.dist, self.drivers = (self.root / p for p in ("packet", "dist", "drivers"))
        for directory in (self.packet, self.dist, self.drivers):
            directory.mkdir()
        self.paths = {
            "server": self.root / "server",
            "driver": self.drivers / "worktree_repository_context.py",
            "video": self.packet / "journey.webm",
        }
        self.paths.update({name: self.dist / name for name in ASSETS})
        self.paths.update({name: self.drivers / name for name in HELPERS})
        for name, path in self.paths.items():
            path.write_bytes(("synthetic bytes only: " + name).encode())
        # Production default is a fixed reviewed source hash. Substitute only
        # the synthetic driver bytes in these local fixture controls.
        self.author_pin = context.APPROVED_DRIVER.copy()
        guard = mock.patch.object(context, "APPROVED_DRIVER", pin(self.paths["driver"]))
        guard.start()
        self.addCleanup(guard.stop)
        self.kit_path = self.root / "reviewed-kit.json"
        self.manifest_path = self.root / "reviewed.json"
        self.report_path = self.packet / "cases.json"
        self.exit_path = self.packet / "process-exit.txt"
        self.exit_path.write_bytes(b"0\n")
        self.reviewed = dict(schema=1, kind="dreaming-worktree-context-receipt",
                             candidate=CANDIDATE, tree=TREE, profile="release",
                             platform="Linux-synthetic", browser="Synthetic", caseIds=["L6-080"],
                             repositoryContextSource=SOURCE,
                             **{name: pin(self.paths[name]) for name in ("server", "driver", "video")},
                             assets={name: pin(self.paths[name]) for name in ASSETS},
                             helpers={name: pin(self.paths[name]) for name in HELPERS},
                             exit=pin(self.exit_path))
        hashes = {"server": self.reviewed["server"]["sha256"],
                  **{name: self.reviewed["assets"][name]["sha256"] for name in ASSETS}}
        self.report = dict(candidate=CANDIDATE, repositoryContextSource=SOURCE, profile="release",
                           browser="Synthetic", sha256=hashes, rows=[2, 1, 0, 2],
                           inventoryReads=1, worktreeWrites=0,
                           videoSha256=self.reviewed["video"]["sha256"],
                           scope="Paired Linux Chromium; ordinary Unicode repository label, no peer or authority cases.")
        self.kit = dict(revision=CANDIDATE, profile="release", repositoryContextSource=SOURCE,
                        sha256=hashes)
        self.kit_path.write_text(json.dumps(self.kit), encoding="utf-8")
        self.reviewed["kit"] = pin(self.kit_path)
        self.repin_report(self.report)

    def repin_manifest(self, data):
        self.manifest_path.write_text(json.dumps(data), encoding="utf-8")
        self.manifest_sha = pin(self.manifest_path)["sha256"]

    def repin_report(self, data, *, raw=None):
        self.report_path.write_bytes(json.dumps(data).encode("utf-8") if raw is None else raw)
        self.reviewed["report"] = pin(self.report_path)
        self.repin_manifest(self.reviewed)

    def repin_kit(self, data, *, raw=None):
        self.kit_path.write_bytes(json.dumps(data).encode("utf-8") if raw is None else raw)
        self.reviewed["kit"] = pin(self.kit_path)
        self.repin_manifest(self.reviewed)

    def verify(self, **changes):
        kwargs = dict(reviewed_manifest=self.manifest_path, manifest_sha256=self.manifest_sha,
                      candidate=CANDIDATE, tree=TREE, packet=self.packet, server=self.paths["server"],
                      dist=self.dist, drivers=self.drivers, kit=self.kit_path)
        return context.verify(**{**kwargs, **changes})

    def test_reviewed_flat_receipt_and_separate_zero_exit(self):
        self.assertEqual(self.verify(), {"candidate": CANDIDATE, "tree": TREE, "caseIds": ["L6-080"]})

    def test_exact_approved_driver_not_caller_selectable(self):
        self.assertEqual(self.author_pin, {
            "bytes": 5856,
            "sha256": "652e9f020725984d676e09ee9b753c1c5a3c8995382e394a102a41bd6ada9b54",
        })
        with mock.patch.object(context, "APPROVED_DRIVER", self.author_pin):
            with self.assertRaisesRegex(ValueError, "exact approved worktree source"):
                self.verify()
        self.repin_manifest({**self.reviewed, "driver": {**self.reviewed["driver"], "sha256": "f" * 64}})
        with self.assertRaisesRegex(ValueError, "exact approved worktree source"):
            self.verify()

    def test_written_receipt_alone_is_not_completion(self):
        self.exit_path.unlink()
        with self.assertRaises(ValueError):
            self.verify()
        for raw in (b"1\n", b"0", b"00\n", b"0\r\n", b"false\n"):
            with self.subTest(exit=raw):
                self.exit_path.write_bytes(raw)
                # Semantic check even with a separately pinned malformed
                # synthetic exit record, not merely a stale digest.
                self.reviewed["exit"] = pin(self.exit_path)
                self.repin_manifest(self.reviewed)
                with self.assertRaisesRegex(ValueError, "exact zero exit record"):
                    self.verify()
        self.exit_path.write_bytes(b"")
        self.reviewed["exit"] = pin(self.exit_path)
        self.repin_manifest(self.reviewed)
        with self.assertRaisesRegex(ValueError, "Invalid pinned size"):
            self.verify()

    def test_empty_clip_rejected_even_with_consistent_receipt(self):
        self.paths["video"].write_bytes(b"")
        with self.assertRaisesRegex(ValueError, "Empty or oversized file"):
            self.verify()
        self.reviewed["video"] = pin(self.paths["video"])
        self.repin_report({**self.report, "videoSha256": self.reviewed["video"]["sha256"]})
        with self.assertRaisesRegex(ValueError, "Invalid pinned size"):
            self.verify()

    def test_all_explicit_artifacts_actual_bytes(self):
        paths = {**self.paths, "kit": self.kit_path, "exit": self.exit_path, "report": self.report_path}
        for name, path in paths.items():
            with self.subTest(artifact=name):
                raw = path.read_bytes()
                path.write_bytes(bytes([raw[0] ^ 1]) + raw[1:])
                with self.assertRaisesRegex(ValueError, "Digest mismatch"):
                    self.verify()
                path.write_bytes(raw)
        self.assertEqual(self.verify()["caseIds"], ["L6-080"])

    def test_truncated_report_and_oversized_film(self):
        raw = self.report_path.read_bytes()
        self.report_path.write_bytes(raw[:-1])
        with self.assertRaisesRegex(ValueError, "File size mismatch"):
            self.verify()
        self.report_path.write_bytes(raw)
        with self.paths["video"].open("wb") as stream:
            stream.truncate(common.VIDEO_LIMIT + 1)
        with self.assertRaisesRegex(ValueError, "Empty or oversized file"):
            self.verify()

    def test_exact_rows_and_endpoint_claims_even_if_repinned(self):
        for key, value in (("rows", [2, 1, 0]), ("rows", [2, 0, 1, 2]),
                           ("rows", [2, True, 0, 2]), ("rows", [2, 1, 0, 2, 2]), ("rows", [2.0, 1, 0, 2]),
                           ("inventoryReads", 2), ("inventoryReads", True),
                           ("worktreeWrites", 1), ("worktreeWrites", False)):
            with self.subTest(key=key, value=value):
                self.repin_report({**self.report, key: value})
                with self.assertRaisesRegex(ValueError, "row sequence|endpoint write count"):
                    self.verify()

    def test_flat_schema_does_not_invent_completion_case_or_media_size(self):
        for key, value in (("complete", True), ("caseIds", ["L6-080"]), ("videoSize", 1),
                           ("platform", "Linux-synthetic"), ("verdict", "PASS")):
            with self.subTest(extra=key):
                self.repin_report({**self.report, key: value})
                with self.assertRaisesRegex(ValueError, "Invalid fields"):
                    self.verify()

    def test_exact_source_scope_hashes_and_kit(self):
        for key, value in (("candidate", "c" * 40), ("profile", "debug"),
                           ("repositoryContextSource", "f" * 40), ("scope", "HTML escaping proved"),
                           ("sha256", {**self.report["sha256"], "server": "f" * 64}),
                           ("videoSha256", "f" * 64)):
            with self.subTest(report=key):
                self.repin_report({**self.report, key: value})
                with self.assertRaises(ValueError):
                    self.verify()
        self.repin_report(self.report)
        for key, value in (("revision", "c" * 40), ("profile", "debug"),
                           ("repositoryContextSource", "f" * 40),
                           ("sha256", {k: v for k, v in self.kit["sha256"].items() if k != "boot.js"})):
            with self.subTest(kit=key):
                self.repin_kit({**self.kit, key: value})
                with self.assertRaisesRegex(ValueError, "kit mismatch"):
                    self.verify()

    def test_independently_reviewed_manifest_source_plan_and_helpers(self):
        raw = self.manifest_path.read_bytes()
        self.manifest_path.write_bytes(raw + b"\n")
        with self.assertRaisesRegex(ValueError, "independently reviewed digest"):
            self.verify()
        self.manifest_path.write_bytes(raw)
        for key, value in (("candidate", "c" * 40), ("tree", "d" * 40),
                           ("caseIds", []), ("caseIds", ["L6-080", "L6-080"]),
                           ("repositoryContextSource", "f" * 40), ("platform", "Windows-synthetic"),
                           ("helpers", {k: v for k, v in self.reviewed["helpers"].items()
                                        if k != "worktrees_manager.py"})):
            with self.subTest(manifest=key):
                self.repin_manifest({**self.reviewed, key: value})
                with self.assertRaises(ValueError):
                    self.verify()
        self.repin_manifest(self.reviewed)
        with self.assertRaisesRegex(ValueError, "Candidate or tree"):
            self.verify(tree="d" * 40)

    def test_duplicate_json_rejected_in_report_and_kit(self):
        raw = self.report_path.read_bytes()
        self.repin_report(self.report, raw=raw.replace(b'"inventoryReads": 1',
                          b'"inventoryReads": 0, "inventoryReads": 1'))
        with self.assertRaisesRegex(ValueError, "Repeated JSON key"):
            self.verify()
        self.repin_report(self.report)
        raw = self.kit_path.read_bytes()
        self.repin_kit(self.kit, raw=raw.replace(b'"profile": "release"',
                       b'"profile": "debug", "profile": "release"'))
        with self.assertRaisesRegex(ValueError, "Repeated JSON key"):
            self.verify()
        self.repin_kit(self.kit)
        self.manifest_path.write_bytes(self.manifest_path.read_bytes().replace(
            b'"schema": 1', b'"schema": 2, "schema": 1'))
        self.manifest_sha = pin(self.manifest_path)["sha256"]
        with self.assertRaisesRegex(ValueError, "Repeated JSON key"):
            self.verify()

    def test_explicit_paths_do_not_follow_links_or_traversal(self):
        kit_link = self.root / "kit-link"
        kit_link.symlink_to(self.kit_path)
        with self.assertRaises(ValueError):
            self.verify(kit=kit_link)
        with self.assertRaisesRegex(ValueError, "Unsafe explicit path"):
            self.verify(server=self.dist / ".." / "server")
        video = self.paths["video"]
        moved = self.root / "video-copy"
        video.rename(moved)
        os.link(moved, video)
        with self.assertRaises(ValueError):
            self.verify()
        video.unlink()
        video.symlink_to(moved)
        with self.assertRaises(ValueError):
            self.verify()

    def test_cli_refuses_synthetic_driver_with_default_production_pin(self):
        args = [sys.executable, "-B", str(Path(context.__file__).resolve()),
                str(self.manifest_path), "--manifest-sha256", self.manifest_sha,
                "--candidate", CANDIDATE, "--tree", TREE, "--packet", str(self.packet),
                "--server", str(self.paths["server"]), "--dist", str(self.dist),
                "--drivers", str(self.drivers), "--kit", str(self.kit_path)]
        result = subprocess.run(args, capture_output=True, text=True, timeout=10)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("exact approved worktree source", result.stderr)
        self.assertNotIn("Integrity matched", result.stdout)


if __name__ == "__main__":
    unittest.main()
