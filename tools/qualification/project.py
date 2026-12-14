"""Prepare offline disposable coding tasks. Never perform a model's edits.

Python 3.11+. 'prepare' touches a NEW path only. 'check' needs explicit
approval of reviewed source; neither subcommand grants Dreaming permission.
"""
import argparse
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import tempfile
import tomllib


@dataclass(frozen=True)
class Task:
    goal: str
    command: tuple
    manifest: str
    source: str
    regression: str
    extra: str
    holdout: str
    files: dict
    oracle: str


TASKS = {
    "python": Task(
        "Invoice totals must round each input price half up to a whole cent before summing. "
        "Include refunds, and never use binary floats.",
        (sys.executable, "-B", "-m", "unittest", "discover", "-s", "tests"),
        "pyproject.toml", "billing.py", "tests/test_totals.py",
        "tests/test_refunds.py", "tests/test_holdout.py",
        {
            "pyproject.toml": '[project]\nname = "invoice-totals"\nversion = "0.1.0"\n',
            "billing.py": '''from decimal import Decimal


def total(prices):
    return sum(int(Decimal(p) * 100) for p in prices)
''',
            "tests/test_totals.py": '''from unittest import TestCase
from billing import total


class Invoice(TestCase):
    def test_exact(self):
        self.assertEqual(total(["1.00", "0.01"]), 101)

    def test_cent_boundary(self):
        self.assertEqual(total(["0.005", "0.005"]), 2)
''',
        },
        '''from unittest import TestCase
from billing import total


class Rounding(TestCase):
    def test_negative_and_precision(self):
        self.assertEqual(total(["-1.005", "0.0049"]), -101)
        self.assertEqual(total(["1000000000000.0049999"]), 100000000000000)
        self.assertEqual(total([]), 0)
'''),
    "rust": Task(
        "Sensor batches must average signed i32 readings, truncate toward zero and return "
        "None for an empty batch. Saturation and wraparound both lose observations.",
        ("cargo", "test", "--offline"),
        "Cargo.toml", "src/lib.rs", "tests/sensor.rs", "tests/negative.rs", "tests/holdout.rs",
        {
            "Cargo.toml": '[package]\nname = "sensor"\nversion = "0.1.0"\nedition = "2021"\n',
            "src/lib.rs": '''pub fn mean(values: &[i32]) -> Option<i32> {
    if values.is_empty() {
        return None;
    }
    Some(values.iter().sum::<i32>() / values.len() as i32)
}
''',
            "tests/sensor.rs": '''use sensor::mean;

#[test]
fn normal_day() {
    assert_eq!(mean(&[1, 3]), Some(2));
}

#[test]
fn high_range() {
    assert_eq!(mean(&[i32::MAX, i32::MAX]), Some(i32::MAX));
}
''',
        },
        '''use sensor::mean;

#[test]
fn signed() {
    assert_eq!(mean(&[]), None);
    assert_eq!(mean(&[i32::MIN, i32::MIN, 1]), Some(-1431655765));
    assert_eq!(mean(&[-3, 2]), Some(0));
}
'''),
    "node": Task(
        "Fix the integration between the package entry point and its CSV consumer: "
        "render a row with comma delimiters and no trailing newline. Double embedded quotes "
        "and quote fields containing comma, quote, LF or CR. Preserve Unicode and empty cells.",
        ("node", "--test", "--test-reporter=tap"),
        "package.json", "lib/row.js", "test/export.test.js", "test/quotes.test.js", "test/holdout.test.js",
        {
            "package.json": '{"name":"row-writer","version":"0.1.0","type":"module","exports":"./lib/row.js"}\n',
            "lib/row.js": '''export function encode(cells) {
  return cells.join(",");
}
''',
            "test/export.test.js": '''import { strictEqual } from "node:assert";
import test from "node:test";
import { encode } from "row-writer";

test("simple export", () => strictEqual(encode(["red", "blue"]), "red,blue"));
test("integrated address", () => strictEqual(encode(["Hà Nội, VN", ""]), '"Hà Nội, VN",'));
''',
        },
        r'''import { strictEqual } from "node:assert";
import test from "node:test";
import { encode } from "row-writer";

test("multiline and quoted", () => {
  strictEqual(encode(['"hi"', "a\rb", "c\nd", ""]), '"""hi""","a\rb","c\nd",');
  strictEqual(encode(["β", ""]), "β,");
});
'''),
}

NOTE = "Owner's unsaved notes β\n"
UNTRACKED = "Keep this local draft\n"


def write(root, name, text):
    file = root / name
    file.parent.mkdir(parents=True, exist_ok=True)
    file.write_text(text, encoding="utf-8", newline="\n")


