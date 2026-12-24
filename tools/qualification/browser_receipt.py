"""Offline integrity check for the direct core_journey recording only.

A separately reviewed manifest digest is the trust anchor. Matching bytes
do not attest to an actual execution, the source-to-build chain, the visual
oracle, native Windows, an external provider, or performance.
"""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import stat
import sys

MIB = 1024 * 1024
MANIFEST_LIMIT = 64 * 1024
REPORT_LIMIT = 2 * MIB
BINARY_LIMIT = 256 * MIB
ASSET_LIMIT = 64 * MIB
SOURCE_LIMIT = 2 * MIB
VIDEO_LIMIT = 256 * MIB
ASSETS = ("index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm")
CASE_IDS = ("chat-approve", "chat-decline", "chat-continue", "chat-interrupt",
            "chat-loss", "chat-reopen", "chat-revoked")
KIND = "dreaming-core-journey-receipt"
REQUIREMENT = "CORE_A 6.7.5, 6.7.7 (paired browser subset), 10–11"
SETUP = "Temporary Unicode Git project, paired browser, no Mission"
MODE = "Rust + WASM + stdio fixture; no model, no Windows, no tool execution"
TIMEBASE = "approx. monotonic seconds after new_page, not latency"
MANIFEST_FIELDS = ("schema kind candidate tree profile platform browser caseIds "
                   "server fixture driver helper assets report video")
REPORT_FIELDS = ("candidate profile platform browser requirement setup mode server "
                 "fixture assets cases complete video pageErrors")


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def shape(value, fields, label):
    require(isinstance(value, dict) and set(value) == set(fields.split()),
            "Invalid fields: " + label)


def hash_value(value, width, label):
    require(isinstance(value, str) and re.fullmatch(rf"[0-9a-f]{{{width}}}", value),
            "Invalid hash: " + label)


def nonempty(value):
    return isinstance(value, str) and bool(value.strip())


def pairs_unique(pairs):
    value = dict(pairs)
    require(len(value) == len(pairs), "Repeated JSON key")
    return value


def invalid_constant(_):
    raise ValueError("Nonfinite JSON number")


def decode(raw):
    try:
        return json.loads(raw.decode("utf-8"), object_pairs_hook=pairs_unique,
                          parse_constant=invalid_constant)
    except (UnicodeError, RecursionError):
        raise ValueError("Invalid JSON encoding or nesting") from None


def open_regular(path):
    """Follow no symlinks in any explicit local path component (Linux)."""
    path = Path(path).absolute()
    require(".." not in path.parts and len(path.parts) > 1, "Unsafe explicit path")
    # Walk directories by descriptor rather than resolving manifest/receipt
    # names, or reopening a path after a symlink check.
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    parent = os.open("/", flags)
    try:
        for part in path.parts[1:-1]:
            child = os.open(part, flags, dir_fd=parent)
            os.close(parent)
            parent = child
        before = os.stat(path.name, dir_fd=parent, follow_symlinks=False)
        require(stat.S_ISREG(before.st_mode) and before.st_nlink == 1,
                "Expected a regular file with one link")
        fd = os.open(path.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)
        if signature(os.fstat(fd)) != signature(before):
            os.close(fd)
            raise ValueError("Explicit input changed before open")
        return fd
    finally:
        os.close(parent)


def signature(info):
    return (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns,
            info.st_ctime_ns, info.st_nlink, info.st_mode)


def read_local(path, limit, label, *, keep=False, expected_size=None):
    """Read/hash only a bounded, nonempty regular file; never print its contents."""
    try:
        fd = open_regular(path)
        try:
            initial = os.fstat(fd)
            require(stat.S_ISREG(initial.st_mode) and initial.st_nlink == 1,
                    "Not a singly linked regular file: " + label)
            require(0 < initial.st_size <= limit, "Empty or oversized file: " + label)
            require(expected_size is None or initial.st_size == expected_size,
                    "File size mismatch: " + label)
            digest = hashlib.sha256()
            raw = bytearray()
            remaining = initial.st_size
            while remaining:
                data = os.read(fd, min(remaining, MIB))
                require(bool(data), "Truncated file: " + label)
                digest.update(data)
                remaining -= len(data)
                if keep:
                    raw.extend(data)
            require(not os.read(fd, 1) and signature(os.fstat(fd)) == signature(initial),
                    "File changed while reading: " + label)
            return digest.hexdigest(), bytes(raw)
        finally:
            os.close(fd)
    except OSError:
        raise ValueError("Cannot read explicit local file: " + label) from None


def pin(entry, limit, label):
    shape(entry, "bytes sha256", label)
    require(type(entry["bytes"]) is int and 0 < entry["bytes"] <= limit,
            "Invalid pinned size: " + label)
    hash_value(entry["sha256"], 64, label)


def artifact(entry, path, limit, label, *, keep=False):
    pin(entry, limit, label)
    value, raw = read_local(path, limit, label, keep=keep, expected_size=entry["bytes"])
    require(value == entry["sha256"], "Digest mismatch: " + label)
    return raw


