"""Pure synthetic guarded Details integrity tests: no app, browser, or media execution."""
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

import browser_kit_preflight as kit
import browser_receipt as common
import details_focus_receipt as original
import details_focus_guarded_receipt as guarded

CANDIDATE = "a" * 40
ASSETS = ("index.html", "boot.js", "app.css", "dreaming_web.js", "dreaming_web_bg.wasm")
CASE_ID = "details-settings-html-modal-ownership"


def pin(path):
    raw = path.read_bytes()
    return {"bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()}


def oid(kind, raw):
    return hashlib.sha1(kind.encode() + b" " + str(len(raw)).encode() + b"\0" + raw,
                        usedforsecurity=False).hexdigest()


def source_manifest(root, names):
    # Independently construct Git tree format from tiny known synthetic files.
    records = []
    tree = {}
    for name in names:
        path = root / name
        row = {"path": name, "mode": "100644", "blob": oid("blob", path.read_bytes()), **pin(path)}
        records.append(row)
        node = tree
        parts = name.split("/")
        for part in parts[:-1]:
            node = node.setdefault(part, {})
        node[parts[-1]] = row["blob"]

    def tree_hash(node):
        raw = b""
        for name, item in sorted(node.items(), key=lambda pair: pair[0] + (
                "/" if isinstance(pair[1], dict) else "")):
            if isinstance(item, dict):
                mode, obj = "40000", tree_hash(item)
            else:
                mode, obj = "100644", item
            raw += mode.encode() + b" " + name.encode() + b"\0" + bytes.fromhex(obj)
        return oid("tree", raw)

    return {"tree": tree_hash(tree), "files": records}


def exposed(role, modal=None):
    return dict(present=True, exposed=True, role=role, named=True, modal=modal)


class GuardedDetailsIntegrity(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="dreaming-guarded-details-integrity-")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.packet = self.root / "packet"
        self.dist = self.root / "dist"
        self.product_root = self.root / "product"
        self.qa_root = self.root / "qa"
        for directory in (self.packet, self.dist, self.product_root, self.qa_root / "ui/tests"):
            directory.mkdir(parents=True)
        self.paths = {
            "server": self.root / "server",
            "driver": self.qa_root / "ui/tests/details_focus_ownership.py",
            "helper": self.qa_root / "ui/tests/browser.py",
            "guardHelper": self.qa_root / "ui/tests/details_post_guard.py",
            "other": self.qa_root / "ui/tests/other.py",
            "productSource": self.product_root / "Cargo.toml",
            "video": self.packet / "journey.webm",
        }
        self.paths.update({name: self.dist / name for name in ASSETS})
        for name, path in self.paths.items():
            # Inert bytes only. Python-looking source would fail if imported.
            data = ('raise AssertionError("never import synthetic ' + name + '")\n'
                    if name in ("driver", "helper", "guardHelper", "other")
                    else "synthetic artifact only: " + name).encode()
            path.write_bytes(data)
        self.paths["server"].chmod(0o700)
        self.product = source_manifest(self.product_root, ("Cargo.toml",))
        self.qa = source_manifest(self.qa_root, (
            "ui/tests/details_focus_ownership.py", "ui/tests/browser.py",
            "ui/tests/details_post_guard.py", "ui/tests/other.py"))
        self.tree = self.product["tree"]
        self.qa_tree = self.qa["tree"]
        self.preflight_path = self.root / "reviewed-kit.json"
        self.receipt_path = self.root / "reviewed-receipt.json"
        self.report_path = self.packet / "cases.json"
        self.kit_data = dict(schema=1, kind="dreaming-browser-kit-preflight", profile="release",
                             product=self.product, qa=self.qa, driver=guarded.DRIVER_PATH,
                             server=pin(self.paths["server"]), fixture=None,
                             assets={name: pin(self.paths[name]) for name in ASSETS})
        self.repin_kit(self.kit_data)
        self.reviewed = dict(schema=1, kind=guarded.KIND, candidate=CANDIDATE, tree=self.tree,
                             qaTree=self.qa_tree, preflightManifestSha256=self.kit_sha,
                             profile="release", platform="Linux-synthetic", browser="Synthetic",
                             caseIds=[CASE_ID],
                             **{name: pin(self.paths[name]) for name in
                                ("server", "driver", "helper", "guardHelper", "video")},
                             assets={name: pin(self.paths[name]) for name in ASSETS})
        self.report = dict(candidate=CANDIDATE, profile="release", platform="Linux-synthetic",
                           server=self.reviewed["server"]["sha256"],
                           driver=self.reviewed["driver"]["sha256"],
                           assets={name: self.reviewed["assets"][name]["sha256"] for name in ASSETS},
                           mode=original.MODE, observations=dict(
                               docked=exposed("complementary"),
                               settingsDocked=dict(settings=exposed("dialog", True),
                                                   details=dict(present=False, exposed=False)),
                               settingsOverlay=dict(settings=exposed("dialog", True),
                                                    details=dict(present=True, exposed=False,
                                                                 role=None, named=False, modal=None)),
                               exposedAfterSettings=exposed("dialog", True),
                               redocked=exposed("complementary", False)),
                           stage="complete", complete=True, browser="Synthetic", pageErrors=[],
                           case=dict(id=CASE_ID, expected=original.EXPECTED, startSeconds=1.25,
                                     endSeconds=4.75, actual=dict(
                                         settingsKeptFocus=True, settingsStayedExposed=True,
                                         detailsUnderlyingAXUnexposed=True, detailsReturnedFocus=True,
                                         redockedFocusRetained=True, unchangedPanel=True, posts=0,
                                         preferencesUnchanged=True), verdict="PASS"),
                           video=dict(file="journey.webm", sha256=self.reviewed["video"]["sha256"],
                                      size=self.reviewed["video"]["bytes"], timebase=original.TIMEBASE))
        self.repin_report(self.report)
        # No production CLI flexibility. Override new module pins only in
        # this pure synthetic test process; default pins tested separately.
        self.pin_names = {"APPROVED_DRIVER": "driver",
                          "APPROVED_BROWSER_HELPER": "helper",
                          "APPROVED_GUARD_HELPER": "guardHelper"}
        self.real_pins = {name: getattr(guarded, name).copy() for name in self.pin_names}
        overrides = mock.patch.multiple(guarded, **{
            name: pin(self.paths[artifact]) for name, artifact in self.pin_names.items()})
        overrides.start()
        self.addCleanup(overrides.stop)

    def repin_kit(self, data):
        self.preflight_path.write_text(json.dumps(data), encoding="utf-8")
        self.kit_sha = pin(self.preflight_path)["sha256"]

    def bind_current_kit(self):
        self.reviewed["preflightManifestSha256"] = self.kit_sha
        self.repin_receipt(self.reviewed)

    def repin_receipt(self, data):
        self.receipt_path.write_text(json.dumps(data), encoding="utf-8")
        self.receipt_sha = pin(self.receipt_path)["sha256"]

    def repin_report(self, data, *, raw=None):
        self.report_path.write_bytes(json.dumps(data).encode() if raw is None else raw)
        self.reviewed["report"] = pin(self.report_path)
        self.repin_receipt(self.reviewed)

    def verify(self, **changes):
        args = dict(reviewed_manifest=self.receipt_path, manifest_sha256=self.receipt_sha,
                    candidate=CANDIDATE, tree=self.tree, qa_tree=self.qa_tree,
                    preflight_manifest=self.preflight_path,
                    preflight_manifest_sha256=self.kit_sha,
                    product_root=self.product_root, qa_root=self.qa_root,
                    packet=self.packet, server=self.paths["server"], dist=self.dist)
        return guarded.verify(**{**args, **changes})

    def test_positive_synthetic_complete_kit_and_receipt(self):
        self.assertEqual(self.verify(), {"candidate": CANDIDATE, "tree": self.tree,
                                        "qaTree": self.qa_tree, "caseIds": [CASE_ID]})

    def test_fixed_driver_and_both_helpers_are_not_caller_selected(self):
        self.assertEqual(self.real_pins, {
            "APPROVED_DRIVER": {"bytes": 11725, "sha256":
                "e60944c841b3239b4423c92b53105ff6d4acf3f17acc135279cf0283dc53c63a"},
            "APPROVED_BROWSER_HELPER": {"bytes": 63114, "sha256":
                "7295a7bf7c7c6520dc2c81a9a231ae801119aaf9ba8beda4be4201cfb9279ada"},
            "APPROVED_GUARD_HELPER": {"bytes": 684, "sha256":
                "2be6c0538205c2151fc06314e059fa443ca15a19f100fc985b4a025a0a51af60"},
        })
        # Each independent fixed default pin rejects its synthetic stand-in.
        for attr, real in self.real_pins.items():
            with self.subTest(pin=attr), mock.patch.object(guarded, attr, real):
                with self.assertRaisesRegex(ValueError, "exact approved"):
                    self.verify()
        for name in ("driver", "helper", "guardHelper"):
            with self.subTest(pin=name):
                changed = deepcopy(self.reviewed)
                changed[name]["sha256"] = "f" * 64
                self.repin_receipt(changed)
                with self.assertRaisesRegex(ValueError, "exact approved"):
                    self.verify()

    def test_original_and_guarded_contracts_stay_disjoint(self):
        self.assertEqual(original.APPROVED_DRIVER, {"bytes": 11312, "sha256":
            "2a42b19047c26f373fd0cef6e6fc0dbdade803bacd286a5bd5a8130625d1d375"})
        with self.assertRaises(ValueError):
            original.manifest(self.reviewed, CANDIDATE, self.tree)
        old_shape = {key: self.reviewed[key] for key in original.MANIFEST_FIELDS.split()}
        old_shape["kind"] = original.KIND
        old_shape["driver"] = self.real_pins["APPROVED_DRIVER"]
        with self.assertRaisesRegex(ValueError, "exact approved Details source"):
            original.manifest(old_shape, CANDIDATE, self.tree)
        old_shape["driver"] = original.APPROVED_DRIVER
        original.manifest(old_shape, CANDIDATE, self.tree)
        with self.assertRaises(ValueError):
            guarded.manifest(old_shape, CANDIDATE, self.tree, self.qa_tree, self.kit_sha)
        changed = {**self.reviewed, "driver": original.APPROVED_DRIVER}
        self.repin_receipt(changed)
        with self.assertRaisesRegex(ValueError, "exact approved guarded Details"):
            self.verify()

    def test_manifest_digests_and_independent_trees(self):
        receipt = self.receipt_path.read_bytes()
        self.receipt_path.write_bytes(receipt + b"\n")
        with self.assertRaisesRegex(ValueError, "Receipt manifest differs"):
            self.verify()
        self.receipt_path.write_bytes(receipt)
        kit_raw = self.preflight_path.read_bytes()
        self.preflight_path.write_bytes(kit_raw + b"\n")
        with self.assertRaisesRegex(ValueError, "Manifest differs"):
            self.verify()
        self.preflight_path.write_bytes(kit_raw)
        for key in ("candidate", "tree", "qa_tree"):
            with self.subTest(identity=key):
                with self.assertRaisesRegex(ValueError, "independently expected source"):
                    self.verify(**{key: "f" * 40})
        with self.assertRaisesRegex(ValueError, "bind the independently reviewed"):
            self.verify(preflight_manifest_sha256="f" * 64)

    def test_preflight_driver_and_no_fixture_even_if_rebound(self):
        changed = {**self.kit_data, "driver": "ui/tests/other.py"}
        self.repin_kit(changed)
        self.bind_current_kit()
        with self.assertRaisesRegex(ValueError, "exact guarded Details journey"):
            self.verify()
        changed = {**self.kit_data, "fixture": self.kit_data["server"]}
        self.repin_kit(changed)
        self.bind_current_kit()
        with self.assertRaisesRegex(ValueError, "Fixture presence mismatch"):
            self.verify()

    def test_preflight_checks_complete_source_inventories(self):
        for root in (self.product_root, self.qa_root):
            with self.subTest(root=root.name):
                extra = root / "unexpected.py"
                extra.write_text("unexpected source")
                with self.assertRaises(ValueError):
                    self.verify()
                extra.unlink()
        path = self.paths["guardHelper"]
        raw = path.read_bytes()
        path.unlink()
        with self.assertRaises(ValueError):
            self.verify()
        path.write_bytes(raw)
        self.assertEqual(self.verify()["qaTree"], self.qa_tree)

    def test_preflight_and_receipt_check_actual_bytes(self):
        for name in ("productSource", "other", "driver", "helper", "guardHelper",
                     "server", "video", *ASSETS):
            with self.subTest(artifact=name):
                path = self.paths[name]
                raw = path.read_bytes()
                path.write_bytes(bytes([raw[0] ^ 1]) + raw[1:])
                with self.assertRaises(ValueError):
                    self.verify()
                path.write_bytes(raw)
        self.assertEqual(self.verify()["caseIds"], [CASE_ID])

    def test_receipt_cross_binds_actual_server_assets_after_preflight(self):
        for name in ("server", *ASSETS):
            with self.subTest(artifact=name):
                changed = deepcopy(self.reviewed)
                if name == "server":
                    changed["server"]["sha256"] = "f" * 64
                else:
                    changed["assets"][name]["sha256"] = "f" * 64
                # Internally consistent fake report and receipt, real kit unchanged.
                report = deepcopy(self.report)
                if name == "server":
                    report["server"] = changed["server"]["sha256"]
                else:
                    report["assets"][name] = changed["assets"][name]["sha256"]
                self.report_path.write_text(json.dumps(report), encoding="utf-8")
                changed["report"] = pin(self.report_path)
                self.repin_receipt(changed)
                with self.assertRaisesRegex(ValueError, "Digest mismatch"):
                    self.verify()
        self.repin_report(self.report)

    def test_no_symlink_hardlink_or_traversal_in_fixed_inputs(self):
        for name in ("guardHelper", "helper"):
            with self.subTest(artifact=name):
                path = self.paths[name]
                raw = path.read_bytes()
                outside = self.root / ("copy-" + name)
                outside.write_bytes(raw)
                path.unlink()
                path.symlink_to(outside)
                with self.assertRaises(ValueError):
                    self.verify()
                path.unlink()
                os.link(outside, path)
                with self.assertRaises(ValueError):
                    self.verify()
                path.unlink()
                path.write_bytes(raw)
        alias = self.root / "qa-alias"
        alias.symlink_to(self.qa_root, target_is_directory=True)
        with self.assertRaises(ValueError):
            self.verify(qa_root=alias)
        with self.assertRaises(ValueError):
            self.verify(qa_root=self.root / "qa/../qa")
        self.assertEqual(self.verify()["qaTree"], self.qa_tree)

    def test_report_semantics_and_video_unchanged(self):
        for key, value in (("complete", False), ("stage", "setup"), ("pageErrors", ["SyntheticError"]),
                           ("driver", "f" * 64), ("candidate", "f" * 40), ("profile", "debug")):
            with self.subTest(field=key):
                self.repin_report({**self.report, key: value})
                with self.assertRaises(ValueError):
                    self.verify()
        for actual_change in ({"posts": 1}, {"posts": False}, {"settingsKeptFocus": False},
                              {"preferencesUnchanged": False}, {"blockedPostAttempts": 0}):
            with self.subTest(actual=actual_change):
                changed = deepcopy(self.report)
                changed["case"]["actual"].update(actual_change)
                self.repin_report(changed)
                with self.assertRaises(ValueError):
                    self.verify()
        changed = deepcopy(self.report)
        changed["observations"]["settingsOverlay"]["details"]["exposed"] = True
        self.repin_report(changed)
        with self.assertRaises(ValueError):
            self.verify()
        changed = deepcopy(self.report)
        changed["case"]["endSeconds"] = changed["case"]["startSeconds"]
        self.repin_report(changed)
        with self.assertRaises(ValueError):
            self.verify()
        changed = deepcopy(self.report)
        changed["video"]["size"] = 0
        self.repin_report(changed)
        with self.assertRaises(ValueError):
            self.verify()
        self.repin_report(self.report)
        self.paths["video"].write_bytes(b"")
        with self.assertRaises(ValueError):
            self.verify()

    def test_exact_manifest_and_duplicate_json(self):
        for fields in ({"schema": True}, {"kind": original.KIND}, {"profile": "debug"},
                       {"platform": "Windows-synthetic"}, {"caseIds": []}, {"extra": 1}):
            with self.subTest(fields=fields):
                self.repin_receipt({**self.reviewed, **fields})
                with self.assertRaises(ValueError):
                    self.verify()
        missing = deepcopy(self.reviewed)
        missing.pop("guardHelper")
        self.repin_receipt(missing)
        with self.assertRaises(ValueError):
            self.verify()
        self.repin_receipt(self.reviewed)
        raw = self.receipt_path.read_bytes().replace(b'"schema": 1', b'"schema": 1, "schema": 1')
        self.receipt_path.write_bytes(raw)
        self.receipt_sha = pin(self.receipt_path)["sha256"]
        with self.assertRaisesRegex(ValueError, "Repeated JSON key"):
            self.verify()
        self.repin_receipt(self.reviewed)
        raw = json.dumps(self.report).encode().replace(b'"complete": true',
                                                       b'"complete": false, "complete": true')
        self.repin_report(self.report, raw=raw)
        with self.assertRaisesRegex(ValueError, "Repeated JSON key"):
            self.verify()

    def test_cli_default_pins_reject_synthetic_sources(self):
        result = subprocess.run(
            [sys.executable, "-B", str(Path(guarded.__file__).resolve()), str(self.receipt_path),
             "--manifest-sha256", self.receipt_sha, "--candidate", CANDIDATE,
             "--tree", self.tree, "--qa-tree", self.qa_tree,
             "--preflight-manifest", str(self.preflight_path),
             "--preflight-manifest-sha256", self.kit_sha,
             "--product-root", str(self.product_root), "--qa-root", str(self.qa_root),
             "--packet", str(self.packet), "--server", str(self.paths["server"]),
             "--dist", str(self.dist)], capture_output=True, text=True)
        self.assertEqual(result.returncode, 1)
        self.assertIn("Integrity rejected", result.stderr)
        self.assertNotIn(str(self.root), result.stderr)
        self.assertNotIn("never import synthetic", result.stderr)


if __name__ == "__main__":
    unittest.main()
