"""Real disposable Linux process/PSS accounting contract, not harness RAM."""
from contextlib import contextmanager
from pathlib import Path
import select
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import psutil

import latency_memory


# Touch private pages so the helper's real PSS cannot be confused with a
# rounding error or small change to the root's shared pages. No model/browser.
ALLOC_BYTES = 8 * 1024 * 1024
CHILD = """
import sys
data = bytearray(int(sys.argv[1]))
for offset in range(0, len(data), 4096):
    data[offset] = 1
print("ready", flush=True)
sys.stdin.read()
"""
ROOT = """
import subprocess, sys
children = []
try:
    for exe in sys.argv[3:]:
        child = subprocess.Popen([exe, "-B", "-c", sys.argv[1], sys.argv[2]],
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        children.append(child)
        assert child.stdout.readline().strip() == "ready"
    print(" ".join(str(child.pid) for child in children), flush=True)
    sys.stdin.readline()
    for child in children:
        child.stdin.close()
        child.wait(timeout=5)
        child.stdout.close()
    print("stopped", flush=True)
    sys.stdin.read()
finally:
    for child in children:
        if child.poll() is None:
            child.terminate()
            child.wait(timeout=5)
"""


def read_line(process):
    if not select.select([process.stdout], [], [], 10)[0]:
        raise RuntimeError("disposable process did not report readiness")
    return process.stdout.readline().strip()


def copy_executable(root, name):
    path = root / name
    shutil.copyfile(Path(sys.executable).resolve(), path)
    path.chmod(0o700)
    return path


@contextmanager
def disposable_tree(executable, helpers):
    # Only our copied Python executables; no credential-bearing environment,
    # network calls, provider, browser, or user process.
    env = {"PYTHONHOME": sys.base_prefix, "LANG": "C.UTF-8"}
    root = subprocess.Popen([str(executable), "-B", "-c", ROOT, CHILD, str(ALLOC_BYTES),
                             *map(str, helpers)], stdin=subprocess.PIPE,
                            stdout=subprocess.PIPE, text=True, env=env)
    try:
        children = [psutil.Process(int(pid)) for pid in read_line(root).split()]
        if len(children) != len(helpers):
            raise RuntimeError("wrong disposable process count")
        yield root, children
    finally:
        try:
            root.stdin.close()
        except BrokenPipeError:
            pass
        try:
            root.wait(timeout=10)
        except subprocess.TimeoutExpired:
            root.kill()
            root.wait(timeout=5)
        root.stdout.close()


@unittest.skipUnless(sys.platform.startswith("linux"), "Linux PSS accounting only")
class MemoryTreeContract(unittest.TestCase):
    def test_real_helpers_counted_once_and_unrelated_branch_excluded(self):
        with tempfile.TemporaryDirectory(prefix="dreaming-pss-contract-") as tmp:
            root = Path(tmp)
            server = copy_executable(root, "dreaming-server")
            browser = copy_executable(root, "chromium")
            helper = copy_executable(root, "worker-helper")
            decoy = copy_executable(root, "chrome-decoy")
            with disposable_tree(server, [helper]) as (s, sh), \
                 disposable_tree(browser, [browser, helper]) as (b, bh), \
                 disposable_tree(decoy, [helper]) as (d, dh):
                inspected = set()
                real_exe = psutil.Process.exe

                def audit_exe(process):
                    inspected.add(process.pid)
                    return real_exe(process)

                with patch.object(psutil.Process, "exe", audit_exe):
                    sampler = latency_memory.PssSampler(psutil.Process(), server, browser)
                    groups = sampler.capture_groups()
                    sample = sampler.point()
                # No executable inspection of the nested same-exe browser
                # or differently named children below either pinned root.
                self.assertTrue({child.pid for child in sh + bh}.isdisjoint(inspected))
                self.assertEqual(set(groups["server"]), {psutil.Process(s.pid), *sh})
                self.assertEqual(set(groups["chromium"]), {psutil.Process(b.pid), *bh})
                self.assertNotIn(psutil.Process(d.pid), groups["chromium"])
                self.assertNotIn(dh[0], groups["chromium"])
                self.assertEqual(sample["serverProcesses"], 2)
                self.assertEqual(sample["browserProcesses"], 3)
                self.assertEqual(sample["totalPss"], sample["serverPss"] + sample["chromiumPss"])
                # Actual Linux PSS, not synthesized byte values. Loose margin
                # accommodates small sharing changes between sequential reads.
                self.assertGreater(sample["serverPss"] - psutil.Process(s.pid).memory_full_info().pss,
                                   ALLOC_BYTES // 2)
                self.assertGreater(sample["chromiumPss"] - psutil.Process(b.pid).memory_full_info().pss,
                                   ALLOC_BYTES)

    def test_real_child_exit_after_capture_invalidates_point(self):
        with tempfile.TemporaryDirectory(prefix="dreaming-pss-contract-") as tmp:
            root = Path(tmp)
            server = copy_executable(root, "dreaming-server")
            browser = copy_executable(root, "chromium")
            helper = copy_executable(root, "worker-helper")
            with disposable_tree(server, [helper]), disposable_tree(browser, [helper]) as (b, bh):
                sampler = latency_memory.PssSampler(psutil.Process(), server, browser)
                groups = sampler.capture_groups()
                self.assertIn(bh[0], groups["chromium"])
                # The fixture reaps its helper, but keeps the browser root
                # alive. Prove the exact captured identity is gone before sum.
                b.stdin.write("stop\n")
                b.stdin.flush()
                self.assertEqual(read_line(b), "stopped")
                self.assertFalse(bh[0].is_running())
                self.assertIsNone(b.poll())
                with self.assertRaisesRegex(RuntimeError, "Incomplete process tree"):
                    sampler.sum_groups(groups)


if __name__ == "__main__":
    unittest.main()
