"""Synthetic local byte/tree fixtures; no browser, Git, build or driver execution."""
from contextlib import redirect_stderr, redirect_stdout
import copy
import hashlib
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

import browser_kit_preflight as kit


PRODUCT_TREE = "c19b6418838c20538ef0578ea5f558705d299b97"
QA_TREE = "93eb8769f92e20f431cff3919c52aa8200ae76fb"
PRODUCT = {
    "Cargo.toml": ("100644", b'[package]\nname = "fixture"\n'),
    "src/lib.rs": ("100644", b"pub fn fixture() {}\n"),
    # Git sorts src.txt before the src/ directory (not plain name order).
    "src.txt": ("100644", b"prefix sorting witness\n"),
    "scripts/run.sh": ("100755", b"#!/bin/sh\nexit 0\n"),
    "empty.txt": ("100644", b""),
}
QA = {
    **PRODUCT,
    "ui/tests/driver.py": ("100644", b'raise RuntimeError("do not import driver")\n'),
    "ui/tests/browser.py": ("100644", b'raise RuntimeError("do not import helper")\n'),
    "ui/tests/ordinary_video.py": ("100644", b'raise RuntimeError("do not import transitive helper")\n'),
}
ASSET_NAMES = ("index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def artifact_pin(data):
    return {"bytes": len(data), "sha256": sha(data)}


def source_pins(files):
    # Manifest pins from synthetic fixture constants; tree IDs above were
    # independently computed from those constants, never by the verifier.
    return [{"path": path, "mode": mode, **artifact_pin(data),
             "blob": hashlib.sha1(b"blob %d\0" % len(data) + data,
                                  usedforsecurity=False).hexdigest()}
            for path, (mode, data) in reversed(list(files.items()))]


def write_file(path, data, executable=False):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    path.chmod(0o700 if executable else 0o600)


class KitPreflightTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="dreaming-browser-kit-synthetic-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.product = self.root / "product"
        self.qa = self.root / "qa"
        self.dist = self.root / "dist"
        for root, files in ((self.product, PRODUCT), (self.qa, QA)):
            for path, (mode, data) in files.items():
                write_file(root / path, data, mode == "100755")
        self.server = self.root / "artifacts" / "server"
        self.fixture = self.root / "artifacts" / "fixture"
        server_body = b"synthetic server bytes, never executed"
        fixture_body = b"synthetic fixture bytes, never executed"
        write_file(self.server, server_body, executable=True)
        write_file(self.fixture, fixture_body, executable=True)
        assets = {}
        for name in ASSET_NAMES:
            body = ("synthetic " + name).encode()
            write_file(self.dist / name, body)
            assets[name] = artifact_pin(body)
        self.manifest = self.root / "reviewed.json"
        self.data = {
            "schema": 1, "kind": "dreaming-browser-kit-preflight", "profile": "release",
            "product": {"tree": PRODUCT_TREE, "files": source_pins(PRODUCT)},
            "qa": {"tree": QA_TREE, "files": source_pins(QA)},
            "driver": "ui/tests/driver.py", "server": artifact_pin(server_body),
            "fixture": artifact_pin(fixture_body), "assets": assets,
        }
        self.save()

    def save(self, data=None, raw=None):
        if raw is None:
            raw = json.dumps(self.data if data is None else data, sort_keys=True).encode()
        write_file(self.manifest, raw)
        self.manifest_sha = sha(raw)

    def check(self, **overrides):
        args = {"manifest": self.manifest, "manifest_sha256": self.manifest_sha,
                "product_tree": PRODUCT_TREE, "qa_tree": QA_TREE,
                "product_root": self.product, "qa_root": self.qa, "server": self.server,
                "fixture": self.fixture, "dist": self.dist}
        args.update(overrides)
        return kit.verify(**args)

    def rejected(self, **kwargs):
        with self.assertRaises((OSError, ValueError)):
            self.check(**kwargs)

    def test_positive_two_exact_trees_and_fixture_optional(self):
        result = self.check()
        self.assertEqual(result, {
            "productTree": PRODUCT_TREE, "qaTree": QA_TREE, "driver": "ui/tests/driver.py",
            "productFiles": 5, "qaFiles": 8, "fixturePinned": True, "assets": 5,
        })
        self.data["fixture"] = None
        self.save()
        self.assertFalse(self.check(fixture=None)["fixturePinned"])
        self.rejected()  # unexpected fixture path
        # The actual synthetic Python sources raise on import. The check above
        # succeeds because none of those sources are imported or executed.
        self.assertFalse((self.qa / "ui/tests/__pycache__").exists())

    def test_wrong_trust_anchor_or_tree_and_missing_fixture(self):
        self.rejected(manifest_sha256="0" * 64)
        self.rejected(product_tree="0" * 40)
        self.rejected(qa_tree="1" * 40)
        self.rejected(fixture=None)
        data = copy.deepcopy(self.data)
        data["product"]["files"].pop()
        self.save(data)  # even if digest is independently supplied, tree is incomplete
        self.rejected()
        self.save()
        self.assertEqual(self.check()["productTree"], PRODUCT_TREE)

    def test_duplicate_json_and_malformed_inventory_rejected(self):
        raw = json.dumps(self.data).replace('"schema": 1', '"schema": 1, "schema": 1').encode()
        self.save(raw=raw)
        self.rejected()
        # The decoder must also reject duplicate keys inside a nested pin.
        raw = json.dumps(self.data).replace('"sha256": ', '"sha256": "x", "sha256": ', 1).encode()
        self.save(raw=raw)
        self.rejected()
        for invalid in (
            {**self.data["product"]["files"][0], "path": "../outside"},
            {**self.data["product"]["files"][0], "path": "/outside"},
            {**self.data["product"]["files"][0], "path": ".git/config"},
            self.data["product"]["files"][0],  # same path repeated
            {**self.data["product"]["files"][0], "path": "SRC/lib.rs"},  # case-fold collision
            {**self.data["product"]["files"][0], "path": "SRC/other.rs"},  # directory case collision
            {**self.data["product"]["files"][0], "path": "src"},  # file / dir collision
            {**self.data["product"]["files"][0], "path": "/".join(["deep"] * 33)},
            {**self.data["product"]["files"][0], "bytes": kit.SOURCE_FILE_LIMIT + 1},
            {**self.data["product"]["files"][0], "mode": "120000"},
        ):
            with self.subTest(invalid=invalid["path"]):
                data = copy.deepcopy(self.data)
                data["product"]["files"].append(invalid)
                self.save(data)
                self.rejected()
        self.save()
        self.assertEqual(self.check()["qaTree"], QA_TREE)

    def test_modified_same_size_source_and_restore(self):
        path = self.product / "src/lib.rs"
        original = path.read_bytes()
        path.write_bytes(original.replace(b"fixture", b"changed"))
        self.assertEqual(path.stat().st_size, len(original))
        self.rejected()
        path.write_bytes(original)
        self.assertEqual(self.check()["productTree"], PRODUCT_TREE)

    def test_extra_and_missing_files_and_empty_dirs(self):
        target = self.qa / "ui/tests/untracked_helper.py"
        write_file(target, b"raise RuntimeError('untrusted import')\n")
        self.rejected()
        target.unlink()
        extra = self.qa / "unexpected-empty"
        extra.mkdir()
        self.rejected()
        extra.rmdir()
        hidden = self.product / ".git"
        hidden.mkdir()
        self.rejected()
        hidden.rmdir()
        helper = self.qa / kit.HELPER
        helper.unlink()
        self.rejected()
        write_file(helper, QA[kit.HELPER][1])
        self.assertEqual(self.check()["qaTree"], QA_TREE)

    def test_git_mode_drift_then_restore(self):
        path = self.product / "scripts/run.sh"
        path.chmod(0o600)
        self.rejected()
        path.chmod(0o700)
        self.assertEqual(self.check()["productTree"], PRODUCT_TREE)

    def test_source_file_symlinks_and_hardlinks(self):
        path = self.product / "src/lib.rs"
        other = self.root / "same-bytes"
        write_file(other, PRODUCT["src/lib.rs"][1])
        path.unlink()
        path.symlink_to(other)
        self.rejected()
        path.unlink()
        os.link(other, path)
        self.rejected()
        path.unlink()
        write_file(path, PRODUCT["src/lib.rs"][1])
        self.assertEqual(self.check()["productTree"], PRODUCT_TREE)

    def test_source_directory_and_root_symlinks_rejected(self):
        path = self.product / "src"
        elsewhere = self.root / "elsewhere"
        path.rename(elsewhere)
        path.symlink_to(elsewhere, target_is_directory=True)
        self.rejected()
        path.unlink()
        elsewhere.rename(path)
        alias = self.root / "product-alias"
        alias.symlink_to(self.product, target_is_directory=True)
        self.rejected(product_root=alias)
        self.assertEqual(self.check()["productTree"], PRODUCT_TREE)

    def test_driver_path_must_belong_to_qa_and_not_be_helper(self):
        for driver in ("ui/tests/absent.py", "ui/tests/browser.py", "../driver.py"):
            data = {**self.data, "driver": driver}
            self.save(data)
            self.rejected()
        # A transitive tracked helper is checked even though it is not named
        # in the driver pin; no need to import the driver to detect drift.
        self.save()
        transitive = self.qa / "ui/tests/ordinary_video.py"
        old = transitive.read_bytes()
        transitive.write_bytes(old.replace(b"import", b"IMPORT"))
        self.rejected()
        transitive.write_bytes(old)
        self.assertEqual(self.check()["qaTree"], QA_TREE)

    def test_dist_is_exact_and_hash_checked(self):
        extra = self.dist / "extra"
        write_file(extra, b"extra")
        self.rejected()
        extra.unlink()
        file = self.dist / "app.css"
        old = file.read_bytes()
        file.unlink()
        self.rejected()
        write_file(file, old.replace(b"synthetic", b"SYNTHETIC"))
        self.rejected()
        file.unlink()
        outside = self.root / "asset-copy"
        write_file(outside, old)
        file.symlink_to(outside)
        self.rejected()
        file.unlink()
        write_file(file, old)
        self.assertEqual(self.check()["assets"], 5)

    def test_binary_byte_and_mode_and_path_links(self):
        original = self.server.read_bytes()
        self.server.write_bytes(original.replace(b"server", b"SERVER"))
        self.rejected()
        write_file(self.server, original, executable=True)
        self.fixture.chmod(0o600)
        self.rejected()
        self.fixture.chmod(0o700)
        alias = self.root / "artifact-alias"
        alias.symlink_to(self.server.parent, target_is_directory=True)
        self.rejected(server=alias / "server")
        link = self.root / "linked-server"
        os.link(self.server, link)
        self.rejected()
        link.unlink()
        self.assertEqual(self.check()["assets"], 5)

    def test_manifest_link_and_unsafe_explicit_paths(self):
        alias = self.root / "manifest-alias"
        alias.symlink_to(self.manifest)
        self.rejected(manifest=alias)
        self.rejected(product_root=self.product / ".." / "product")
        self.rejected(dist=Path("relative-dist"))
        self.assertEqual(self.check()["productTree"], PRODUCT_TREE)

    def test_same_tree_can_be_product_and_qa_when_independently_bound(self):
        data = copy.deepcopy(self.data)
        data["product"] = copy.deepcopy(data["qa"])
        self.save(data)
        result = self.check(product_root=self.qa, product_tree=QA_TREE)
        self.assertEqual(result["productTree"], QA_TREE)
        self.assertEqual(result["productFiles"], result["qaFiles"])

    def test_changed_during_hashing_is_rejected_even_after_reading_old_bytes(self):
        old = self.server.read_bytes()
        timestamp = self.server.stat()
        original_read = os.read
        calls = []

        def read_then_modify(fd, size):
            chunk = original_read(fd, size)
            if chunk and not calls:
                calls.append(True)
                self.server.write_bytes(old.replace(b"server", b"SERVER"))
                # Force a different timestamp even on a coarse filesystem.
                os.utime(self.server, ns=(timestamp.st_atime_ns,
                                         timestamp.st_mtime_ns + 2_000_000_000))
            return chunk

        expected = kit.pin(self.data["server"], kit.BINARY_LIMIT)
        with mock.patch.object(kit.os, "read", side_effect=read_then_modify):
            with self.assertRaisesRegex(ValueError, "changed while checking"):
                kit.local_file(self.server, kit.BINARY_LIMIT, expected=expected, executable=True)
        self.assertEqual(calls, [True])
        write_file(self.server, old, executable=True)
        self.assertEqual(self.check()["assets"], 5)

    def test_cli_never_prints_private_path_on_failure(self):
        argv = ["browser_kit_preflight.py", str(self.manifest), "--manifest-sha256", "0" * 64,
                "--product-tree", PRODUCT_TREE, "--qa-tree", QA_TREE,
                "--product-root", str(self.product), "--qa-root", str(self.qa),
                "--server", str(self.server), "--fixture", str(self.fixture), "--dist", str(self.dist)]
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(sys, "argv", argv), redirect_stdout(out), redirect_stderr(err):
            with self.assertRaises(SystemExit) as failure:
                kit.main()
        self.assertEqual(failure.exception.code, 1)
        self.assertEqual(out.getvalue(), "")
        self.assertNotIn(str(self.root), err.getvalue())
        argv[argv.index("--manifest-sha256") + 1] = self.manifest_sha
        out = io.StringIO()
        with mock.patch.object(sys, "argv", argv), redirect_stdout(out):
            kit.main()
        self.assertIn(PRODUCT_TREE, out.getvalue())
        self.assertNotIn(str(self.root), out.getvalue())


if __name__ == "__main__":
    unittest.main()
