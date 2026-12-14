"""Negative controls for the Linux-only receipt. Run from this directory."""
import json
import unittest

from host_matrix import CASES, SUITES, TRACKS, args_for, build, outcomes, plan, targets


GREEN = """running 2 tests
test fixture::first ... ok
test fixture::next ... ok
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s
"""


class Integrity(unittest.TestCase):
    def test_no_missing_duplicate_filtered_or_contradictory_run(self):
        self.assertEqual(outcomes(GREEN, 0), {"fixture::first": "ok", "fixture::next": "ok"})
        for damaged in [GREEN[:-53], GREEN.replace("next", "first"), GREEN.replace("2 passed", "1 passed"),
                        GREEN.replace("0 filtered", "2 filtered"), GREEN * 2, GREEN.replace("... ok", "... FAILED")]:
            with self.subTest(output=damaged), self.assertRaises(ValueError):
                outcomes(damaged, 0)
        with self.assertRaises(ValueError):
            outcomes(GREEN, 101)

    def test_failed_probe_stays_red_and_ignored_does_not_become_success(self):
        failed = GREEN.replace("first ... ok", "first ... FAILED").replace(
            "ok. 2 passed; 0 failed", "FAILED. 1 passed; 1 failed")
        self.assertEqual(outcomes(failed, 101)["fixture::first"], "FAILED")
        skipped = GREEN.replace("next ... ok", "next ... ignored").replace(
            "2 passed; 0 failed; 0 ignored", "1 passed; 0 failed; 1 ignored")
        self.assertEqual(outcomes(skipped, 0)["fixture::next"], "ignored")

    def test_reuse_even_under_a_new_name_is_rejected(self):
        lines = CASES.read_text().splitlines()
        alias = lines[0].replace(lines[0].split("\t")[0], "checkout.other")
        for changed in [lines + [lines[0]], lines + [alias], lines[1:] + [lines[0].replace("6.3", "8.4")]]:
            with self.assertRaises(ValueError):
                plan(changed)

    def test_collections_do_not_reuse_or_exchange_claims(self):
        old = plan(CASES.read_text().splitlines())
        suites, file = TRACKS["service"]
        lines = file.read_text().splitlines()
        other = plan(lines, suites)
        self.assertTrue(set(suites).isdisjoint(SUITES))
        self.assertTrue({c["id"] for c in old}.isdisjoint(c["id"] for c in other))
        self.assertTrue({p for c in old for p in c["oracle"]}.isdisjoint(p for c in other for p in c["oracle"]))
        with self.assertRaises(ValueError):
            plan(lines)
        with self.assertRaises(ValueError):
            plan(lines + [lines[0].replace(".pair", ".renamed")], suites)
        evidence = {s: dict(probes={}) for s in suites}
        with self.assertRaises(ValueError):
            build({"collection": "core"}, evidence)
        self.assertEqual(build({"collection": "service"}, evidence)["verdicts"], {"NOT_RUN": len(other)})
        with self.assertRaises(ValueError):
            build({"collection": "service"}, dict(evidence, checkout={"probes": {}}))

    def test_preview_denial_needs_a_build_with_private_routes(self):
        target = dict(reason="compiler-artifact", target=dict(kind=["test"], name="loopback"),
                      profile=dict(test=True), executable="unused", features=[])
        self.assertIn("desktop", args_for("loopback"))
        with self.assertRaises(ValueError):
            list(targets(json.dumps(target), "loopback"))
        target["features"] = ["desktop"]
        self.assertEqual(list(targets(json.dumps(target), "loopback")), [target])

    def test_group_verdict_and_unmapped_probe(self):
        data = {s: dict(probes={}) for s in SUITES}
        cases = plan(CASES.read_text().splitlines())
        row = next(c for c in cases if len(c["oracle"]) > 1)
        probes = data[row["suite"]]["probes"]
        probes["new_unrated_check"] = "ok"
        probes[row["oracle"][0]] = "ok"
        self.assertEqual(build({}, data)["verdicts"], {"NOT_RUN": len(cases)})
        probes.update({name: "ok" for name in row["oracle"]})
        result = build({}, data)
        self.assertEqual(result["verdicts"]["PASS"], 1)
        self.assertEqual(result["unmapped"][row["suite"]], ["new_unrated_check"])
        probes[row["oracle"][-1]] = "FAILED"
        self.assertEqual(build({}, data)["verdicts"], {"FAIL": 1, "NOT_RUN": len(cases) - 1})


if __name__ == "__main__":
    unittest.main()
