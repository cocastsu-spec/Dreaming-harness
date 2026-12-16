"""Process contract for a local, compiled Team 04 example.

Usage: python3 crates/server/tests/context_preview_contract.py \
       target/debug/examples/context_preview

Run only the reviewed, locally built example. These tests exercise the
stdin/stdout boundary, not the desktop, a provider, or an OS sandbox.
"""

import argparse
import json
import subprocess
import tempfile
import unittest
from pathlib import Path


VISIBLE = "src/giải_mã.rs"
BODY = "pub fn giải_mã() { /* ví dụ */ }"
DENIED = "src/blocked.rs"
DENIED_CANARY = "FIXTURE-DENIED-59d15b11"
DISK_CANARY = "FIXTURE-DISK-9427884d"
MALFORMED_CANARY = "FIXTURE-BAD-305b7bed"
MAX_INPUT = 1024 * 1024


def json_bytes(value):
    return json.dumps(value, ensure_ascii=False).encode("utf-8")


def request():
    scope = {
        "workspace": "preview-fixture",
        "grant_epoch": 7,
        "revision": 41,
        "paths": [VISIBLE],
    }
    return {
        "schema_version": 1,
        "expected": {**scope, "paths": scope["paths"][:]},
        "live": scope,
        "sources": [{"path": VISIBLE, "text": "// snapshot\n" + BODY + "\n"}],
        "query": "giải_mã",
        "hit_limit": 4,
        "byte_limit": 512,
    }