def manifest(data, candidate, tree):
    shape(data, MANIFEST_FIELDS, "manifest")
    require(type(data["schema"]) is int and data["schema"] == 1 and data["kind"] == KIND,
            "Unsupported receipt manifest")
    hash_value(candidate, 40, "expected candidate")
    hash_value(tree, 40, "expected tree")
    require(data["candidate"] == candidate and data["tree"] == tree,
            "Candidate or tree differs from independently expected source")
    require(data["profile"] == "release" and nonempty(data["platform"])
            and data["platform"].startswith("Linux-") and nonempty(data["browser"]),
            "Expected release Linux Chromium scope")
    require(data["caseIds"] == list(CASE_IDS), "Unsupported or incomplete direct-journey case plan")
    shape(data["assets"], " ".join(ASSETS), "asset pins")
    for name in ASSETS:
        pin(data["assets"][name], ASSET_LIMIT, name)
    for name, limit in (("server", BINARY_LIMIT), ("fixture", BINARY_LIMIT),
                        ("driver", SOURCE_LIMIT), ("helper", SOURCE_LIMIT),
                        ("report", REPORT_LIMIT), ("video", VIDEO_LIMIT)):
        pin(data[name], limit, name)


def seconds(value):
    # Reject bool and enormous ints as well as NaN/infinite JSON floats.
    return type(value) in (int, float) and 0 <= value <= sys.float_info.max and math.isfinite(value)


def inspect(report, reviewed):
    shape(report, REPORT_FIELDS, "direct-journey report")
    require(report["complete"] is True and report["pageErrors"] == [],
            "Incomplete or erroneous recording")
    for key in ("candidate", "profile", "platform", "browser"):
        require(report[key] == reviewed[key], "Receipt scope mismatch: " + key)
    require((report["requirement"], report["setup"], report["mode"]) == (REQUIREMENT, SETUP, MODE),
            "Unsupported recording mode or direct-journey scope")
    for name in ("server", "fixture"):
        require(report[name] == reviewed[name]["sha256"], "Receipt artifact mismatch: " + name)
    require(report["assets"] == {name: reviewed["assets"][name]["sha256"] for name in ASSETS},
            "Receipt asset inventory or digest mismatch")
    video = report["video"]
    shape(video, "file sha256 viewport timebase", "video")
    shape(video["viewport"], "width height", "video viewport")
    require(all(type(n) is int for n in video["viewport"].values()), "Invalid video viewport")
    require(video["file"] == "journey.webm" and video["sha256"] == reviewed["video"]["sha256"]
            and video["viewport"] == {"width": 1370, "height": 900}
            and video["timebase"] == TIMEBASE, "Receipt video mismatch")
    require(isinstance(report["cases"], list) and len(report["cases"]) == len(CASE_IDS),
            "Missing or extra cases")
    previous = 0
    for row, cid in zip(report["cases"], CASE_IDS, strict=True):
        shape(row, "id steps oracle expected actual verdict startSeconds endSeconds", "case")
        require(row["id"] == cid and row["verdict"] == "PASS", "Unexpected case ID or verdict")
        require(nonempty(row["steps"]) and nonempty(row["oracle"])
                and row["expected"] == row["oracle"], "Missing or inconsistent oracle")
        actual = row["actual"]
        shape(actual, "states answers pending conversations composer pairing", "case observation")
        require(all(isinstance(actual[key], list) and all(isinstance(v, str) for v in actual[key])
                    for key in ("states", "answers"))
                and all(type(actual[key]) is int and actual[key] >= 0
                        for key in ("pending", "conversations", "composer", "pairing")),
                "Malformed case observation")
        start, end = row["startSeconds"], row["endSeconds"]
        require(seconds(start) and seconds(end) and start == previous and start < end,
                "Invalid recording time range")
        previous = end


def verify(reviewed_manifest, manifest_sha256, candidate, tree, *, packet, server, dist,
           fixture, drivers):
    """Check fixed-name inputs against separate reviewed pins, without execution."""
    require(sys.platform.startswith("linux"), "This offline verifier requires Linux")
    hash_value(manifest_sha256, 64, "independently reviewed manifest")
    value, raw = read_local(reviewed_manifest, MANIFEST_LIMIT, "manifest", keep=True)
    require(value == manifest_sha256, "Manifest differs from independently reviewed digest")
    reviewed = decode(raw)
    manifest(reviewed, candidate, tree)

    # Report fields alone are never the trust anchor. Check the pinned report
    # and its structure, then independently hash the explicit local artifacts.
    packet, dist, drivers = map(Path, (packet, dist, drivers))
    raw = artifact(reviewed["report"], packet / "cases.json", REPORT_LIMIT, "report", keep=True)
    inspect(decode(raw), reviewed)
    for name, path, limit in (
            ("server", server, BINARY_LIMIT), ("fixture", fixture, BINARY_LIMIT),
            ("driver", drivers / "core_journey.py", SOURCE_LIMIT),
            ("helper", drivers / "browser.py", SOURCE_LIMIT),
            ("video", packet / "journey.webm", VIDEO_LIMIT)):
        artifact(reviewed[name], path, limit, name)
    for name in ASSETS:
        artifact(reviewed["assets"][name], dist / name, ASSET_LIMIT, name)
    return {"candidate": candidate, "tree": tree, "caseIds": list(CASE_IDS)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--manifest-sha256", required=True, help="Separately held, reviewed digest")
    parser.add_argument("--candidate", required=True, help="Independently expected full product commit")
    parser.add_argument("--tree", required=True, help="Independently expected full product tree")
    for name in ("packet", "server", "dist", "fixture", "drivers"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    try:
        result = verify(args.manifest, args.manifest_sha256, args.candidate, args.tree,
                        packet=args.packet, server=args.server, dist=args.dist,
                        fixture=args.fixture, drivers=args.drivers)
    except ValueError as err:
        # JSON decoder errors contain positions, not actual text or file paths.
        parser.exit(1, "Integrity rejected: " + str(err) + "\n")
    print("Integrity matched:", result["candidate"], result["tree"], "7 reviewed case IDs.")
    print("Byte/receipt check only; not execution, source-build provenance, playback or product acceptance.")


if __name__ == "__main__":
    main()
