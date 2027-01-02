"""Synthetic integrity tests for the guarded context receipt; no actual app/Git/browser."""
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
import worktree_context_receipt as original
import worktree_context_guarded_receipt as guarded
from test_details_focus_guarded_receipt import pin, source_manifest

CANDIDATE = "a" * 40
CASE_ID = "L6-080"
ASSETS = common.ASSETS
HELPERS = ("browser.py", "worktree_cleanup_preview.py",
           "worktrees_manager.py", "worktree_read_guard.py")


class GuardedWorktreeIntegrity(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="dreaming-guarded-context-integrity-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.product_root = self.root / "product"
        self.qa_root = self.root / "qa"
        self.packet = self.root / "packet"
        self.dist = self.root / "dist"
        for d in (self.product_root, self.qa_root / "ui/tests", self.packet, self.dist):
            d.mkdir(parents=True)
        self.paths = {
            "productSource": self.product_root / "Cargo.toml",
            "driver": self.qa_root / guarded.DRIVER_PATH,
            "other": self.qa_root / "ui/tests/other.py",
            "server": self.root / "server",
            "video": self.packet / "journey.webm",
            "exit": self.packet / "process-exit.txt",
            **{name: self.qa_root / "ui/tests" / name for name in HELPERS},
            **{name: self.dist / name for name in ASSETS},
        }
        for name, p in self.paths.items():
            raw = (f'raise AssertionError("Never import opaque synthetic {name}")\n'.encode()
                   if name in ("driver", "other", *HELPERS)
                   else f"synthetic artifact only: {name}".encode())
            p.write_bytes(raw)
        self.paths["server"].chmod(0o700)
        self.paths["exit"].write_bytes(b"0\n")
        self.qa_names = tuple(str(self.paths[name].relative_to(self.qa_root))
                              for name in ("driver", "other", *HELPERS))
        self.product = source_manifest(self.product_root, ("Cargo.toml",))
        self.qa = source_manifest(self.qa_root, self.qa_names)
        self.tree, self.qa_tree = self.product["tree"], self.qa["tree"]
        self.preflight_path = self.root / "reviewed-preflight.json"
        self.receipt_path = self.root / "reviewed-receipt.json"
        self.driver_kit_path = self.root / "reviewed-driver-kit.json"
        self.report_path = self.packet / "cases.json"
        self.preflight = dict(schema=1, kind="dreaming-browser-kit-preflight", profile="release",
                              product=self.product, qa=self.qa, driver=guarded.DRIVER_PATH,
                              server=pin(self.paths["server"]), fixture=None,
                              assets={name: pin(self.paths[name]) for name in ASSETS})
        self.repin_preflight(self.preflight)
        self.reviewed = dict(schema=1, kind=guarded.KIND, candidate=CANDIDATE, tree=self.tree,
                             qaTree=self.qa_tree, preflightManifestSha256=self.preflight_sha,
                             profile="release", platform="Linux-synthetic", browser="Synthetic",
                             caseIds=[CASE_ID], repositoryContextSource=original.CONTEXT_SOURCE,
                             **{name: pin(self.paths[name]) for name in ("server", "driver", "video", "exit")},
                             assets={name: pin(self.paths[name]) for name in ASSETS},
                             helpers={name: pin(self.paths[name]) for name in HELPERS})
        self.driver_kit = dict(revision=CANDIDATE, profile="release",
                               repositoryContextSource=original.CONTEXT_SOURCE,
                               sha256=original.pins(self.reviewed))
        self.repin_driver_kit(self.driver_kit)
        self.report = dict(candidate=CANDIDATE, repositoryContextSource=original.CONTEXT_SOURCE,
                           profile="release", browser="Synthetic", sha256=original.pins(self.reviewed),
                           rows=[2, 1, 0, 2], inventoryReads=1, worktreeWrites=0,
                           blockedCreateAttempts=0, videoSha256=self.reviewed["video"]["sha256"],
                           scope=original.SCOPE)
        self.repin_report(self.report)
        self.real_driver = deepcopy(guarded.APPROVED_DRIVER)
        self.real_helpers = deepcopy(guarded.APPROVED_HELPERS)
        overrides = mock.patch.multiple(guarded, APPROVED_DRIVER=pin(self.paths["driver"]),
                                        APPROVED_HELPERS=deepcopy(self.reviewed["helpers"]))
        overrides.start()
        self.addCleanup(overrides.stop)

    def repin_preflight(self, data):
        self.preflight_path.write_text(json.dumps(data), encoding="utf-8")
        self.preflight_sha = pin(self.preflight_path)["sha256"]

    def bind_current_preflight(self):
        self.reviewed["preflightManifestSha256"] = self.preflight_sha
        self.repin_receipt(self.reviewed)

    def repin_receipt(self, data):
        self.receipt_path.write_text(json.dumps(data), encoding="utf-8")
        self.receipt_sha = pin(self.receipt_path)["sha256"]

    def repin_driver_kit(self, data, *, raw=None):
        self.driver_kit_path.write_bytes(json.dumps(data).encode() if raw is None else raw)
        self.reviewed["kit"] = pin(self.driver_kit_path)
        self.repin_receipt(self.reviewed)

    def repin_report(self, data, *, raw=None):
        self.report_path.write_bytes(json.dumps(data).encode() if raw is None else raw)
        self.reviewed["report"] = pin(self.report_path)
        self.repin_receipt(self.reviewed)

    def verify(self, **changes):
        args = dict(reviewed_manifest=self.receipt_path, manifest_sha256=self.receipt_sha,
                    candidate=CANDIDATE, tree=self.tree, qa_tree=self.qa_tree,
                    preflight_manifest=self.preflight_path,
                    preflight_manifest_sha256=self.preflight_sha,
                    product_root=self.product_root, qa_root=self.qa_root,
                    packet=self.packet, server=self.paths["server"], dist=self.dist,
                    kit=self.driver_kit_path)
        return guarded.verify(**{**args, **changes})

    def test_complete_guarded_synthetic_receipt(self):
        self.assertEqual(self.verify(), {"candidate": CANDIDATE, "tree": self.tree,
                                        "qaTree": self.qa_tree, "caseIds": [CASE_ID]})

    def test_zero_blocked_create_attempts_is_an_exact_new_fact(self):
        for bad in (1, -1, False, True, 0.0, "0", None):
            with self.subTest(value=bad):
                self.repin_report({**self.report, "blockedCreateAttempts": bad})
                with self.assertRaisesRegex(ValueError, "blocked checkout-create"):
                    self.verify()
        missing = deepcopy(self.report)
        missing.pop("blockedCreateAttempts")
        self.repin_report(missing)
        with self.assertRaisesRegex(ValueError, "Invalid fields"):
            self.verify()
        self.repin_report(self.report)
        self.assertEqual(self.verify()["caseIds"], [CASE_ID])

    def test_fixed_driver_and_four_helpers_cannot_be_selected_by_caller(self):
        self.assertEqual(self.real_driver, {"bytes": 6459, "sha256":
            "227ed8591328427beb3b7bf9dfed77ab76ab8d0277aefc5b386c9baa635031b8"})
        self.assertEqual(self.real_helpers, {
            "browser.py": {"bytes": 63114, "sha256":
                "7295a7bf7c7c6520dc2c81a9a231ae801119aaf9ba8beda4be4201cfb9279ada"},
            "worktree_cleanup_preview.py": {"bytes": 9491, "sha256":
                "39d675b47d8c7e924bbaf0d7aff6c4cca394d1da40433d27a8eaf330a6386bed"},
            "worktrees_manager.py": {"bytes": 11912, "sha256":
                "7cb4fbd801cd9b005c62e4a8d38fac6acdb7b99c801f24e07760667a3efeb628"},
            "worktree_read_guard.py": {"bytes": 624, "sha256":
                "97aadb158aefdb0c41017e74db00e8a0c1eceab2f1be21c14313b5e3dd3b7fc3"},
        })
        with mock.patch.object(guarded, "APPROVED_DRIVER", self.real_driver):
            with self.assertRaisesRegex(ValueError, "exact approved guarded worktree source"):
                self.verify()
        with mock.patch.object(guarded, "APPROVED_HELPERS", self.real_helpers):
            with self.assertRaisesRegex(ValueError, "exact approved guarded worktree sources"):
                self.verify()
        for name in HELPERS:
            with self.subTest(helper=name):
                changed = deepcopy(self.reviewed)
                changed["helpers"][name]["sha256"] = "f" * 64
                self.repin_receipt(changed)
                with self.assertRaisesRegex(ValueError, "exact approved guarded worktree sources"):
                    self.verify()

    def test_original_and_guarded_are_disjoint_even_with_matching_scope(self):
        self.assertEqual(original.APPROVED_DRIVER, {"bytes": 5856, "sha256":
            "652e9f020725984d676e09ee9b753c1c5a3c8995382e394a102a41bd6ada9b54"})
        with self.assertRaises(ValueError):
            original.manifest(self.reviewed, CANDIDATE, self.tree)
        old = {name: self.reviewed[name] for name in original.MANIFEST_FIELDS.split()}
        old["kind"] = original.KIND
        old["helpers"] = {name: self.reviewed["helpers"][name] for name in original.HELPERS}
        old["driver"] = self.real_driver
        with self.assertRaisesRegex(ValueError, "exact approved worktree source"):
            original.manifest(old, CANDIDATE, self.tree)
        old["driver"] = original.APPROVED_DRIVER
        original.manifest(old, CANDIDATE, self.tree)
        with self.assertRaises(ValueError):
            guarded.manifest(old, CANDIDATE, self.tree, self.qa_tree, self.preflight_sha)
        with self.assertRaises(ValueError):
            original.inspect(self.report, old)
        self.repin_receipt({**self.reviewed, "driver": original.APPROVED_DRIVER})
        with self.assertRaisesRegex(ValueError, "exact approved guarded worktree source"):
            self.verify()

    def test_independent_manifest_digests_candidate_and_both_trees(self):
        receipt = self.receipt_path.read_bytes()
        self.receipt_path.write_bytes(receipt + b"\n")
        with self.assertRaisesRegex(ValueError, "Receipt manifest differs"):
            self.verify()
        self.receipt_path.write_bytes(receipt)
        before = self.preflight_path.read_bytes()
        self.preflight_path.write_bytes(before + b"\n")
        with self.assertRaisesRegex(ValueError, "Manifest differs"):
            self.verify()
        self.preflight_path.write_bytes(before)
        for key in ("candidate", "tree", "qa_tree"):
            with self.subTest(identity=key):
                with self.assertRaisesRegex(ValueError, "independently expected source"):
                    self.verify(**{key: "f" * 40})
        with self.assertRaisesRegex(ValueError, "bind the independently reviewed"):
            self.verify(preflight_manifest_sha256="f" * 64)
        self.assertEqual(self.verify()["qaTree"], self.qa_tree)

    def test_preflight_exact_driver_no_fixture_and_complete_roots(self):
        for changes, error in (({"driver": "ui/tests/other.py"}, "exact guarded worktree context journey"),
                               ({"fixture": self.preflight["server"]}, "Fixture presence mismatch")):
            with self.subTest(changes=changes):
                self.repin_preflight({**self.preflight, **changes})
                self.bind_current_preflight()
                with self.assertRaisesRegex(ValueError, error):
                    self.verify()
        self.repin_preflight(self.preflight)
        self.bind_current_preflight()
        for root in (self.product_root, self.qa_root):
            extra = root / "unreviewed.txt"
            extra.write_bytes(b"extra")
            with self.assertRaises(ValueError):
                self.verify()
            extra.unlink()
        guard = self.paths["worktree_read_guard.py"]
        before = guard.read_bytes()
        guard.unlink()
        with self.assertRaises(ValueError):
            self.verify()
        guard.write_bytes(before)
        self.assertEqual(self.verify()["tree"], self.tree)

    def test_actual_source_server_assets_kit_report_exit_media_bytes(self):
        paths = {**self.paths, "driverKit": self.driver_kit_path, "report": self.report_path}
        for name, p in paths.items():
            with self.subTest(artifact=name):
                before = p.read_bytes()
                p.write_bytes(bytes([before[0] ^ 1]) + before[1:])
                with self.assertRaises(ValueError):
                    self.verify()
                p.write_bytes(before)
        self.assertEqual(self.verify()["caseIds"], [CASE_ID])

    def test_cross_bind_server_and_assets_with_real_preflight(self):
        for name in ("server", *ASSETS):
            with self.subTest(artifact=name):
                changed = deepcopy(self.reviewed)
                if name == "server":
                    changed["server"]["sha256"] = "f" * 64
                else:
                    changed["assets"][name]["sha256"] = "f" * 64
                report = {**self.report, "sha256": original.pins(changed)}
                kit = {**self.driver_kit, "sha256": original.pins(changed)}
                self.report_path.write_text(json.dumps(report), encoding="utf-8")
                self.driver_kit_path.write_text(json.dumps(kit), encoding="utf-8")
                changed["report"] = pin(self.report_path)
                changed["kit"] = pin(self.driver_kit_path)
                self.repin_receipt(changed)
                with self.assertRaisesRegex(ValueError, "Digest mismatch"):
                    self.verify()
        self.repin_driver_kit(self.driver_kit)
        self.repin_report(self.report)
        self.assertEqual(self.verify()["caseIds"], [CASE_ID])

    def test_flat_report_still_requires_independent_exact_exit_record(self):
        for raw in (b"1\n", b"0", b"0\r\n", b"00\n", b"0\n\n"):
            with self.subTest(raw=raw):
                self.paths["exit"].write_bytes(raw)
                self.reviewed["exit"] = pin(self.paths["exit"])
                self.repin_receipt(self.reviewed)
                with self.assertRaisesRegex(ValueError, "exact zero exit"):
                    self.verify()
        self.paths["exit"].unlink()
        with self.assertRaises(ValueError):
            self.verify()
        self.paths["exit"].write_bytes(b"0\n")
        self.reviewed["exit"] = pin(self.paths["exit"])
        self.repin_receipt(self.reviewed)
        self.assertEqual(self.verify()["caseIds"], [CASE_ID])

    def test_retained_oracles_and_no_invented_flat_report_fields(self):
        for fields in ({"rows": [2, 0, 1, 2]}, {"rows": [2, True, 0, 2]},
                       {"inventoryReads": 2}, {"inventoryReads": True}, {"worktreeWrites": 1},
                       {"worktreeWrites": False}, {"repositoryContextSource": "f" * 40},
                       {"scope": "broader scope"}, {"profile": "debug"},
                       {"complete": True}, {"caseId": CASE_ID}, {"platform": "Linux"},
                       {"videoBytes": 123}, {"processExit": 0}):
            with self.subTest(fields=fields):
                self.repin_report({**self.report, **fields})
                with self.assertRaises(ValueError):
                    self.verify()
        raw = json.dumps(self.report).encode().replace(b'"blockedCreateAttempts": 0',
                b'"blockedCreateAttempts": 1, "blockedCreateAttempts": 0')
        self.repin_report(self.report, raw=raw)
        with self.assertRaisesRegex(ValueError, "Repeated JSON key"):
            self.verify()
        self.repin_report(self.report)
        self.assertEqual(self.verify()["caseIds"], [CASE_ID])

    def test_original_four_field_driver_kit_is_separately_exact(self):
        for fields in ({"revision": "f" * 40}, {"profile": "debug"}, {"repositoryContextSource": "f" * 40},
                       {"sha256": {}}, {"extra": True}):
            with self.subTest(fields=fields):
                self.repin_driver_kit({**self.driver_kit, **fields})
                with self.assertRaises(ValueError):
                    self.verify()
        raw = json.dumps(self.driver_kit).encode().replace(b'"profile": "release"',
                                                           b'"profile": "debug", "profile": "release"')
        self.repin_driver_kit(self.driver_kit, raw=raw)
        with self.assertRaisesRegex(ValueError, "Repeated JSON key"):
            self.verify()
        self.repin_driver_kit(self.driver_kit)
        self.assertEqual(self.verify()["caseIds"], [CASE_ID])

    def test_positive_media_bytes_and_strict_receipt_manifest(self):
        for fields in ({"schema": True}, {"kind": original.KIND}, {"profile": "debug"},
                       {"platform": "Windows-synthetic"}, {"caseIds": []}, {"extra": 1}):
            with self.subTest(fields=fields):
                self.repin_receipt({**self.reviewed, **fields})
                with self.assertRaises(ValueError):
                    self.verify()
        self.repin_receipt(self.reviewed)
        raw = self.receipt_path.read_bytes().replace(b'"schema": 1', b'"schema": 1, "schema": 1')
        self.receipt_path.write_bytes(raw)
        self.receipt_sha = pin(self.receipt_path)["sha256"]
        with self.assertRaisesRegex(ValueError, "Repeated JSON key"):
            self.verify()
        self.repin_receipt(self.reviewed)
        video = self.paths["video"]
        before = video.read_bytes()
        video.write_bytes(b"")
        with self.assertRaises(ValueError):
            self.verify()
        self.repin_receipt({**self.reviewed, "video": pin(video)})
        with self.assertRaises(ValueError):
            self.verify()
        video.write_bytes(before)
        self.repin_receipt(self.reviewed)
        self.assertEqual(self.verify()["caseIds"], [CASE_ID])

    def test_explicit_paths_do_not_follow_links_or_traversal(self):
        for path in (self.paths["worktree_read_guard.py"], self.paths["video"], self.driver_kit_path):
            with self.subTest(path=path.name):
                raw = path.read_bytes()
                alias = self.root / ("copy-" + path.name)
                alias.write_bytes(raw)
                path.unlink()
                path.symlink_to(alias)
                with self.assertRaises(ValueError):
                    self.verify()
                path.unlink()
                os.link(alias, path)
                with self.assertRaises(ValueError):
                    self.verify()
                path.unlink()
                path.write_bytes(raw)
                alias.unlink()
        root_alias = self.root / "qa-alias"
        root_alias.symlink_to(self.qa_root, target_is_directory=True)
        with self.assertRaises(ValueError):
            self.verify(qa_root=root_alias)
        with self.assertRaises(ValueError):
            self.verify(qa_root=self.root / "qa/../qa")
        with self.assertRaises(ValueError):
            self.verify(kit=self.root / "packet/../reviewed-driver-kit.json")
        self.assertEqual(self.verify()["qaTree"], self.qa_tree)

    def test_default_cli_rejects_synthetic_sources_and_does_not_echo_paths(self):
        result = subprocess.run(
            [sys.executable, "-B", str(Path(guarded.__file__).resolve()), str(self.receipt_path),
             "--manifest-sha256", self.receipt_sha, "--candidate", CANDIDATE,
             "--tree", self.tree, "--qa-tree", self.qa_tree,
             "--preflight-manifest", str(self.preflight_path),
             "--preflight-manifest-sha256", self.preflight_sha,
             "--product-root", str(self.product_root), "--qa-root", str(self.qa_root),
             "--packet", str(self.packet), "--server", str(self.paths["server"]),
             "--dist", str(self.dist), "--kit", str(self.driver_kit_path)], capture_output=True, text=True)
        self.assertEqual(result.returncode, 1)
        self.assertIn("Integrity rejected", result.stderr)
        self.assertNotIn(str(self.root), result.stderr)
        self.assertNotIn("Never import opaque synthetic", result.stderr)


if __name__ == "__main__":
    unittest.main()
