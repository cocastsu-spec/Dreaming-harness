#!/usr/bin/env python3
"""Read-only, reproducible T3 baseline inventory. Run in a Git checkout."""
import argparse
from collections import Counter, defaultdict
from hashlib import sha256
import json
from pathlib import Path, PurePosixPath
import subprocess


ROOT = Path(__file__).resolve().parents[2]
BASE = "ec6317f6c4c02d7ec77585dac1cae1b098fcc62a"
TREE = "8cf26ac87da349740fdb7a3686003521af948482"


def git(*args):
    return subprocess.check_output(["git", "-C", ROOT, *args])


def category(path):
    """Conservative: a port of one feature never retires an entire package."""
    if path.startswith(".repos/"):
        return "reference-checkout"
    if path.startswith(("apps/mobile/", "packages/tailscale/", "packages/ssh/")):
        return "preserved-remote-mobile"
    if path.startswith(("apps/marketing/", "docs/", "skills/", "assets/", "third-party-licenses/")):
        return "content-brand-or-license"
    if path.startswith(("scripts/", "infra/", "packaging/", "evals/", "patches/", "oxlint-plugin-t3code/")):
        return "tooling"
    if path.startswith("native/"):
        return "native-retained"
    if path.startswith(("apps/", "packages/")):
        return "legacy-retained"
    return "repository-config"


def entries(revision):
    records = git("ls-tree", "-rz", "--full-tree", revision)
    for raw in records.split(b"\0"):
        if not raw:
            continue
        meta, name = raw.split(b"\t", 1)
        mode, kind, oid = meta.decode("ascii").split()
        path = name.decode("utf-8", "surrogateescape")
        yield path, dict(mode=mode, kind=kind, gitOid=oid, disposition=category(path))


def package(path, entry):
    raw = git("cat-file", "blob", entry["gitOid"])
    if path.endswith("package.json"):
        obj = json.loads(raw)
        return {k: obj[k] for k in ("name", "private", "bin", "main", "module", "exports", "scripts") if k in obj}
    # Parsing native manifests requires no dependency resolution or build.
    if path.endswith("Cargo.toml"):
        import tomllib
        obj = tomllib.loads(raw.decode("utf-8"))
        return {k: obj[k] for k in ("package", "lib", "bin", "workspace") if k in obj}
    return {}


def inventory():
    if git("rev-parse", BASE+"^{tree}").decode().strip() != TREE:
        raise SystemExit("unexpected source tree")
    files = dict(entries(BASE))
    current = dict(entries("HEAD"))
    changed = sorted(p for p in files.keys() | current.keys()
                     if not p.startswith("rust/") and files.get(p) != current.get(p))
    # The migration currently permits additions only under rust/. Checking all
    # paths protects remote handling spread across the server and web clients.
    sections = defaultdict(Counter)
    manifests = {}
    executables = []
    for name, entry in files.items():
        parts = PurePosixPath(name).parts
        section = "/".join(parts[:2]) if parts[0] in {"apps", "packages", "native"} else parts[0] if len(parts) > 1 else "."
        sections[section][entry["disposition"]] += 1
        if entry["mode"] == "100755":
            executables.append(name)
        if parts[0] != ".repos" and parts[-1] in ("package.json", "Cargo.toml", "Package.swift"):
            manifests[name] = {"disposition": entry["disposition"], **package(name, entry)}
    digest = sha256(json.dumps(files, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    return dict(base=BASE, tree=TREE, manifestSha256=digest, count=len(files),
                dispositionCounts=Counter(x["disposition"] for x in files.values()),
                sections=sections, manifests=manifests, executables=executables,
                changedOutsideRust=changed, files=files)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--summary", action="store_true")
    args = parser.parse_args()
    inv = inventory()
    if args.summary:
        inv.pop("files")
        inv["manifests"] = len(inv["manifests"])
        inv["executables"] = len(inv["executables"])
    print(json.dumps(inv, sort_keys=True, indent=2))
    if inv["changedOutsideRust"]:
        raise SystemExit(1)
