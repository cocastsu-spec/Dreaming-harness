"""Read-only prelaunch byte check of an independently reviewed Linux browser kit.

Use stable, clean source exports and a trusted copy of this standard-library
tool. Matching bytes do not prove source-to-build causality or future execution.
"""
import argparse
from contextlib import contextmanager
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import sys

MIB = 1024 * 1024
MANIFEST_LIMIT = 2 * MIB
SOURCE_FILE_LIMIT = 16 * MIB
SOURCE_TOTAL_LIMIT = 256 * MIB
BINARY_LIMIT = 256 * MIB
ASSET_LIMIT = 32 * MIB
MAX_FILES = 4096
MAX_DIRS = 4096
MAX_DEPTH = 32
MAX_PATH = 512
KIND = "dreaming-browser-kit-preflight"
ASSETS = ("index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm")
HELPER = "ui/tests/browser.py"


def require(ok, message):
    if not ok:
        raise ValueError(message)


def shape(value, fields, label):
    require(isinstance(value, dict) and set(value) == set(fields.split()),
            "Invalid fields: " + label)


def hash_value(value, width, label):
    require(isinstance(value, str) and re.fullmatch(rf"[0-9a-f]{{{width}}}", value),
            "Invalid hash: " + label)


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


def canon_path(path):
    require(isinstance(path, str) and 0 < len(path) <= MAX_PATH, "Invalid source path")
    parts = path.split("/")
    require(len(parts) <= MAX_DEPTH and all(
        re.fullmatch(r"[A-Za-z0-9._-]+", part) and part not in (".", "..")
        and part.lower() != ".git" for part in parts), "Unsafe source path")
    return parts


def explicit_path(path):
    path = Path(path)
    require(path.is_absolute() and path.parts[0] == "/" and len(path.parts) > 1
            and ".." not in path.parts,
            "Expected explicit absolute private path")
    return path


def signature(info):
    return (info.st_dev, info.st_ino, info.st_mode, info.st_size, info.st_nlink,
            info.st_mtime_ns, info.st_ctime_ns)


def stable_open(parent, name, directory):
    before = os.stat(name, dir_fd=parent, follow_symlinks=False)
    valid = (stat.S_ISDIR(before.st_mode) if directory else
             stat.S_ISREG(before.st_mode) and before.st_nlink == 1)
    require(valid, "Expected a regular singly linked file or directory as specified")
    flags = os.O_RDONLY | os.O_NOFOLLOW
    flags |= os.O_DIRECTORY if directory else os.O_NONBLOCK
    fd = os.open(name, flags, dir_fd=parent)
    try:
        require(signature(os.fstat(fd)) == signature(before), "Input changed before open")
        return fd, before
    except BaseException:
        os.close(fd)
        raise


def unchanged(parent, name, fd, before):
    require(signature(os.fstat(fd)) == signature(before) ==
            signature(os.stat(name, dir_fd=parent, follow_symlinks=False)),
            "Input changed while checking")


