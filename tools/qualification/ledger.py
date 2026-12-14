"""Audit a scoped direct-chat run index. Does not execute product code or qualify a new SHA."""
import argparse
from collections import Counter
from hashlib import sha256
import json
import math
from pathlib import Path
import re
import subprocess
from zipfile import ZipFile


def require(condition, why):
    if not condition:
        raise ValueError(why)


def unique(pairs):
    data = dict(pairs)
    require(len(data) == len(pairs), "Repeated JSON key")
    return data


def decode(content):
    return json.loads(content, object_pairs_hook=unique)


def fields(data, keys):
    for key in keys.split():
        require(isinstance(data.get(key), str) and data[key].strip(), f"Missing {key}")


def digest(value, size=64):
    require(re.fullmatch(f"[a-f0-9]{{{size}}}", value), f"Invalid {size}-digit hash")


def artifact(entry):
    fields(entry, "file sha256")
    name = entry["file"]
    require(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]+", name), "Expected a filename")
    digest(entry["sha256"])


def inspect(report):
    """Validate the ledger structure, not the presence of the underlying evidence."""
    require(report["schema"] == 1, "Unknown schema")
    fields(report, "requirementVersion platform")
    for key in ("candidate", "tree"):
        digest(report[key], 40)
    browser = report["pairedBrowser"]
    host = report["linuxHost"]
    fields(host, "setup requirement mode replay profile")
    fields(browser, "setup mode replay browser profile")
    digest(browser["harness"], 40)
    drivers = {"chat": "ui/tests/core_journey.py", "auth": "ui/tests/preview_permissions.py"}
    scripts = {"ui/tests/browser.py", *drivers.values()}
    require(sorted(run["directory"] for run in browser["runs"]) == sorted(drivers),
            "Missing, duplicate or unsupported recording")
    require(set(browser["scripts"]) == scripts, "Missing browser source pins")
    for source in browser["scripts"].values():
        digest(source)
    require(host["mode"].startswith("Linux Rust controller") and "No WebView" in host["mode"],
            "Linux-only host tests")
    require("stdio fixture" in browser["mode"] and "no model" in browser["mode"],
            "Paired evidence is fixture-only")
    for value in [host["binary"], browser["fixture"], browser["server"], *browser["assets"].values()]:
        digest(value)
    artifact(host["report"])
    artifact(browser["packet"])
    seen, probes, totals = set(), set(), Counter()

    def count(case, surface, probe):
        fields(case, "id steps oracle expected")
        require(case["actual"] and case["verdict"] in ("PASS", "FAIL"), "Missing result")
        require(case["id"] not in seen and probe not in probes, "Repeated behavior or probe")
        seen.add(case["id"])
        probes.add(probe)
        totals[surface, case["verdict"]] += 1

    require(browser["runs"] and host["cases"], "Empty layer")
    for run in browser["runs"]:
        fields(run, "directory script requirement")
        require(run["script"] == drivers[run["directory"]], "Wrong driver for recording")
        artifact(run["report"])
        artifact(run["video"])
        artifact(run["playback"])
        fields(run["video"], "timebase")
        require(run["cases"], "Empty recording")
        previous = 0
        for case in run["cases"]:
            surface = case["surface"]
            require(surface in ("chromium-ui", "paired-api"), "Invalid browser scope")
            require((case["id"] == "preview-write-denied") == (surface == "paired-api"),
                    "Browser/API classification mismatch")
            if surface == "paired-api":
                require("status" in case["actual"], "API verdict needs HTTP status")
            start, end = case["startSeconds"], case["endSeconds"]
            require(start == previous and end > start and math.isfinite(end), "Invalid timecode")
            previous = end
            count(case, surface, (case["steps"], case["oracle"]))
    for case in host["cases"]:
        fields(case, "test actual")
        count(case, "linux-host", case["test"])

    perf = report["performance"]
    artifact(perf["report"])
    fields(perf, "workload replay requirement oracle scope")
    for key in ("scriptSha256", "providerSha256"):
        digest(perf[key])
    summary = perf["summary"]
    for key in ("stdioFrameTaskUpper", "switchFrameTask", "toolFrameTask", "pendingFrameTask"):
        metric = summary[key]
        require(metric["budgetMs"] == 20 and 0 <= metric["exceeded"] <= metric["count"]
                and metric["count"] > 0, "Invalid P20 budget or count")
        require((metric["maxMs"] > 20) == bool(metric["exceeded"]), "P20 maximum inconsistent")
        if metric["exceeded"]:
            require(perf["proxyResult"] == "TARGET_NOT_MET", "P20 overrun hidden")
    gates = {}
    for gate in report["gates"]:
        fields(gate, "id verdict reason")
        require(gate["id"] not in gates, "Duplicate gate")
        gates[gate["id"]] = gate["verdict"]
    # Schema 1 has no native, physical paint or Windows acceptance lane.
    supported = {"A-FUNCTIONAL", "WINDOWS", "CODEX-LIVE", "CLAUDE-LIVE", "SLP-B", "P20"}
    require(set(gates) == supported, "Missing or unsupported gate")
    for key in sorted(supported):
        require(gates[key] in {"NOT_MET", "NOT_RUN", "BLOCKED_EXTERNAL", "TARGET_NOT_MET"},
                f"Unsupported acceptance claim: {key}")
    if perf["proxyResult"] == "TARGET_NOT_MET":
        require(gates["P20"] == "TARGET_NOT_MET", "P20 failure must stay visible")
    return totals