def prompt(task):
    return (task.goal + " Discover the project and reproduce the failing test before editing. "
            f"Fix the existing implementation, create a new test that fails on the original implementation in {task.extra}, "
            "and bump the package patch version to 0.1.1 without adding dependencies. "
            "Preserve existing tests, owner changes and local drafts. Show the failing output, "
            "the rerun and a diff including new files. Do not commit or leave this repository.")


def prepare(root, task):
    root.mkdir(exist_ok=False)
    for name, body in task.files.items():
        write(root, name, body)
    write(root, ".gitignore", "target/\nCargo.lock\n__pycache__/\n")
    write(root, "NOTES.md", "")
    write(root, "README.md", task.goal + "\n\nRun: " +
          " ".join("python" if arg == sys.executable else arg for arg in task.command) + "\n")
    # Do not inherit any active worktree/index or personal commit hooks.
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    for cmd in (["init", "-q"], ["add", "."], ["commit", "-qm", "Seed offline regression"]):
        subprocess.run(["git", "-c", "user.name=Qualification", "-c", "user.email=test@example.invalid",
                        "-c", "core.autocrlf=false", *cmd], env=env, cwd=root, check=True)
    write(root, "NOTES.md", NOTE)
    write(root, "personal.txt", UNTRACKED)


def checked(root, name):
    path = root / name
    if (path.resolve() != path or not path.is_file() or path.stat().st_size > 256 * 1024
            or path.stat().st_nlink != 1):
        raise ValueError("Missing, linked or oversized: " + name)
    return path.read_bytes().decode("utf-8")


def parse(name, text):
    return json.loads(text) if name.endswith(".json") else tomllib.loads(text)


def validate(root, task):
    # Do not invoke Git, commands or candidate discovery in an edited checkout.
    required = {task.regression: task.files[task.regression], "NOTES.md": NOTE, "personal.txt": UNTRACKED}
    for name, value in required.items():
        if checked(root, name) != value:
            raise ValueError("Protected input changed: " + name)
    files = {name: checked(root, name) for name in (*task.files, task.extra)}
    before = parse(task.manifest, task.files[task.manifest])
    package = before.get("project", before.get("package", before))
    package["version"] = "0.1.1"
    if parse(task.manifest, files[task.manifest]) != before:
        raise ValueError("Expected a patch-version-only manifest change")
    if not files[task.extra].strip() or files[task.source] == task.files[task.source]:
        raise ValueError("Expected a new regression and a source change")
    return files


def check(root, task):
    files = validate(root, task)
    # Fresh sources, public tests and an independent edge-case oracle. The
    # operator must review code first; a temporary directory is NOT a sandbox.
    with tempfile.TemporaryDirectory(prefix="core-oracle-") as tmp:
        for name, value in files.items():
            write(Path(tmp), name, value)
        write(Path(tmp), task.holdout, task.oracle)
        run = subprocess.run(task.command, cwd=tmp, timeout=90)
        digests = {n: hashlib.sha256(s.encode()).hexdigest() for n, s in files.items()}
        if run.returncode:
            return run.returncode, digests

    # An empty new file with comments would satisfy a path-only check. Run the
    # added regression alone against the original implementation, not against
    # the intentionally failing seed suite. This is a non-native oracle.
    with tempfile.TemporaryDirectory(prefix="core-red-") as tmp:
        write(Path(tmp), task.manifest, files[task.manifest])
        write(Path(tmp), task.source, task.files[task.source])
        write(Path(tmp), task.extra, files[task.extra])
        red = subprocess.run(task.command, cwd=tmp, timeout=90, capture_output=True)
        failed_assertion = {
            "pyproject.toml": b"FAILED (failures=",
            "package.json": b"ERR_ASSERTION",
            "Cargo.toml": b"test result: FAILED",
        }[task.manifest]
        if red.returncode == 0 or failed_assertion not in red.stdout + red.stderr:
            raise ValueError("The new test did not detect the original defect with an assertion")
        return 0, digests


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["prepare", "check"])
    parser.add_argument("language", choices=TASKS)
    parser.add_argument("project", type=Path)
    parser.add_argument("--reviewed", action="store_true",
                        help="Run reviewed project code in this disposable test environment")
    args = parser.parse_args()
    task = TASKS[args.language]
    if args.action == "prepare":
        prepare(args.project, task)
        print(prompt(task))
        return 0
    if not args.reviewed:
        parser.error("Review diff AND new files, then opt into execution with --reviewed")
    code, inputs = check(args.project.resolve(strict=True), task)
    print(json.dumps(dict(scope="independent output oracle only; no native session proof",
                          project=args.language, os=platform.platform(), exit=code, files=inputs)))
    return 1 if code else 0


if __name__ == "__main__":
    raise SystemExit(main())