class Contract(unittest.TestCase):
    executable: Path

    def invoke(self, payload, code):
        old_cwd = Path.cwd()
        with tempfile.TemporaryDirectory(prefix="context-preview-contract-") as tmp:
            cwd = Path(tmp)
            disk_file = cwd / VISIBLE
            disk_file.parent.mkdir()
            disk_file.write_text(
                "pub fn giải_mã() { /* " + DISK_CANARY + " */ }", encoding="utf-8"
            )
            disk_before = disk_file.read_bytes()
            result = subprocess.run(
                [str(self.executable)],
                cwd=cwd,
                env={},
                input=payload,
                capture_output=True,
                timeout=10,
                check=False,
            )
            self.assertEqual(
                {p.relative_to(cwd).as_posix() for p in cwd.rglob("*")},
                {"src", VISIBLE},
            )
            self.assertTrue(disk_file.is_file() and not disk_file.is_symlink())
            self.assertEqual(disk_file.read_bytes(), disk_before)
        self.assertEqual(Path.cwd(), old_cwd)
        self.assertEqual(result.returncode, code)
        self.assertEqual(result.stderr, b"")
        for canary in (DENIED_CANARY, DISK_CANARY, MALFORMED_CANARY, DENIED):
            self.assertFalse(
                canary.encode() in result.stdout, "Output echoed a canary or denied path"
            )
        return json.loads(result.stdout)

    def refused(self, data, stage, reason):
        payload = data if isinstance(data, bytes) else json_bytes(data)
        self.assertEqual(
            self.invoke(payload, 2),
            {"schema_version": 1, "status": "refused", "stage": stage, "reason": reason},
        )

    def test_only_explicit_source_and_local_evidence(self):
        result = self.invoke(json_bytes(request()), 0)
        self.assertEqual(set(result), {"schema_version", "status", "pack", "evidence"})
        self.assertEqual((result["schema_version"], result["status"]), (1, "ok"))
        self.assertEqual(
            result["pack"],
            {
                "version": 1,
                "revision": 41,
                "entries": [
                    {
                        "path": VISIBLE,
                        "first_line": 2,
                        "last_line": 2,
                        "reason": "symbol",
                        "body": BODY,
                    }
                ],
                "omitted_for_budget": 0,
            },
        )
        evidence = result["evidence"]
        self.assertEqual(
            set(evidence),
            {"source", "cache", "elapsed_ns", "result_count", "result_bytes", "provider_usage"},
        )
        self.assertEqual(evidence["source"], "local_retrieval")
        self.assertEqual(evidence["cache"], "bypassed")
        self.assertIsNone(evidence["provider_usage"])
        self.assertEqual(evidence["result_count"], 1)
        self.assertEqual(evidence["result_bytes"], len(VISIBLE.encode()) + len(BODY.encode()))
        self.assertIs(type(evidence["elapsed_ns"]), int)
        self.assertGreaterEqual(evidence["elapsed_ns"], 0)

    def test_missing_source_is_not_read_from_cwd(self):
        body = request()
        body["sources"] = []
        result = self.invoke(json_bytes(body), 0)
        self.assertEqual(result["pack"]["entries"], [])
        self.assertEqual(result["pack"]["omitted_for_budget"], 0)

    def test_budget_keeps_excerpt_whole(self):
        body = request()
        body["byte_limit"] = len(VISIBLE.encode()) + len(BODY.encode()) - 1
        result = self.invoke(json_bytes(body), 0)
        self.assertEqual(result["pack"]["entries"], [])
        self.assertEqual(result["pack"]["omitted_for_budget"], 1)
        self.assertEqual(result["evidence"]["result_count"], 0)
        self.assertEqual(result["evidence"]["result_bytes"], 0)

    def test_denied_source_refuses_entire_snapshot_without_echo(self):
        body = request()
        body["sources"].append(
            {"path": DENIED, "text": f"pub fn giải_mã() {{ /* {DENIED_CANARY} */ }}"}
        )
        self.refused(body, "snapshot", "invalid_source")

    def test_stale_revision_epoch_workspace_and_same_epoch_narrowing(self):
        for change in [
            {"revision": 42},
            {"grant_epoch": 8},
            {"workspace": "other-fixture"},
            {"paths": []},
        ]:
            with self.subTest(change=change):
                body = request()
                body["live"].update(change)
                self.refused(body, "grant", "stale_scope")

    def test_duplicate_path_and_duplicate_key(self):
        body = request()
        body["sources"].append({"path": VISIBLE, "text": MALFORMED_CANARY})
        self.refused(body, "snapshot", "duplicate_source")
        # Test serialized JSON, not a Python dict which collapses duplicate keys.
        data = json_bytes(request())
        self.refused(b'{"schema_version": 1,' + data[1:], "input", "malformed")

    def test_records_require_json_objects(self):
        # JSON member order is not significant. Only the sources collection and
        # path lists use arrays; no record supports a positional representation.
        body = request()
        reordered = json.dumps(body, ensure_ascii=False, sort_keys=True).encode("utf-8")
        self.assertEqual(self.invoke(reordered, 0)["pack"]["entries"][0]["body"], BODY)

        def positional(record, fields):
            return [record[field] for field in fields]

        request_fields = (
            "schema_version", "expected", "live", "sources", "query", "hit_limit", "byte_limit"
        )
        grant_fields = ("workspace", "grant_epoch", "revision", "paths")
        source_fields = ("path", "text")
        for location, invalid in [
            ("request", positional(body, request_fields)),
            ("expected", {**body, "expected": positional(body["expected"], grant_fields)}),
            ("live", {**body, "live": positional(body["live"], grant_fields)}),
            ("source", {**body, "sources": [positional(body["sources"][0], source_fields)]}),
        ]:
            with self.subTest(location=location):
                self.refused(invalid, "input", "malformed")

    def test_malformed_trailing_unknown_and_unsupported(self):
        for data in [
            b'{"schema_version":' + MALFORMED_CANARY.encode(),
            json_bytes(request()) + b" {}",
            json_bytes({**request(), "extra": MALFORMED_CANARY}),
        ]:
            with self.subTest():
                self.refused(data, "input", "malformed")
        self.refused({**request(), "schema_version": 2}, "input", "unsupported_version")

    def test_input_ceiling_applies_before_decode(self):
        # Valid JSON followed only by whitespace, just one byte over the input cap.
        data = json_bytes(request())
        self.refused(data + b" " * (MAX_INPUT + 1 - len(data)), "input", "limit_exceeded")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path, help="compiled context_preview example")
    args = parser.parse_args()
    Contract.executable = args.executable.resolve()
    if not Contract.executable.is_file():
        parser.error("compiled context_preview example not found")
    unittest.main(argv=[__file__], verbosity=2)


if __name__ == "__main__":
    main()
