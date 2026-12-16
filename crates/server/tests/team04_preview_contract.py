"""Check the Team 04 aggregate fixture CLI through its process boundary.

Usage: python3 crates/server/tests/team04_preview_contract.py \
       target/debug/examples/team04_preview

Pass the reviewed, locally built example. This is not an OS sandbox, proof
of host permissions, a browser test, or a live provider evaluation.
"""

import argparse
from pathlib import Path
import subprocess
import tempfile
import unittest


ROWS = {
    "13": ("span=src/codec.rs:2", "changed_bytes=stale"),
    "14": ("hints=r#type,crate::api", "incomplete=refused"),
    "16": ("retained=fixture-span:omitted=1", "changed_spec=stale"),
    "17": ("published=codec-test", "withdrawn=retired"),
    "25": ("liveness=42:owner-confirmed", "expired=stale"),
    "45": ("advisory=source7:head3", "forgotten=retired"),
}
USAGE = b"usage: team04_preview [13|14|16|17|25|45|all]\n"
CANARY = b"shadow-directory-not-fixture-472cb302"


def expected(*lanes):
    return b"".join(
        ("\t".join(("TEAM04", lane, "offline-fixture", *ROWS[lane])) + "\n").encode("ascii")
        for lane in lanes
    )


class Contract(unittest.TestCase):
    executable: Path

    def invoke(self, args, stdin=b""):
        with tempfile.TemporaryDirectory(prefix="team04-preview-contract-") as tmp:
            cwd = Path(tmp)
            decoy = cwd / "src" / "codec.rs"
            decoy.parent.mkdir()
            decoy.write_bytes(CANARY)
            result = subprocess.run(
                [str(self.executable), *args],
                input=stdin,
                cwd=cwd,
                env={},
                capture_output=True,
                check=False,
                timeout=10,
            )
            self.assertEqual(
                {p.relative_to(cwd).as_posix() for p in cwd.rglob("*")},
                {"src", "src/codec.rs"},
            )
            self.assertTrue(decoy.is_file() and not decoy.is_symlink())
            self.assertEqual(decoy.read_bytes(), CANARY)
        return result

    def success(self, args, stdout, stdin=b""):
        result = self.invoke(args, stdin)
        self.assertEqual((result.returncode, result.stdout, result.stderr), (0, stdout, b""))

    def test_all_and_default_return_the_same_exact_fixture_rows(self):
        stdout = expected(*ROWS)
        self.success([], stdout)
        self.success(["all"], stdout)

    def test_each_lane_returns_its_observed_positive_and_refusal(self):
        for lane in ROWS:
            with self.subTest(lane=lane):
                self.success([lane], expected(lane))

    def test_piped_data_has_no_effect_on_fixture_output(self):
        self.success(["13"], expected("13"), stdin=CANARY)

    def test_unknown_and_extra_arguments_refuse_without_echoing(self):
        for invalid in ([CANARY.decode("ascii")], ["25", CANARY.decode("ascii")], [""]):
            with self.subTest(args=invalid):
                result = self.invoke(invalid)
                self.assertEqual(
                    (result.returncode, result.stdout, result.stderr), (2, b"", USAGE)
                )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path, help="compiled team04_preview example")
    args = parser.parse_args()
    Contract.executable = args.executable.resolve()
    if not Contract.executable.is_file():
        parser.error("compiled team04_preview example not found")
    unittest.main(argv=[__file__], verbosity=2)


if __name__ == "__main__":
    main()
