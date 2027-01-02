"""Independent synthetic fixtures for guarded L6-047 receipt integrity only."""
from contextlib import redirect_stderr, redirect_stdout
from copy import deepcopy
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

import browser_receipt as common
import worktree_named_base_guarded_receipt as named
from test_details_focus_guarded_receipt import pin, source_manifest

CANDIDATE = "a" * 40
SELECTED = "b" * 40
PRIMARY = "c" * 40
ASSETS = common.ASSETS
HELPERS = ("browser.py", "worktree_cleanup_preview.py",
           "worktrees_manager.py", "worktree_read_guard.py")
KEYS = ["Tab", "Tab", "Enter", "Shift+Tab", "Alt+ArrowDown", "ArrowDown",
        "Enter", "Tab", "Enter", "Enter", "Enter"]


class GuardedNamedBaseIntegrity(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="dreaming-guarded-named-base-integrity-")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.product_root = self.root / "product"
        self.qa_root = self.root / "qa"
        self.packet = self.root / "packet"
        self.dist = self.root / "dist"
        for directory in (self.product_root, self.qa_root / "ui/tests", self.packet, self.dist):
            directory.mkdir(parents=True)
        self.paths = {
            "productSource": self.product_root / "Cargo.toml",
            "driver": self.qa_root / named.DRIVER_PATH,
            "other": self.qa_root / "ui/tests/other.py",
            "server": self.root / "server",
            "video": self.packet / "journey.webm",
            "exit": self.packet / "process-exit.txt",
            **{name: self.qa_root / "ui/tests" / name for name in HELPERS},
            **{name: self.dist / name for name in ASSETS},
        }
        for name, path in self.paths.items():
            data = (f'raise AssertionError("Never execute synthetic opaque {name}")\n'.encode()
                    if name in ("driver", "other", *HELPERS)
                    else f"synthetic non-executable artifact: {name}".encode())
            path.write_bytes(data)
        self.paths["server"].chmod(0o700)
        self.paths["exit"].write_bytes(b"0\n")
        self.qa_names = tuple(str(self.paths[name].relative_to(self.qa_root))
                             for name in ("driver", "other", *HELPERS))
        self.product = source_manifest(self.product_root, ("Cargo.toml",))
        self.qa = source_manifest(self.qa_root, self.qa_names)
        self.tree, self.qa_tree = self.product["tree"], self.qa["tree"]
        self.preflight_path = self.root / "reviewed-preflight.json"
        self.receipt_path = self.root / "reviewed-receipt.json"
        self.kit_path = self.root / "reviewed-driver-kit.json"
        self.report_path = self.packet / "cases.json"
        self.preflight = dict(schema=1, kind="dreaming-browser-kit-preflight", profile="release",
                              product=self.product, qa=self.qa, driver=named.DRIVER_PATH,
                              server=pin(self.paths["server"]), fixture=None,
                              assets={name: pin(self.paths[name]) for name in ASSETS})
        self.save_preflight()
        self.base_reviewed = dict(
            schema=1, kind=named.KIND, candidate=CANDIDATE, tree=self.tree, qaTree=self.qa_tree,
            preflightManifestSha256=self.preflight_sha, profile="release", platform="Linux-synthetic",
            browser="Synthetic", caseIds=["L6-047"], namedBaseSource=named.NAMED_BASE_SOURCE,
            branch="fixture/older-base", keys=KEYS.copy(), selectedBase=SELECTED, primaryHead=PRIMARY,
            **{name: pin(self.paths[name]) for name in ("server", "driver", "video", "exit")},
            assets={name: pin(self.paths[name]) for name in ASSETS},
            helpers={name: pin(self.paths[name]) for name in HELPERS})
        self.report = dict(
            candidate=CANDIDATE, namedBaseSource=named.NAMED_BASE_SOURCE, profile="release",
            browser="Synthetic", sha256=named.pins(self.base_reviewed), keyboard="PASS", pointer="NOT_RUN",
            keys=KEYS.copy(), branch="fixture/older-base", selectedBase=SELECTED, primaryHead=PRIMARY,
            inventoryReads=1, createPosts=0, blockedCreateAttempts=0, gitStateUnchanged=True,
            videoSha256=self.base_reviewed["video"]["sha256"],
            scope="Paired Linux Chromium; keyboard selector only, native pointer NOT_RUN.")
        self.kit = dict(revision=CANDIDATE, profile="release", namedBaseSource=named.NAMED_BASE_SOURCE,
                        sha256=named.pins(self.base_reviewed))
        self.save_bundle()
        self.real_driver = deepcopy(named.APPROVED_DRIVER)
        self.real_helpers = deepcopy(named.APPROVED_HELPERS)
        self.overrides = mock.patch.multiple(named, APPROVED_DRIVER=pin(self.paths["driver"]),
                                             APPROVED_HELPERS=deepcopy(self.base_reviewed["helpers"]))
        self.overrides.start()
        self.addCleanup(self.overrides.stop)

    def save_preflight(self, data=None, raw=None):
        self.preflight_path.write_bytes(
            json.dumps(self.preflight if data is None else data).encode() if raw is None else raw)
        self.preflight_sha = pin(self.preflight_path)["sha256"]

    def save_bundle(self, *, reviewed=None, report=None, kit=None,
                    raw_receipt=None, raw_report=None, raw_kit=None):
        self.report_path.write_bytes(json.dumps(self.report if report is None else report).encode()
                                     if raw_report is None else raw_report)
        self.kit_path.write_bytes(json.dumps(self.kit if kit is None else kit).encode()
                                  if raw_kit is None else raw_kit)
        self.reviewed = deepcopy(self.base_reviewed)
        self.reviewed["preflightManifestSha256"] = self.preflight_sha
        self.reviewed["report"] = pin(self.report_path)
        self.reviewed["kit"] = pin(self.kit_path)
        if reviewed is not None:
            self.reviewed.update(reviewed)
        self.receipt_path.write_bytes(json.dumps(self.reviewed).encode()
                                      if raw_receipt is None else raw_receipt)
        self.receipt_sha = pin(self.receipt_path)["sha256"]

    def verify(self, **changes):
        args = dict(reviewed_manifest=self.receipt_path, manifest_sha256=self.receipt_sha,
                    candidate=CANDIDATE, tree=self.tree, qa_tree=self.qa_tree,
                    preflight_manifest=self.preflight_path,
                    preflight_manifest_sha256=self.preflight_sha,
                    product_root=self.product_root, qa_root=self.qa_root,
                    packet=self.packet, server=self.paths["server"], dist=self.dist,
                    kit=self.kit_path)
        return named.verify(**{**args, **changes})

    def test_exact_synthetic_receipt_and_two_valid_arrow_counts(self):
        expected = {"candidate": CANDIDATE, "tree": self.tree,
                    "qaTree": self.qa_tree, "caseIds": ["L6-047"]}
        self.assertEqual(self.verify(), expected)
        keys = KEYS[:6] + ["ArrowDown"] + KEYS[6:]
        self.save_bundle(reviewed={"keys": keys}, report={**self.report, "keys": keys})
        self.assertEqual(self.verify(), expected)
        # The opaque fixture commits may use SHA-1 or SHA-256 in one repository.
        # This is a synthetic schema check, not a SHA-256 Git/browser execution.
        oids = {"selectedBase": "b" * 64, "primaryHead": "c" * 64}
        self.save_bundle(reviewed=oids, report={**self.report, **oids})
        self.assertEqual(self.verify(), expected)

    def test_reopen_keyboard_trace_must_match_independent_expected_and_grammar(self):
        # Exact source sequence: selection, Cancel, reopen, Cancel. The list
        # length alone or a plausible-looking report cannot replace the oracle.
        for bad in (KEYS[:-1], KEYS[:5] + KEYS[6:], KEYS[:-2] + ["Tab", "Enter"],
                    KEYS[:5] + ["ArrowDown"] * 97 + KEYS[6:], ["Enter"] * len(KEYS),
                    " ".join(KEYS), None):
            with self.subTest(trace=bad):
                self.save_bundle(reviewed={"keys": bad}, report={**self.report, "keys": bad})
                with self.assertRaisesRegex(ValueError, "keyboard"):
                    self.verify()
        other_valid = KEYS[:6] + ["ArrowDown"] + KEYS[6:]
        self.save_bundle(report={**self.report, "keys": other_valid})
        with self.assertRaisesRegex(ValueError, "trace mismatch: keys"):
            self.verify()

    def test_independent_distinct_exact_fixture_oids(self):
        for changes in ({"selectedBase": "f" * 12}, {"primaryHead": "G" * 40},
                        {"selectedBase": PRIMARY}, {"primaryHead": None},
                        {"selectedBase": "b" * 64}):
            with self.subTest(changes=changes):
                self.save_bundle(reviewed=changes, report={**self.report, **changes})
                with self.assertRaises(ValueError):
                    self.verify()
        for changes in ({"selectedBase": PRIMARY, "primaryHead": SELECTED},
                        {"selectedBase": "e" * 40}, {"primaryHead": "f" * 40}):
            with self.subTest(changes=changes):
                self.save_bundle(report={**self.report, **changes})
                with self.assertRaisesRegex(ValueError, "scope or trace mismatch"):
                    self.verify()

    def test_exact_integer_request_counts_and_unchanged_fixture(self):
        for field, values in (
                ("inventoryReads", (0, 2, True, 1.0, "1", -1)),
                ("createPosts", (1, -1, False, 0.0, "0", None)),
                ("blockedCreateAttempts", (1, -1, False, 0.0, "0", None))):
            for v in values:
                with self.subTest(field=field, value=v):
                    self.save_bundle(report={**self.report, field: v})
                    with self.assertRaisesRegex(ValueError, "request count: " + field):
                        self.verify()
        for v in (False, 1, "true", None):
            with self.subTest(state=v):
                self.save_bundle(report={**self.report, "gitStateUnchanged": v})
                with self.assertRaisesRegex(ValueError, "Git state"):
                    self.verify()

    def test_exact_scope_and_emitted_flat_fields_no_invention(self):
        for changes in ({"keyboard": "NOT_RUN"}, {"pointer": "PASS"},
                        {"scope": "Actual Windows or pointer PASS"}, {"branch": "other"},
                        {"candidate": "f" * 40}, {"namedBaseSource": "f" * 40},
                        {"profile": "debug"}, {"browser": "Other"}):
            with self.subTest(changes=changes):
                self.save_bundle(report={**self.report, **changes})
                with self.assertRaises(ValueError):
                    self.verify()
        for extra in ("complete", "caseId", "platform", "mediaSize", "exit", "reopen"):
            with self.subTest(extra=extra):
                self.save_bundle(report={**self.report, extra: True})
                with self.assertRaisesRegex(ValueError, "Invalid fields"):
                    self.verify()
        missing = {k: v for k, v in self.report.items() if k != "blockedCreateAttempts"}
        self.save_bundle(report=missing)
        with self.assertRaisesRegex(ValueError, "Invalid fields"):
            self.verify()

    def test_fixed_approved_derivative_and_helper_pins(self):
        self.assertEqual(self.real_driver, {"bytes": 8976, "sha256":
            "641fc07d09b3ac1dcc734c8ad5b9ec37db87e22c2e665cd3debc433055b5ac30"})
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
        with mock.patch.object(named, "APPROVED_DRIVER", self.real_driver):
            with self.assertRaisesRegex(ValueError, "exact approved named-base"):
                self.verify()
        with mock.patch.object(named, "APPROVED_HELPERS", self.real_helpers):
            with self.assertRaisesRegex(ValueError, "exact approved guarded"):
                self.verify()
        for driver in ({"bytes": 8479, "sha256": "a21f447366568cb8f932a59b21ae26dd33d7c732e0adf70550472b12f12f4fe8"},
                       {"bytes": 6459, "sha256": "227ed8591328427beb3b7bf9dfed77ab76ab8d0277aefc5b386c9baa635031b8"}):
            self.save_bundle(reviewed={"driver": driver})
            with self.assertRaisesRegex(ValueError, "exact approved named-base"):
                self.verify()
        for helper in HELPERS:
            changes = deepcopy(self.base_reviewed["helpers"])
            changes[helper]["sha256"] = "f" * 64
            self.save_bundle(reviewed={"helpers": changes})
            with self.assertRaisesRegex(ValueError, "exact approved guarded"):
                self.verify()

    def test_external_reviewed_manifest_digests_candidates_and_trees(self):
        prior = self.receipt_path.read_bytes()
        self.receipt_path.write_bytes(prior + b"\n")
        with self.assertRaisesRegex(ValueError, "Receipt manifest differs"):
            self.verify()
        self.receipt_path.write_bytes(prior)
        prior = self.preflight_path.read_bytes()
        self.preflight_path.write_bytes(prior + b"\n")
        with self.assertRaisesRegex(ValueError, "Manifest differs"):
            self.verify()
        self.preflight_path.write_bytes(prior)
        for identity in ("candidate", "tree", "qa_tree", "preflight_manifest_sha256"):
            with self.subTest(identity=identity):
                with self.assertRaisesRegex(ValueError, "independently expected source"):
                    self.verify(**{identity: "f" * (64 if identity.endswith("sha256") else 40)})
        self.assertEqual(self.verify()["caseIds"], ["L6-047"])

    def test_preflight_complete_roots_exact_driver_no_fixture(self):
        for changes, error in (
                ({"driver": "ui/tests/other.py"}, "exact guarded named-base journey"),
                ({"fixture": self.preflight["server"]}, "Fixture presence mismatch")):
            self.save_preflight({**self.preflight, **changes})
            self.save_bundle()
            with self.assertRaisesRegex(ValueError, error):
                self.verify()
        self.save_preflight()
        self.save_bundle()
        for root in (self.product_root, self.qa_root, self.dist):
            path = root / "unreviewed.txt"
            path.write_bytes(b"synthetic unexpected")
            try:
                with self.assertRaises(ValueError):
                    self.verify()
            finally:
                path.unlink()
        self.assertEqual(self.verify()["caseIds"], ["L6-047"])

    def test_actual_artifacts_same_size_tamper_and_links(self):
        for name in ("server", "driver", "video", *HELPERS, *ASSETS):
            path = self.paths[name]
            original = path.read_bytes()
            try:
                path.write_bytes(bytes([original[0] ^ 1]) + original[1:])
                with self.subTest(name=name), self.assertRaises(ValueError):
                    self.verify()
            finally:
                path.write_bytes(original)
        video = self.paths["video"]
        twin = self.root / "linked-video"
        os.link(video, twin)
        try:
            with self.assertRaises(ValueError):
                self.verify()
        finally:
            twin.unlink()
        moved = self.root / "moved-video"
        video.rename(moved)
        video.symlink_to(moved)
        try:
            with self.assertRaises(ValueError):
                self.verify()
        finally:
            video.unlink()
            moved.rename(video)
        with self.assertRaises(ValueError):
            self.verify(packet=self.packet / ".." / self.packet.name)
        self.assertEqual(self.verify()["caseIds"], ["L6-047"])

    def test_exact_independent_exit_and_nonempty_actual_video(self):
        exit_path = self.paths["exit"]
        for data in (b"1\n", b"0", b"0\r\n", b"0\n\n"):
            exit_path.write_bytes(data)
            self.save_bundle(reviewed={"exit": pin(exit_path)})
            with self.assertRaisesRegex(ValueError, "exact zero exit record"):
                self.verify()
        exit_path.write_bytes(b"0\n")
        video = self.paths["video"]
        original = video.read_bytes()
        video.write_bytes(b"")
        self.save_bundle()
        with self.assertRaises(ValueError):
            self.verify()
        self.save_bundle(reviewed={"video": pin(video)},
                         report={**self.report, "videoSha256": pin(video)["sha256"]})
        with self.assertRaisesRegex(ValueError, "Invalid pinned size"):
            self.verify()
        video.write_bytes(original)
        self.save_bundle()
        self.assertEqual(self.verify()["caseIds"], ["L6-047"])

    def test_duplicate_malformed_and_nonfinite_json_in_all_inputs(self):
        for attr in ("raw_receipt", "raw_report", "raw_kit"):
            for raw in (b'{"x":1,"x":2}', b'{"x":NaN}', b'{"x":'):
                self.save_bundle(**{attr: raw})
                with self.subTest(attr=attr, raw=raw), self.assertRaises(ValueError):
                    self.verify()
        for raw in (b'{"x":1,"x":2}', b'{"x":Infinity}', b'{"x":'):
            self.save_preflight(raw=raw)
            self.save_bundle()
            with self.assertRaises(ValueError):
                self.verify()

    def test_original_kit_and_asset_digest_exact(self):
        for changed in ({"namedBaseSource": "f" * 40}, {"revision": "f" * 40},
                        {"profile": "debug"}, {"sha256": {"server": "f" * 64}},
                        {"candidate": CANDIDATE}):
            self.save_bundle(kit={**self.kit, **changed})
            with self.assertRaises(ValueError):
                self.verify()
        self.save_bundle(report={**self.report, "videoSha256": "f" * 64})
        with self.assertRaisesRegex(ValueError, "video digest mismatch"):
            self.verify()
        self.save_bundle(report={**self.report, "sha256": {"server": "f" * 64}})
        with self.assertRaisesRegex(ValueError, "asset inventory mismatch"):
            self.verify()

    def test_manifest_is_only_named_base_case_and_reviewed_run(self):
        for changes in ({"kind": "dreaming-worktree-context-guarded-receipt"},
                        {"caseIds": ["L6-080"]}, {"caseIds": ["L6-047", "L6-080"]},
                        {"branch": "other"}, {"namedBaseSource": "f" * 40},
                        {"platform": "Windows"}, {"profile": "debug"}, {"browser": ""},
                        {"schema": True}, {"other": False}):
            with self.subTest(changes=changes):
                self.save_bundle(reviewed=changes)
                with self.assertRaises(ValueError):
                    self.verify()

    def test_cli_pass_and_failure_reports_only_bound_identities(self):
        args = ["named-base", str(self.receipt_path),
                "--manifest-sha256", self.receipt_sha, "--candidate", CANDIDATE,
                "--tree", self.tree, "--qa-tree", self.qa_tree,
                "--preflight-manifest", str(self.preflight_path),
                "--preflight-manifest-sha256", self.preflight_sha,
                "--product-root", str(self.product_root), "--qa-root", str(self.qa_root),
                "--packet", str(self.packet), "--server", str(self.paths["server"]),
                "--dist", str(self.dist), "--kit", str(self.kit_path)]
        out = io.StringIO()
        with mock.patch.object(sys, "argv", args), redirect_stdout(out):
            named.main()
        self.assertIn("1 separately reviewed guarded planned case ID.", out.getvalue())
        self.assertIn("not execution", out.getvalue())
        self.assertNotIn(str(self.root), out.getvalue())
        args[3] = "f" * 64
        error = io.StringIO()
        with mock.patch.object(sys, "argv", args), redirect_stderr(error):
            with self.assertRaises(SystemExit) as stopped:
                named.main()
        self.assertEqual(stopped.exception.code, 1)
        self.assertNotIn(str(self.root), error.getvalue())


if __name__ == "__main__":
    unittest.main()
