"""Reproduce a curated Linux host matrix from a trusted Dreaming checkout.

A receipt measures only exercised Rust assertions. It is not an attestation
from GitHub, or evidence of a model, WebView, Windows, UI or service account.
"""
import argparse
from collections import Counter
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess

FILE = Path(__file__).resolve()
CASES = FILE.with_name("host_cases.tsv")
SUITES = {
    "checkout": ("slp", "6.3", "Disposable local Git repositories, linked trees and custody handles."),
    "mission": ("slp", "8.4", "SLP state transitions with fixed task, actor and verdict fixtures."),
    "profiles": ("slp", "6.2", "Pinned profiles, scoped grants and fixture file/skill context."),
    "native": ("providers", "6.1", "Host adapter contracts and simulated provider events, not native chat."),
    "mailbox": ("providers", "7", "In-memory Codex and Claude endpoints; serialized mailbox recovery."),
    "router": ("cockpit", "6.6", "Controlled catalog, grant and quota inputs; no production router."),
}
SERVICE_SUITES = {
    "loopback": ("server", "6.1,6.3,6.4,6.6,8.3", "Test router and temporary workspace. Private desktop routes compiled; no desktop UI."),
    "recovery": ("store", "6.1,6.2,6.4,7", "Temporary SQLite stores and controlled restart or transaction failures."),
    "archive": ("store", "6.4,8.4", "Synthetic legacy SQLite backups and disposable migration destinations."),
    "archive_attempts": ("store", "8.4", "Scoped review and historical operation records from synthetic archives."),
}
TRACKS = {
    "core": (SUITES, CASES),
    "service": (SERVICE_SUITES, FILE.with_name("service_cases.tsv")),
}
FAMILIES = {**SUITES, **SERVICE_SUITES}
SCOPE = "Linux Rust integration tests only. No live provider, production Cockpit, UI, Windows, or performance claim."


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(file):
    with file.open("rb") as fd:
        return hashlib.file_digest(fd, "sha256").hexdigest()


def command(root, *args):
    return subprocess.check_output(args, cwd=root, text=True, timeout=30).strip()


def checkout(root):
    require(not command(root, "git", "status", "--porcelain", "--untracked-files=all"), "Dirty checkout")
    return dict(commit=command(root, "git", "rev-parse", "HEAD"),
                tree=command(root, "git", "rev-parse", "HEAD^{tree}"))


def plan(lines, suites=SUITES):
    cases, ids, probes = [], set(), set()
    for row in lines:
        key, section, steps, expected, names = row.split("\t")
        suite, slug = key.split(".")
        require(slug and key not in ids and steps.strip() and expected.strip(), "Invalid or duplicate case")
        require(suite in suites and section in suites[suite][1].split(","), "Wrong scope")
        ids.add(key)
        tests = names.split(",")
        for test in tests:
            require(re.fullmatch(r"\w+(?:::\w+)*", test) and (suite, test) not in probes, "Probe reused")
            probes.add((suite, test))
        cases.append(dict(id=key, requirement="CORE_A §" + section, suite=suite,
                          steps=steps, expected=expected, oracle=tests))
    require({item["suite"] for item in cases} == set(suites), "Missing scenario family")
    return cases


def args_for(suite):
    return ["cargo", "test", "--offline", "--locked", "--message-format=json",
            "-p", "dreaming-" + FAMILIES[suite][0], "--test", suite,
            *(["--features", "desktop"] if suite == "loopback" else []),
            "--", "--test-threads=1", "--format=pretty"]


def targets(text, suite):
    for line in text.splitlines():
        if not line.startswith("{"):
            continue
        try:
            data = json.loads(line)
        except ValueError:
            continue
        if (isinstance(data, dict) and data.get("reason") == "compiler-artifact" and
                data["target"]["kind"] == ["test"] and data["target"]["name"] == suite and
                data["profile"]["test"] and data.get("executable")):
            if suite == "loopback":
                require("desktop" in data["features"], "Private route support not compiled")
            yield data


def outcomes(text, code):
    """Refuse incomplete, duplicate, filtered and contradictory process evidence."""
    found = re.findall(r"^test ([\w:]+) \.\.\. (ok|FAILED|ignored)(?:, [^\n]*)?$", text, re.M)
    summaries = re.findall(r"^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; "
                           r"0 measured; 0 filtered out;", text, re.M)
    start = re.findall(r"^running (\d+) tests?$", text, re.M)
    require(len(summaries) == len(start) == 1, "Missing or extra Rust result block")
    state, green, red, skipped = summaries[0]
    counts = Counter(dict(found).values())
    require(int(start[0]) == len(found) == len(dict(found)), "Duplicate or missing Rust result")
    require([int(green), int(red), int(skipped)] == [counts[k] for k in ("ok", "FAILED", "ignored")],
            "Totals differ from individual results")
    require((int(red) > 0) == (state == "FAILED") == (code != 0), "Process and results disagree")
    return dict(found)