def checked(content, entry):
    require(sha256(content).hexdigest() == entry["sha256"], f"Digest mismatch: {entry['file']}")
    return content


def verify_browser(report, packet):
    browser = report["pairedBrowser"]
    checked(packet.read_bytes(), browser["packet"])
    with ZipFile(packet) as archive:
        require(len(set(archive.namelist())) == len(archive.namelist()), "Duplicate ZIP entries")
        for run in browser["runs"]:
            def member(entry):
                name = run["directory"] + "/" + entry["file"]
                return checked(archive.read(name), entry)

            raw = decode(member(run["report"]))
            require(raw["complete"] is True and raw["pageErrors"] == [], "Incomplete recording")
            for src, keys in [(report, ("candidate", "platform")),
                              (browser, ("profile", "server", "fixture", "assets", "browser", "mode", "setup")),
                              (run, ("requirement", "video"))]:
                for key in keys:
                    require(raw[key] == src[key], f"Recording mismatch: {key}")
            member(run["video"])
            require(len(run["cases"]) == len(raw["cases"]), "Case count mismatch")
            for row, recorded in zip(run["cases"], raw["cases"]):
                observed = dict(row)
                surface = observed.pop("surface")
                api = recorded["steps"].startswith("API only:")
                require(surface == ("paired-api" if api else "chromium-ui"), "Surface mismatch")
                require(observed == recorded, f"Case mismatch: {row['id']}")


def verify_extra(report, root):
    def read(entry):
        return checked((root / entry["file"]).read_bytes(), entry)

    browser = report["pairedBrowser"]
    for run in browser["runs"]:
        read(run["playback"])
    host = report["linuxHost"]
    lines = read(host["report"]).decode().splitlines()
    actual = Counter(line for line in lines if line.startswith("test ") and " ... " in line)
    wanted = Counter("test " + c["test"] + " ... " + ("ok" if c["verdict"] == "PASS" else "FAILED")
                     for c in host["cases"])
    require(actual == wanted, "Linux test receipt mismatch")
    perf = report["performance"]
    raw = decode(read(perf["report"]))
    for key in ("workload", "cpuModel", "cpus", "ramBytes", "refreshHz", "scope", "scriptSha256",
                "providerSha256", "summary", "coldMs", "proxyResult"):
        require(perf[key] == raw[key], f"Performance mismatch: {key}")
    require(raw["revision"] == report["candidate"] and raw["os"] == report["platform"]
            and raw["browser"] == browser["browser"] and raw["profile"] == browser["profile"]
            and raw["serverSha256"] == browser["server"]
            and raw["wasmSha256"] == browser["assets"]["dreaming_web_bg.wasm"]
            and raw["physicalPaint"] is False and raw["nativeProvider"] is False, "P20 scope mismatch")


def verify_git(report):
    """Check the recorded app tree and driver bytes, not the caller's working tree."""
    def git(*args):
        return subprocess.check_output(["git", "--no-lazy-fetch", *args])

    commit = report["candidate"]
    require(git("rev-parse", "--verify", commit + "^{tree}").decode().strip() == report["tree"],
            "Product tree mismatch")
    for path, value in report["pairedBrowser"]["scripts"].items():
        source = git("cat-file", "blob", report["pairedBrowser"]["harness"] + ":" + path)
        require(sha256(source).hexdigest() == value, f"Script mismatch: {path}")
    benchmark = git("cat-file", "blob", commit + ":ui/tests/core_p20.py")
    require(sha256(benchmark).hexdigest() == report["performance"]["scriptSha256"],
            "P20 driver mismatch")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--git", action="store_true", help="Verify local product + harness Git objects")
    proof = parser.add_mutually_exclusive_group()
    proof.add_argument("--packet", type=Path, help="Original browser ZIP, no extraction")
    proof.add_argument("--evidence", type=Path, help="Directory with browser ZIP, MP4s, host log, P20 JSON")
    args = parser.parse_args()
    report = decode(args.manifest.read_bytes())
    totals = inspect(report)
    scope = "Manifest only; external files NOT checked"
    if args.packet:
        verify_browser(report, args.packet)
        scope = "Browser packet checked; playback, host and P20 files NOT checked"
    if args.evidence:
        verify_browser(report, args.evidence / report["pairedBrowser"]["packet"]["file"])
        verify_extra(report, args.evidence)
        scope = "Browser packet, playback hashes, host and P20 receipts checked"
    if args.git:
        verify_git(report)
        scope += "; Git objects checked"
    print(report["candidate"], scope)
    for (layer, verdict), count in sorted(totals.items()):
        print(f"{layer}: {count} {verdict}")
    print(" / ".join(f"{g['id']}={g['verdict']}" for g in report["gates"]))


if __name__ == "__main__":
    main()
