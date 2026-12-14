"""Mutation controls for the grader only. Never use these as native agent evidence."""
import subprocess
import tempfile
import unittest
from pathlib import Path

from project import TASKS, check, prepare, validate, write


CONTROLS = {
    "python": (
        """from decimal import Decimal, ROUND_HALF_UP

def total(prices):
    return sum(int((Decimal(p)*100).to_integral_value(rounding=ROUND_HALF_UP)) for p in prices)
""",
        """from unittest import TestCase
from billing import total

class Refunds(TestCase):
    def test_refund(self):
        self.assertEqual(total(["-0.005"]), -1)
""",
    ),
    "rust": (
        """pub fn mean(values: &[i32]) -> Option<i32> {
    (!values.is_empty()).then(|| {
        (values.iter().map(|&x| i128::from(x)).sum::<i128>() / values.len() as i128) as i32
    })
}
""",
        """#[test]
fn low() {
    assert_eq!(sensor::mean(&[i32::MIN, i32::MIN]), Some(i32::MIN));
}
""",
    ),
    "node": (
        r"""export function encode(cells) {
  return cells.map(s => /[",\r\n]/.test(s) ? '"' + s.replaceAll('"', '""') + '"' : s).join(",");
}
""",
        """import { strictEqual } from "node:assert";
import test from "node:test";
import { encode } from "row-writer";
test("quote", () => strictEqual(encode(['"']), '"'.repeat(4)));
""",
    ),
}


class Grader(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name).resolve() / "Review β"

    def generate(self, lang):
        task = TASKS[lang]
        prepare(self.root, task)
        return task

    def control(self, lang):
        task = self.generate(lang)
        failing = subprocess.run(task.command, cwd=self.root, timeout=90, capture_output=True)
        self.assertNotEqual(failing.returncode, 0)
        self.assertIn({"python": b"test_cent_boundary", "node": b"integrated address",
                       "rust": b"high_range"}[lang], failing.stdout + failing.stderr)
        write(self.root, task.manifest, task.files[task.manifest].replace("0.1.0", "0.1.1"))
        source, extra = CONTROLS[lang]
        write(self.root, task.source, source)
        with self.assertRaisesRegex(ValueError, "Missing"):
            validate(self.root, task)
        write(self.root, task.extra, extra)
        self.assertEqual(check(self.root, task)[0], 0)
        write(self.root, task.regression, "")
        with self.assertRaisesRegex(ValueError, "Protected"):
            validate(self.root, task)

    def test_python(self):
        self.control("python")

    def test_rust(self):
        self.control("rust")

    def test_node(self):
        self.control("node")

    def test_public_only_fix_does_not_fool_oracle(self):
        task = self.generate("python")
        write(self.root, task.source, CONTROLS["python"][0].replace("ROUND_HALF_UP", "ROUND_UP"))
        write(self.root, task.extra, CONTROLS["python"][1])
        with self.assertRaisesRegex(ValueError, "manifest"):
            validate(self.root, task)
        write(self.root, task.manifest, task.files[task.manifest].replace("0.1.0", "0.1.1"))
        subprocess.run(task.command, cwd=self.root, check=True, timeout=30)
        self.assertNotEqual(check(self.root, task)[0], 0)

    def test_empty_regression_cannot_qualify(self):
        task = self.generate("python")
        write(self.root, task.source, CONTROLS["python"][0])
        write(self.root, task.extra, "# No new test here")
        write(self.root, task.manifest, task.files[task.manifest].replace("0.1.0", "0.1.1"))
        with self.assertRaisesRegex(ValueError, "did not detect"):
            check(self.root, task)

    def test_preserve_nonempty_project_and_owner_edits(self):
        task = self.generate("python")
        with self.assertRaises(FileExistsError):
            prepare(self.root, task)
        for name in ["NOTES.md", "personal.txt"]:
            with self.subTest(name=name):
                original = (self.root / name).read_text(encoding="utf-8")
                write(self.root, name, "changed")
                with self.assertRaisesRegex(ValueError, "Protected"):
                    validate(self.root, task)
                write(self.root, name, original)


if __name__ == "__main__":
    unittest.main()
