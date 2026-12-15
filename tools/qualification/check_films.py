"""Private-packet controls. Run with an explicit archive, never during ordinary CI."""
import argparse
import json
from pathlib import Path

from films import packet, review


def rejected(reason, fn, data):
    try:
        fn(data)
    except ValueError as err:
        if str(err) == reason:
            return
        raise
    raise RuntimeError(f"Accepted invalid {reason}")


def controls(data):
    files = packet(data)
    review(files)
    rejected("packet digest", packet, data[:-1])
    index = json.loads(files["index.json"])
    film = index["films"][0]["folder"] + "/journey.webm"
    rejected("media digest", review, {**files, film: files[film][:-1]})
    for key in ("candidate", "publishedSameTree", "tree"):
        changed = {**index, key: "0" * 40}
        rejected("source", review, {**files, "index.json": json.dumps(changed).encode()})
    for field, value, reason in [
        ("group", "API", "denied"),
        ("role", "also", "group"),
        ("first", None, "group"),
        ("fromSec", -1, "range"),
        ("toSec", 1000, "range"),
        ("actualPointer", "/cases/1/actual", "case link"),
    ]:
        changed = json.loads(files["index.json"])
        changed["films"][0]["items"][0][field] = value
        rejected(reason, review, {**files, "index.json": json.dumps(changed).encode()})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    with parser.parse_args().archive.open("rb") as f:
        controls(f.read(9_423_601))
    print("Verified approved archive and rejected 11 mutations.")
