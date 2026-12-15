"""Verify the exact private release recording packet. No extraction or network."""
import argparse
import hashlib
import io
import json
import zipfile
from collections import Counter
from pathlib import Path

# Independently pinned after review. Changes require a new review and packet.
ARCHIVE = "d00f278ddeba3631a074939bfc6f8beccade481550ac6488005fc99a3a4002ff"
CANDIDATE = "ec2f508bb938150a7443b2449c1dd262ba642d4e"
PUBLIC = "5de71fd70f6c8c88359c2475b8e18f81deddbe63"
TREE = "078cd63fe11f1d1649b76326f7772bdd67b5215e"
MARKS = "0aa548fdd2fb1368c7e235226acf44308f97e533caeb1385447bb830dcaf639f"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def require(ok, name):
    if not ok:
        raise ValueError(name)


def packet(data):
    require(sha(data) == ARCHIVE, "packet digest")
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        files = {name: z.read(name) for name in z.namelist()}
        require(len(files) == len(z.namelist()) == 40, "inventory")
    return files


def review(files):
    index = json.loads(files["index.json"])
    require((index["candidate"], index["publishedSameTree"], index["tree"])
            == (CANDIDATE, PUBLIC, TREE), "source")
    groups, marks, roles = {}, [], Counter()
    observed, videos = set(), set()
    direct = 0
    for film in index["films"]:
        title = film["folder"]
        movie = files[title + "/journey.webm"]
        raw = files[title + "/cases.json"]
        report = json.loads(raw)
        require(sha(raw) == film["reportSha256"], "receipt digest")
        require(sha(movie) == film["videoSha256"] == report["video"]["sha256"], "media digest")
        videos.add(sha(movie))
        require(report["candidate"] == CANDIDATE and report["profile"] == "release"
                and report["platform"].startswith("Linux") and report["complete"] is True
                and report["pageErrors"] == [], "scope")
        require(all(report[k] == index[k] for k in ("assets", "server", "platform", "browser"))
                and report["fixture"] == index["fixtures"][film["fixture"]], "build")
        if "driver" in report:
            require(report["driver"] == index["sources"][film["driver"]], "driver")
            direct += 1
        rows = []
        previous = 0
        for i, (case, item) in enumerate(zip(report["cases"], film["items"], strict=True)):
            cid, group = item["id"], item["group"]
            require(cid == case["id"] and cid not in observed and
                    item["actualPointer"] == f"/cases/{i}/actual", "case link")
            observed.add(cid)
            require(item["verdict"] == case["verdict"] == "PASS" and case["steps"]
                    and case["expected"] == case["oracle"] and case["actual"], "oracle")
            a, b = item["fromSec"], item["toSec"]
            # Recorder and driver clocks differ. One boundary trails media by 100ms.
            require(previous == a == case["startSeconds"] and b == case["endSeconds"]
                    and a < min(b, film["duration"]) and b <= film["duration"] + 0.2, "range")
            previous = b
            if group == "API":
                role = "api-only"
                require(case["actual"].get("status") == 422 and case["actual"].get("hostThreads") == 0,
                        "denied")
            elif group == "-":
                role = "setup"
            else:
                role = "also" if group in groups else "ui"
                groups.setdefault(group, cid)
            require(item["role"] == role and item["first"] == groups.get(group), "group")
            roles[role] += 1
            rows.append([cid, role, group, item["first"], a, b])
        marks.append([title, film["duration"], rows])
    require(len(marks) == len(videos) == 18 and direct == 7, "recordings")
    require(len(observed) == index["observationCount"] == 66
            and roles == {"ui": 47, "also": 17, "api-only": 1, "setup": 1}
            and len(groups) == index["behaviorCount"] == 47
            and groups == index["behaviorIds"], "totals")
    require(sha(json.dumps(marks, separators=(",", ":")).encode()) == MARKS, "mapping")
    require(sha(files["index.json"]) ==
            "e44b34e4a62c949ee5eda662e8ca841c6990faea8c71ee299a4e7090d3254909", "index")
    listed = files["SHA256SUMS.txt"].decode().splitlines()
    require(sorted(listed) == sorted(sha(b) + "  " + k for k, b in files.items()
                                     if k != "SHA256SUMS.txt"), "checksums")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    with parser.parse_args().archive.open("rb") as file:
        review(packet(file.read(9_423_601)))
    print("Verified 18 Linux Chromium recordings, 66 observations, 47 UI groups."
          " No Windows, provider or timing qualification.")