@contextmanager
def directory(path):
    # The caller supplies an absolute path; walk every directory component.
    # Never resolve a symlink or let a manifest pick an external file.
    fd = os.open("/", os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        for part in path.parts[1:]:
            child, _ = stable_open(fd, part, directory=True)
            os.close(fd)
            fd = child
        yield fd
    finally:
        os.close(fd)


@dataclass(frozen=True)
class FilePin:
    size: int
    sha256: str
    blob: str = ""
    mode: str = ""


def pin(value, limit, *, source=False):
    shape(value, "bytes sha256 blob mode path" if source else "bytes sha256", "file pin")
    size = value["bytes"]
    require(type(size) is int and (0 if source else 1) <= size <= limit,
            "Invalid pinned size")
    hash_value(value["sha256"], 64, "file")
    if source:
        hash_value(value["blob"], 40, "Git blob")
        require(value["mode"] in ("100644", "100755"), "Unsupported Git file mode")
    return FilePin(size, value["sha256"], value.get("blob", ""), value.get("mode", ""))


def read_at(parent, name, limit, *, expected=None, keep=False, executable=False):
    fd, before = stable_open(parent, name, directory=False)
    try:
        size = before.st_size
        require(0 <= size <= limit, "Oversized input")
        if expected is not None:
            require(size == expected.size, "File size mismatch")
        else:
            require(size > 0, "Empty input")
        require(not before.st_mode & (stat.S_ISUID | stat.S_ISGID | stat.S_ISVTX),
                "Unexpected special mode bits")
        if executable:
            require(before.st_mode & stat.S_IXUSR, "Expected owner-executable binary")
        mode = "100755" if before.st_mode & stat.S_IXUSR else "100644"
        if expected and expected.mode:
            require(mode == expected.mode, "Git executable mode mismatch")
            require(mode == "100755" or not before.st_mode & 0o111,
                    "Unexpected executable source file")
        digest = hashlib.sha256()
        # Git SHA-1 is a format identity, not the independent digest trust anchor.
        git = (hashlib.sha1(f"blob {size}\0".encode("ascii"), usedforsecurity=False)
               if expected is not None and expected.blob else None)
        raw = bytearray()
        remaining = size
        while remaining:
            chunk = os.read(fd, min(remaining, MIB))
            require(bool(chunk), "Truncated input")
            digest.update(chunk)
            if git is not None:
                git.update(chunk)
            remaining -= len(chunk)
            if keep:
                raw.extend(chunk)
        require(not os.read(fd, 1), "Input grew while reading")
        unchanged(parent, name, fd, before)
        value = digest.hexdigest()
        oid = git.hexdigest() if git is not None else ""
        if expected is not None:
            require(value == expected.sha256, "File digest mismatch")
            if expected.blob:
                require(oid == expected.blob, "Git blob mismatch")
        return value, oid, mode, bytes(raw)
    finally:
        os.close(fd)


def local_file(path, limit, **kwargs):
    path = explicit_path(path)
    with directory(path.parent) as fd:
        return read_at(fd, path.name, limit, **kwargs)


def tree_oid(entries):
    # Git directory names sort as name + '/', not just as filenames.
    data = bytearray()
    for name, (mode, oid) in sorted(
            entries.items(), key=lambda item: item[0] + ("/" if item[1][0] == "40000" else "")):
        data.extend(f"{mode} {name}\0".encode("ascii"))
        data.extend(bytes.fromhex(oid))
    return hashlib.sha1(f"tree {len(data)}\0".encode("ascii") + data,
                        usedforsecurity=False).hexdigest()


def pinned_tree(node):
    return tree_oid({name: ((value.mode, value.blob) if isinstance(value, FilePin)
                            else ("40000", pinned_tree(value)))
                     for name, value in node.items()})


def source_plan(section, expected_tree):
    shape(section, "tree files", "source tree")
    hash_value(expected_tree, 40, "independently expected tree")
    require(section["tree"] == expected_tree, "Expected source tree mismatch")
    records = section["files"]
    require(isinstance(records, list) and 1 <= len(records) <= MAX_FILES,
            "Invalid source file count")
    root, paths, portable = {}, set(), set()
    directories = 1
    total = 0
    for record in records:
        entry = pin(record, SOURCE_FILE_LIMIT, source=True)
        path = record["path"]
        parts = canon_path(path)
        require(path not in paths and path.lower() not in portable, "Repeated source path")
        paths.add(path)
        portable.add(path.lower())
        total += entry.size
        require(total <= SOURCE_TOTAL_LIMIT, "Oversized source inventory")
        node = root
        for part in parts[:-1]:
            if part not in node:
                directories += 1
                require(directories <= MAX_DIRS, "Too many source directories")
                node[part] = {}
            require(isinstance(node[part], dict), "Source file/directory collision")
            node = node[part]
        require(parts[-1] not in node, "Source file/directory collision")
        node[parts[-1]] = entry
    # Catch case-fold collisions at any directory level, not just full paths.
    def no_case_collision(node):
        require(len({name.lower() for name in node}) == len(node), "Source case collision")
        for value in node.values():
            if isinstance(value, dict):
                no_case_collision(value)
    no_case_collision(root)
    require(pinned_tree(root) == expected_tree, "Manifest does not reconstruct expected Git tree")
    return root, paths


def exact_names(fd, expected):
    seen = set()
    with os.scandir(fd) as entries:
        for entry in entries:
            require(entry.name in expected and entry.name not in seen,
                    "Unexpected directory entry")
            seen.add(entry.name)
    require(seen == set(expected), "Missing directory entry")


def checked_tree(fd, node):
    before = os.fstat(fd)
    exact_names(fd, node)
    entries = {}
    for name, value in node.items():
        if isinstance(value, FilePin):
            _, oid, mode, _ = read_at(fd, name, SOURCE_FILE_LIMIT, expected=value)
            entries[name] = (mode, oid)
        else:
            child, original = stable_open(fd, name, directory=True)
            try:
                entries[name] = ("40000", checked_tree(child, value))
                unchanged(fd, name, child, original)
            finally:
                os.close(child)
    exact_names(fd, node)
    require(signature(os.fstat(fd)) == signature(before), "Source directory changed while checking")
    return tree_oid(entries)


def source_tree(root, plan, expected_tree):
    root = explicit_path(root)
    with directory(root) as fd:
        before = os.fstat(fd)
        require(checked_tree(fd, plan) == expected_tree, "Source tree mismatch")
        with directory(root) as current:
            require(signature(os.fstat(current)) == signature(before), "Source root changed")


def check_dist(root, assets):
    root = explicit_path(root)
    with directory(root) as fd:
        before = os.fstat(fd)
        exact_names(fd, assets)
        for name, value in assets.items():
            read_at(fd, name, ASSET_LIMIT, expected=value)
        exact_names(fd, assets)
        with directory(root) as current:
            require(signature(os.fstat(fd)) == signature(os.fstat(current)) ==
                    signature(before), "Asset directory changed")


def verify(manifest, manifest_sha256, product_tree, qa_tree, *,
           product_root, qa_root, server, fixture, dist):
    """Return byte-check identities only. Do not import or execute kit files."""
    require(sys.platform.startswith("linux"), "This offline verifier requires Linux")
    hash_value(manifest_sha256, 64, "independently reviewed manifest")
    digest, _, _, raw = local_file(manifest, MANIFEST_LIMIT, keep=True)
    require(digest == manifest_sha256, "Manifest differs from independently reviewed digest")
    reviewed = decode(raw)
    shape(reviewed, "schema kind profile product qa driver server fixture assets", "manifest")
    require(type(reviewed["schema"]) is int and reviewed["schema"] == 1
            and reviewed["kind"] == KIND and reviewed["profile"] == "release",
            "Unsupported browser kit")
    product, product_paths = source_plan(reviewed["product"], product_tree)
    qa, qa_paths = source_plan(reviewed["qa"], qa_tree)
    driver = reviewed["driver"]
    require(isinstance(driver, str) and re.fullmatch(r"ui/tests/[A-Za-z0-9_-]+\.py", driver)
            and driver != HELPER and driver in qa_paths and HELPER in qa_paths,
            "Driver and helper must both belong to the reviewed QA tree")
    server_pin = pin(reviewed["server"], BINARY_LIMIT)
    fixture_pin = (None if reviewed["fixture"] is None
                   else pin(reviewed["fixture"], BINARY_LIMIT))
    require((fixture_pin is None) == (fixture is None), "Fixture presence mismatch")
    shape(reviewed["assets"], " ".join(ASSETS), "asset pins")
    assets = {name: pin(reviewed["assets"][name], ASSET_LIMIT) for name in ASSETS}

    source_tree(product_root, product, product_tree)
    source_tree(qa_root, qa, qa_tree)
    local_file(server, BINARY_LIMIT, expected=server_pin, executable=True)
    if fixture_pin is not None:
        local_file(fixture, BINARY_LIMIT, expected=fixture_pin, executable=True)
    check_dist(dist, assets)
    return {"productTree": product_tree, "qaTree": qa_tree, "driver": driver,
            "productFiles": len(product_paths), "qaFiles": len(qa_paths),
            "fixturePinned": fixture_pin is not None, "assets": len(assets)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--manifest-sha256", required=True)
    parser.add_argument("--product-tree", required=True)
    parser.add_argument("--qa-tree", required=True)
    for name in ("product-root", "qa-root", "server", "dist"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--fixture", type=Path)
    args = parser.parse_args()
    try:
        result = verify(args.manifest, args.manifest_sha256, args.product_tree, args.qa_tree,
                        product_root=args.product_root, qa_root=args.qa_root,
                        server=args.server, fixture=args.fixture, dist=args.dist)
    except OSError:
        parser.exit(1, "Preflight rejected: cannot read explicit local input\n")
    except (ValueError, RecursionError):
        # Do not echo untrusted JSON text or a private path.
        parser.exit(1, "Preflight rejected: invalid manifest or byte/inventory mismatch\n")
    print(json.dumps(result, sort_keys=True))
    print("Prelaunch byte/tree check only; not a build attestation, execution or runtime acceptance.")


if __name__ == "__main__":
    main()