def receipt(packet, suite, code, artifact, root=None):
    stdout, stderr = (packet / f"{suite}.{s}" for s in ("stdout", "stderr"))
    text = stdout.read_text()
    [target] = list(targets(text, suite))
    # Resolve and hash the executable only during the approved build, never
    # dereference a path from an imported receipt during verification.
    source = "crates/{}/tests/{}.rs".format(FAMILIES[suite][0], suite)
    require(target["target"]["src_path"].endswith("/" + source), "Wrong target")
    if root is not None:
        require(Path(target["target"]["src_path"]).resolve() == root / source, "Wrong checkout")
        executable = Path(target["executable"]).resolve(strict=True)
        target_dir = Path(os.environ.get("CARGO_TARGET_DIR", root / "target"))
        require(executable.is_relative_to(target_dir.resolve()), "Unexpected target directory")
        artifact = digest(executable)
    require(re.fullmatch("[a-f0-9]{64}", artifact), "Missing artifact hash")
    require("Running tests/" + suite + ".rs (" in stderr.read_text(), "Test invocation missing")
    return dict(source=source, argv=args_for(suite), setup=FAMILIES[suite][2],
                executableSha256=artifact, stdoutSha256=digest(stdout), stderrSha256=digest(stderr),
                exit=code, probes=outcomes(text, code))


def build(meta, evidence):
    suites, cases_file = TRACKS[meta.get("collection", "core")]
    require(set(evidence) == set(suites), "Wrong suite collection")
    cases = plan(cases_file.read_text().splitlines(), suites)
    for case in cases:
        probes = evidence[case["suite"]]["probes"]
        actual = {name: probes.get(name, "absent") for name in case["oracle"]}
        values = set(actual.values())
        verdict = "FAIL" if "FAILED" in values else "PASS" if values == {"ok"} else "NOT_RUN"
        case.update(actual=actual, verdict=verdict)
    unmapped = {s: sorted(set(run["probes"]) -
                         {name for row in cases if row["suite"] == s for name in row["oracle"]})
                for s, run in evidence.items()}
    return dict(schema=1, scope=SCOPE, **meta, planSha256=digest(cases_file), driverSha256=digest(FILE),
                suites=evidence, unmapped=unmapped, cases=cases,
                verdicts=dict(Counter(row["verdict"] for row in cases)))


def collect(root, packet, collection="core"):
    require(platform.system() == "Linux", "This runner requires Linux")
    require(not packet.is_relative_to(root) and not packet.is_relative_to(FILE.parents[2]),
            "Store private logs outside both checkouts")
    suites, _ = TRACKS[collection]
    candidate = checkout(root)
    harness = checkout(FILE.parents[2])
    packet.mkdir(mode=0o700, parents=False, exist_ok=False)
    env = {k: v for k, v in os.environ.items() if not k.startswith(
        ("GIT_", "DREAMING_", "CODEX_", "CLAUDE_", "OPENAI_", "ANTHROPIC_", "RUST_TEST_"))}
    env.update(CARGO_TERM_COLOR="never", GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL="/dev/null")
    evidence = {}
    for suite in suites:
        with (packet / f"{suite}.stdout").open("xb") as out, (packet / f"{suite}.stderr").open("xb") as err:
            status = subprocess.run(args_for(suite), cwd=root, timeout=300, env=env, stdin=subprocess.DEVNULL,
                                    stdout=out, stderr=err, check=False)
        evidence[suite] = receipt(packet, suite, status.returncode, None, root)
    require(checkout(root) == candidate and checkout(FILE.parents[2]) == harness, "Checkout changed")
    meta = dict(collection=collection, candidate=candidate, harness=harness, captured=datetime.now(timezone.utc).isoformat(),
                environment=dict(os=platform.system(), arch=platform.machine(), release=platform.release(),
                                 rustc=command(root, "rustc", "-V"), cargo=command(root, "cargo", "-V"),
                                 git=command(root, "git", "--version")))
    result = build(meta, evidence)
    (packet / "report.json").write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n")
    return result


def verify(packet, expected, collection=None):
    report = packet / "report.json"
    require(digest(report) == expected, "Receipt does not match independent digest")
    saved = json.loads(report.read_text())
    require(saved["environment"]["os"] == "Linux", "Not Linux host evidence")
    require(saved["collection"] in TRACKS and collection in (None, saved["collection"]), "Wrong collection")
    suites, _ = TRACKS[saved["collection"]]
    meta = {key: saved[key] for key in ("collection", "candidate", "harness", "captured", "environment")}
    evidence = {}
    for suite in suites:
        entry = saved["suites"][suite]
        evidence[suite] = receipt(packet, suite, entry["exit"], entry["executableSha256"])
    require(build(meta, evidence) == saved, "Changed scope, inputs, result or tally")
    return saved


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--checkout", type=Path, help="Run selected host suites in this trusted clean checkout")
    mode.add_argument("--verify", metavar="SHA256", help="Offline verification against a separately held digest")
    parser.add_argument("--collection", choices=TRACKS, help="Capture core (default) or service; optionally pin on verify")
    parser.add_argument("packet", type=Path)
    args = parser.parse_args()
    if args.checkout:
        result = collect(args.checkout.resolve(), args.packet.resolve(), args.collection or "core")
    else:
        result = verify(args.packet, args.verify, args.collection)
    print(result["candidate"]["commit"], result["verdicts"], digest(args.packet / "report.json"))
    if result["verdicts"].keys() != {"PASS"} or any(s["exit"] for s in result["suites"].values()):
        raise SystemExit(1)
