"""Sample-count preflight only; no app, browser, timing or benchmark verdict."""
import os
import unittest
from types import SimpleNamespace
from unittest.mock import patch

import performance


class SetupReached(Exception):
    """Stop a valid configuration at the first workload setup operation."""


class SampleCountPreflight(unittest.TestCase):
    def run_preflight(self, env):
        with patch.dict(os.environ, env, clear=True), \
             patch.object(performance, "options", return_value=SimpleNamespace(profile="release")), \
             patch.object(performance.tempfile, "TemporaryDirectory", side_effect=SetupReached):
            performance.main()

    def test_rejects_invalid_counts_before_starting_work(self):
        for key in ("DREAMING_TRIALS", "DREAMING_LAUNCHES"):
            for value in ("0", "-1", "not-an-integer"):
                with self.subTest(key=key, value=value):
                    with self.assertRaisesRegex(SystemExit, "positive integers"):
                        self.run_preflight({key: value})

    def test_valid_counts_reach_workload_setup(self):
        for env in ({}, {"DREAMING_TRIALS": "1", "DREAMING_LAUNCHES": "1"}):
            with self.subTest(env=env), self.assertRaises(SetupReached):
                self.run_preflight(env)


if __name__ == "__main__":
    unittest.main()
