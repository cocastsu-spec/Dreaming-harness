"""Owner enrollment: real private Embedded + Store + release WASM/Chromium.
Only controlled native menu notification, synthetic durable history setup,
wrong-window fault and one response transport loss are fixtures. Actual
provider execution, native chooser, original-cookie expiry and Windows NOT_RUN.
No environment credentials, raw enrollment IDs or tickets in report.
"""
import argparse
import hashlib
import json
import os
import re
import select
import stat
import subprocess
import sys
import tempfile
import time
from collections import Counter
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

DRIVER = "ui/tests/agent_enrollment.py"
BRIDGE_SOURCE = "crates/server/examples/agent_enrollment_preview.rs"
ORIGIN = "https://dreaming.localhost"
ENROLLMENT = "/api/v1/agent-enrollment"
NOTES = "/api/v1/project-notes"
KNOWLEDGE = "/api/v1/project-knowledge"
ARCHIVE = "/api/v1/chat/archive"
WORKSPACE = "/api/v1/workspace"
CHAT = "/api/v1/chat"
APPEARANCE = "/api/v1/local-appearance"
VIEW = {"width": 1320, "height": 900}
TIMEOUT = 8000
QUIET = 350
FRAME = 128 * 1024
OUTPUT = 2 * 1024 * 1024
MIB = 1024 * 1024
MANIFEST_LIMIT = 2 * MIB
SOURCE_LIMIT = 16 * MIB
ASSET_LIMIT = 32 * MIB
BINARY_LIMIT = 256 * MIB
# Qualified Chromium/ffprobe are independently supplied executable tools.
# Allow a finite larger Chromium binary; the reader streams, not retains.
TOOL_BINARY_LIMIT = 512 * MIB
VIDEO_LIMIT = 256 * MIB
ASSETS = {
    "/": ("index.html", "text/html; charset=utf-8"),
    "/app.css": ("app.css", "text/css; charset=utf-8"),
    "/boot.js": ("boot.js", "text/javascript; charset=utf-8"),
    "/dreaming_web.js": ("dreaming_web.js", "text/javascript; charset=utf-8"),
    "/dreaming_web_bg.wasm": ("dreaming_web_bg.wasm", "application/wasm"),
}
BRAND = "assets/dreaming-slp/icon-192x192.png"
ALLOW_HEADERS = {"x-dreaming-view", "origin", "host", "content-type", "sec-fetch-site"}
FORBIDDEN_HEADERS = {"cookie", "authorization", "proxy-authorization"}
PROJECT_ID = r"sha256:[0-9a-f]{64}"
TICKET = r"[0-9a-f]{64}"
HEX64 = r"[0-9a-f]{64}"
MARK = "dreaming:chat-readback"
FIRST, OTHER = "Enrollment fixture first", "Enrollment fixture other"
PRODUCT_PINS = {
    "assets/dreaming-slp/icon-192x192.png": "364e514d7acb72aa8cc95883f2042679de3191a9c8e1df40fee0800b1363983e",
    "crates/dreaming-web/src/browser.rs": "b96753bd641feb49d9bc4453ef8ce9ff6644e1fd686e3f9cfe0b1999197204c1",
    "crates/dreaming-web/src/browser/chatting.rs": "908f2474fc142b7166c2db2eae63658bf8ee80edf71c11f6aca72eed216063e8",
    "crates/dreaming-web/src/browser/chatting/archive.rs": "0ee30266a88a3b210804f0b5f3f1fd42af670c99f3df2203988105525436e1ac",
    "crates/dreaming-web/src/browser/chatting/pin.rs": "893378a02333a53106c065a992ead714d9a8bc2f1be719bbac7671e209e3b2ae",
    "crates/dreaming-web/src/browser/palette.rs": "f2d8e31d537fbb5e41dd339b68c3051d3b14e07583874cf1badc7ab1af3dea0c",
    "crates/dreaming-web/src/browser/rebind.rs": "b8fcff455492d43a2ac73e42500f9aee4b82927ee0e0716c8590638ae9ea3351",
    "crates/dreaming-web/src/browser/workspace.rs": "24db1baebb67021f7d2bc725d535f6fa75756801d35c243bb8041f5be6ac8202",
    "crates/dreaming-web/src/browser/workspace/agent_enrollment.rs": "37564796d372edad0e98a17a2e3d3f8fdc335c0d1a92f29b0094a7827e28d568",
    "crates/dreaming-web/src/browser/workspace/agent_enrollment/memory.rs": "6b7b789f548ba5f95cd140467cd096f05d223abae176f7053e6b4b2370047ff2",
    "crates/dreaming-web/src/browser/workspace/project_notes.rs": "53482c8fe336c57a54f68a8fcf7165908540e578ea6a727ee17b83957a55c2dd",
    "crates/dreaming-web/src/chat.rs": "49a34ae100a9ef482931b441e3e92e0b753aead8fe769a53f6363a9ae063e5e7",
    "crates/dreaming-web/src/palette_query.rs": "423e9e266f86739900458bd4a523788cf47c04be0641dbcc61fe623280b0d5d5",
    "crates/dreaming-web/src/view.rs": "b097a1a68144590a49732bfcbe2017ecf3cb801afab4044134596eca639ff4fc",
    "crates/dreaming-web/src/view/mission_handoff.rs": "339fb7b8e19e640d057906798675a0fed38542bd64beed7a9e151407829f751c",
    "crates/dreaming-web/src/view/runtime_activity.rs": "2c7a916463e9456fcf6f37972d327e4f5cd56c4dcb52e07957db9b0d3ebc9bbe",
    "crates/dreaming-web/src/view/workspace.rs": "0dca575e56fac905ef59053dc59872b0e1082466ddf1f310a54b495460c55412",
    "crates/dreaming-web/src/view/workspace/agent_enrollment.rs": "7814dbf9e378860dd2e439aad4fa825eae437ca5d08b928fec7b86287357fbbc",
    "crates/dreaming-web/src/view/workspace/agent_enrollment/memory.rs": "dd508ffbec832fb068d894a489fac47fd0991a47de10563a635f43db42237009",
    "crates/dreaming-web/src/view/workspace/project_notes.rs": "2b90a7ba93021070ca73d9774d20f2c0e81ef5903b1f5e0f5e8f91d49ce710eb",
    "crates/providers/src/process/codex/tip.rs": "9e1148662f33c2cc5a549a874178682006beced245d02939d03aa9adb3177351",
    "crates/server/src/embedded.rs": "16d8f3180f943059c74552fb80d79b89f3a4e149189e70c3d512cd4e54b4c9b3",
    "crates/server/src/embedded/owner_rules.rs": "85379db91f84f4c290b2ddfb63a0da3065b53e0aba23691e8fcf001379f59706",
    "crates/server/src/lib.rs": "f70941e64e95e4dece6070618ab69f9c874489fc2f02eaad0df692d3021527f6",
    "crates/server/src/native.rs": "d94460dd440da1970cd19ae68471efcb9bcdcff26a4fe4e8f958fdc2be50393d",
    "crates/server/src/native/agent_enrollment.rs": "c37083877659c03b5aac6114f87f28377911d7bae093cb37b7b419e473ab4775",
    "crates/server/src/native/agent_memory.rs": "a43e36c6da0662aeb0390520cf15c1a9d9f204d648b985cfb64d0ca3c10593cc",
    "crates/server/src/native/archive.rs": "314d228a1f11ce5a1bf55b551400e1b120dc84029e9701c20b3d655e05e98bc9",
    "crates/server/src/native/fork_draft.rs": "994db0cc5ef87c496138dc3afcad6c698d7c1f0691e3499d695f416dda4168cb",
    "crates/server/src/native/project_knowledge.rs": "708bd1abe58d0385b1ee0d20fd305dedbb513601bf3b7c4be47aead30da3fd35",
    "crates/server/src/native/project_notes.rs": "7f3dbae2db94da9b3d725ce233ae7ad0a5fa2d1c80e27b577675b3fa2967bfac",
    "crates/server/src/service.rs": "81eae16dec03d2882b9d8bd90b3f19f99a3d0136a5666dd30ecd2780bc2d08c8",
    "crates/server/src/service/worker.rs": "97954a9d788b51050e7d95da39148fe77254b15adcf917f935ec65e8ba0a5576",
    "crates/store/src/agent_enrollment.rs": "6c08b7bcc662bbe70dd9094eef36890f77b97291116b6ee9970a4d3021d40ed3",
    "crates/store/src/agent_enrollment/memory.rs": "184f3106b7db02439b4d293fcc6583d96a994af9d2dd37f25ad01b244f37f5fc",
    "crates/store/src/lib.rs": "411ad835abda073463d51d2daa1bcff19137947a8c36c31a7923cb89540847a5",
    "crates/store/src/project_notes.rs": "0e744f3ca28f82654b54c66460b8cc90ee668d8e1449cec62a7f168845903ae9",
    "crates/store/src/schema_guard.rs": "fe0b1dbdf5fff37b11ff829ee9b77f8f0cab1ca347143db19658133dc35f56f4",
    "crates/ui-contract/src/agent_enrollment.rs": "a3a30bfab0988a356568a4124b8943c23041f75ef20c6f1b5bf561b1f5e7ef06",
    "crates/ui-contract/src/agent_memory.rs": "f6362a830df03895214c24ca55737e7f54df1714473a44381dc8c5dd96898c24",
    "crates/ui-contract/src/lib.rs": "dcbec880d56a554cbaec6a5c11aa1ee743e1f0f2a27a192d466b739f0e987813",
    "crates/ui-contract/src/project_notes.rs": "99be18d3a829f9723ad500a56c94de27a7daaea3412a95af32bb9def0abc122e",
    "desktop/src/local.rs": "2e69ec1ad7501efcbd70a2f70b67d5bc0b044e7888f8308da427a40b3534f341",
    "desktop/src/shell.rs": "afdaa5b2114c92560f69492f0254669263f23872b79c9ef42500cb835fb00a52",
    "desktop/src/shell/navigation.rs": "e79637cc115afb68c31f0b6fdaca26571eb74fe2d1e4b1bfde0f0d128b4a42ec",
    "crates/dreaming-web/src/lib.rs": "5f0984a830c18c67e6dc8866e8e1fe102cc752390b579fefcb27f978deb525d7",
}
QA_REFS = {
    "ui/tests/browser.py": "7295a7bf7c7c6520dc2c81a9a231ae801119aaf9ba8beda4be4201cfb9279ada",
    "tools/qualification/browser_kit_preflight.py": "d11dbd12f12f1615c4f7ff158299363c9f1f575412007f45f5027bfe149626d6",
    "ui/tests/project_notes.py": "53688f8735935d5c8865e7469f38056da2bdd8ac1bc3c79ec09465c5879cdd47",
    "crates/server/examples/project_notes_preview.rs": "d3049cba4b19ed4f4f1cddd1999691314dc909b4219b327edc174340ff756b7f",
    "ui/tests/project_knowledge.py": "1970c20886aabdd84b37136b48723d7857e97707eee4163baf5219f9a7c6fbf1",
    "crates/server/examples/project_knowledge_preview.rs": "e9f1e31e8e4e850bb18869b95b937b14a9afc039e7f506fc5ef14604577587b7",
}
MAIN_CASES = (
    "home-private-marker-absent-and-real-denial",
    "external-no-selection-explicit-check-only",
    "owner-notes-dirty-keep-discard-before-enrollment",
    "actual-knowledge-pending-with-missing-busy-marker-blocks-manage",
    "eligible-review-cancel-confirm-held-and-exactly-one-enroll",
    "other-chat-owner-active-no-retarget-or-prior-label",
    "restart-stale-ticket-then-fresh-same-enrollment",
    "seeded-later-current-turn-still-selected-same-lifetime",
    "archive-restore-new-epoch-does-not-revive-selected-relation",
    "physical-other-project-empty-rejects-foreign-ticket",
    "owner-explicit-revoke-and-separate-new-lifetime",
    "restart-new-lifetime-persists",
)
LOST_CASES = (
    "actual-committed-enroll-response-lost-no-resend",
    "explicit-check-reconciles-once-old-mutation-conflicts",
    "actual-original-window-denial-scrubs-detached-enrollment",
)
REMOTE_CASE = "paired-browser-marker-absent-actual-route-refusal"
W2_CASE = "two-active-physical-project-enrollments-distinct-and-a-revoke-keeps-b"

class Unqualified(Exception):
    pass


class Oracle(Exception):
    pass


def require(ok, reason):
    if not ok:
        raise Unqualified(reason)


def check(ok, reason):
    if not ok:
        raise Oracle(reason)


def exact_executable(path, expected):
    pin, _ = stable_regular(path, TOOL_BINARY_LIMIT, executable=True)
    require(pin["sha256"] == expected, "qualified-executable-external-digest")
    return pin["sha256"]


def asset_identity(info):
    # Exclude only atime; a read may update it. Content and identity are
    # checked at two actual boundaries, not claimed continuously immutable.
    return (info.st_dev, info.st_ino, info.st_mode, info.st_size, info.st_nlink,
            info.st_mtime_ns, info.st_ctime_ns)


def open_asset_directory(path):
    # Explicit Linux absolute path; traverse each component without links.
    check(path.is_absolute() and path.parts[0] == "/" and ".." not in path.parts, "absolute-asset-directory")
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC
    fd = os.open("/", flags)
    try:
        for component in path.parts[1:]:
            child = os.open(component, flags, dir_fd=fd)
            os.close(fd)
            fd = child
        return fd
    except BaseException:
        os.close(fd)
        raise


def bounded_regular_at(parent, name, limit, keep=False, expected=None, executable=False):
    # No nonregular/FIFO/link substitution or growth beyond the exact
    # admitted size. Raw bytes, if retained, are the bytes just hashed.
    initial = os.stat(name, dir_fd=parent, follow_symlinks=False)
    check(stat.S_ISREG(initial.st_mode) and initial.st_nlink == 1
          and 0 < initial.st_size <= limit
          and not initial.st_mode & (stat.S_ISUID | stat.S_ISGID | stat.S_ISVTX), "ordinary-bounded-asset")
    if expected is not None:
        check(initial.st_size == expected["bytes"], "independent-file-size-pin")
        if "mode" in expected:
            mode = "100755" if initial.st_mode & stat.S_IXUSR else "100644"
            check(mode == expected["mode"] and (mode == "100755" or not initial.st_mode & 0o111),
                  "independent-source-mode-pin")
    if executable:
        check(initial.st_size >= 4 and initial.st_mode & stat.S_IXUSR, "qualified-owner-executable")
    fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC, dir_fd=parent)
    try:
        opened = os.fstat(fd)
        check(asset_identity(opened) == asset_identity(initial) and stat.S_ISREG(opened.st_mode),
              "asset-changed-before-read")
        digest = hashlib.sha256()
        parts = [] if keep else None
        count = 0
        prefix = b""
        while True:
            block = os.read(fd, min(MIB, opened.st_size + 1 - count))
            if not block:
                break
            count += len(block)
            check(count <= opened.st_size, "asset-grew-during-read")
            digest.update(block)
            if executable and len(prefix) < 4:
                prefix += block[:4 - len(prefix)]
            if keep:
                parts.append(block)
        final = os.fstat(fd)
        after = os.stat(name, dir_fd=parent, follow_symlinks=False)
        check(count == opened.st_size and asset_identity(initial) == asset_identity(opened)
              == asset_identity(final) == asset_identity(after), "asset-changed-during-read")
        value = digest.hexdigest()
        if executable:
            check(prefix == b"\x7fELF", "qualified-linux-elf-required")
        if expected is not None:
            check(value == expected["sha256"], "independent-file-digest-pin")
        return ({"bytes": count, "sha256": value, "mode": stat.S_IMODE(opened.st_mode),
                 "identity": asset_identity(opened)},
                b"".join(parts) if keep else None)
    finally:
        os.close(fd)


def stable_regular(path, limit, keep=False, expected=None, executable=False):
    fd = open_asset_directory(path.parent)
    try:
        before = asset_identity(os.fstat(fd))
        pin, raw = bounded_regular_at(fd, path.name, limit, keep, expected, executable)
        current = open_asset_directory(path.parent)
        try:
            check(before == asset_identity(os.fstat(fd)) == asset_identity(os.fstat(current))
                  and pin["identity"] == asset_identity(os.stat(path.name, dir_fd=current, follow_symlinks=False)),
                  "asset-parent-or-file-changed")
        finally:
            os.close(current)
        return pin, raw
    finally:
        os.close(fd)


def exact_asset_names(fd, expected):
    # Keep at most the five expected names; reject the first extra or
    # repeated entry instead of loading an arbitrarily large directory.
    seen = set()
    with os.scandir(fd) as entries:
        for entry in entries:
            check(entry.name in expected and entry.name not in seen, "unexpected-asset-entry")
            seen.add(entry.name)
    check(seen == expected, "missing-reviewed-asset-entry")


def exact_asset_directory(directory, keep=False):
    names = {filename for filename, _ in ASSETS.values()}
    fd = open_asset_directory(directory)
    try:
        before = asset_identity(os.fstat(fd))
        exact_asset_names(fd, names)
        files, raw = {}, {}
        for name in sorted(names):
            files[name], content = bounded_regular_at(fd, name, ASSET_LIMIT, keep)
            if keep:
                raw[name] = content
        current = open_asset_directory(directory)
        try:
            exact_asset_names(fd, names)
            exact_asset_names(current, names)
            check(before == asset_identity(os.fstat(fd)) == asset_identity(os.fstat(current))
                  and all(files[name]["identity"] == asset_identity(
                      os.stat(name, dir_fd=current, follow_symlinks=False)) for name in names),
                  "asset-directory-or-files-changed")
        finally:
            os.close(current)
        return {"directoryIdentity": before, "files": files}, raw
    finally:
        os.close(fd)


def content_pins(witness):
    return {name: {key: row[key] for key in ("bytes", "sha256", "mode")}
            for name, row in witness["files"].items()}


def reviewed_kit(args):
    # Read the actual independently SHA-pinned manifest before any legacy
    # source/binary reads. No self-pin, symlink or blocking special-file open.
    meta, raw = stable_regular(args.kit_manifest, MANIFEST_LIMIT, keep=True)
    require(meta["sha256"] == args.kit_sha256, "actual-reviewed-kit-manifest-bytes")
    reviewed = decode(raw)
    require(isinstance(reviewed, dict)
            and set(reviewed) == {"schema","kind","profile","product","qa","driver","server","fixture","assets"}
            and type(reviewed["schema"]) is int and reviewed["schema"] == 1
            and reviewed["driver"] == DRIVER and reviewed["kind"] == "dreaming-browser-kit-preflight"
            and reviewed["profile"] == "release", "reviewed-kit-manifest-scope")
    return reviewed


def selected_source_records(section, tree, names):
    # The existing whole-tree verifier checks every record and root. These
    # bounded selected records bind each separately read/used actual file
    # to that same independently pinned external manifest.
    require(isinstance(section, dict) and set(section) == {"tree","files"}
            and section["tree"] == tree and isinstance(section["files"], list)
            and 0 < len(section["files"]) <= 4096, "reviewed-source-section")
    found = {}
    for record in section["files"]:
        require(isinstance(record, dict) and isinstance(record.get("path"), str), "reviewed-source-record")
        path = record["path"]
        if path not in names:
            continue
        require(path not in found and set(record) == {"path","bytes","sha256","blob","mode"}
                and type(record["bytes"]) is int and 0 < record["bytes"] <= SOURCE_LIMIT
                and isinstance(record["sha256"], str) and re.fullmatch(HEX64, record["sha256"])
                and isinstance(record["blob"], str) and re.fullmatch(r"[0-9a-f]{40}", record["blob"])
                and record["mode"] in ("100644","100755"), "reviewed-selected-source-file-pin")
        found[path] = record
    require(set(found) == set(names), "complete-reviewed-selected-source-pins")
    return found


def verified_source(root, relative, record, fixed=None, keep=False):
    require(record["path"] == relative and (fixed is None or record["sha256"] == fixed),
            "independent-fixed-source-pin")
    return stable_regular(root / relative, SOURCE_LIMIT, keep=keep, expected=record)


def verified_binary(path, record):
    require(isinstance(record, dict) and set(record) == {"bytes","sha256"}
            and type(record["bytes"]) is int and 0 < record["bytes"] <= BINARY_LIMIT
            and isinstance(record["sha256"], str) and re.fullmatch(HEX64, record["sha256"]),
            "independent-kit-binary-pin")
    pin, _ = stable_regular(path, BINARY_LIMIT, expected=record, executable=True)
    return pin["sha256"]


def reviewed_asset_pins(reviewed):
    pins = reviewed["assets"]
    require(isinstance(pins, dict) and set(pins) == {name for name, _ in ASSETS.values()}
            and all(isinstance(pin, dict) and set(pin) == {"bytes", "sha256"}
                    and type(pin["bytes"]) is int and 0 < pin["bytes"] <= ASSET_LIMIT
                    and isinstance(pin["sha256"], str) and re.fullmatch(HEX64, pin["sha256"])
                    for pin in pins.values()), "reviewed-five-exact-asset-pins")
    return pins


def asset_bytes_pins(pins):
    return {name: {key: row[key] for key in ("bytes", "sha256")} for name, row in pins.items()}


def checked_capture(args, expected=None, keep=False):
    kit = reviewed_kit(args)
    reviewed = reviewed_asset_pins(kit)
    witness, contents = exact_asset_directory(args.dist, keep)
    pins = content_pins(witness)
    require(asset_bytes_pins(pins) == reviewed, "actual-five-assets-match-reviewed-manifest")
    brand_record = selected_source_records(kit["product"], args.revision, {BRAND})[BRAND]
    brand, brand_raw = verified_source(args.product_root, BRAND, brand_record, PRODUCT_PINS[BRAND], keep)
    brand = {key: brand[key] for key in ("bytes", "sha256", "mode")}
    require(brand["sha256"] == PRODUCT_PINS[BRAND], "actual-pinned-brand-bytes")
    if expected is not None:
        require(pins == expected["assetPins"] and brand == expected["brandPin"],
                "actual-captured-kit-bytes-and-modes")
    if keep:
        # Assert the very retained immutable bytes that fulfill browser
        # routes, not a second filesystem hash of a different instance.
        check(all(len(contents[name]) == reviewed[name]["bytes"]
                  and hashlib.sha256(contents[name]).hexdigest() == reviewed[name]["sha256"]
                  for name in reviewed)
              and len(brand_raw) == brand["bytes"]
              and hashlib.sha256(brand_raw).hexdigest() == PRODUCT_PINS[BRAND], "actual-in-memory-asset-bytes")
    return pins, brand, contents, brand_raw


def isolated(root):
    return {"PATH": "/usr/bin:/bin", "HOME": str(root), "TMPDIR": str(root),
            "XDG_CONFIG_HOME": str(root / "config"), "XDG_CACHE_HOME": str(root / "cache"),
            "LANG": "C.UTF-8", "LC_ALL": "C.UTF-8", "TZ": "UTC"}


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("server", "fixture", "dist", "chromium", "ffprobe", "out", "kit-manifest",
                 "product-root", "qa-root"):
        parser.add_argument("--" + name, required=True, type=Path)
    for name in ("revision", "qa-tree", "kit-sha256", "chromium-sha256", "ffprobe-sha256"):
        parser.add_argument("--" + name, required=True)
    parser.add_argument("--profile", choices=["release"], required=True)
    args = parser.parse_args()
    require(sys.platform.startswith("linux"), "linux-venue-required")
    for value in (args.revision, args.qa_tree):
        require(re.fullmatch(r"[0-9a-f]{40}", value) is not None, "expected-full-source-tree")
    for value in (args.kit_sha256, args.chromium_sha256, args.ffprobe_sha256):
        require(re.fullmatch(r"[0-9a-f]{64}", value) is not None, "expected-review-digest")
    for name in ("server", "fixture", "dist", "chromium", "ffprobe", "out", "kit_manifest",
                 "product_root", "qa_root"):
        require(getattr(args, name).is_absolute(), "absolute-private-path-required")
    require(not args.out.exists() and Path(__file__).resolve() == (args.qa_root / DRIVER).resolve(),
            "fresh-output-and-reviewed-driver-required")
    require(all(not args.out.resolve().is_relative_to(p.resolve())
                for p in (args.product_root, args.qa_root, args.dist)), "output-outside-kit")
    return args


def preflight(args):
    reviewed = reviewed_kit(args)
    product = selected_source_records(reviewed["product"], args.revision, set(PRODUCT_PINS))
    qa = selected_source_records(reviewed["qa"], args.qa_tree, set(QA_REFS) | {DRIVER, BRIDGE_SOURCE})
    for relative, expected in PRODUCT_PINS.items():
        verified_source(args.product_root, relative, product[relative], expected)
    for relative, expected in QA_REFS.items():
        verified_source(args.qa_root, relative, qa[relative], expected)
    require(args.fixture.name.replace("-", "_").startswith("agent_enrollment_preview"),
            "reviewed-private-enrollment-fixture-required")
    verifier = args.qa_root / "tools/qualification/browser_kit_preflight.py"
    with tempfile.TemporaryDirectory(prefix="enrollment-kit-") as temp:
        work = Path(temp)
        cmd = [sys.executable, "-I", str(verifier), str(args.kit_manifest),
               "--manifest-sha256", args.kit_sha256, "--product-tree", args.revision,
               "--qa-tree", args.qa_tree, "--product-root", str(args.product_root),
               "--qa-root", str(args.qa_root), "--server", str(args.server),
               "--fixture", str(args.fixture), "--dist", str(args.dist)]
        reply = subprocess.run(cmd, cwd=work, env=isolated(work), capture_output=True,
                               timeout=120, check=False)
    require(reply.returncode == 0 and not reply.stderr, "reviewed-kit-byte-check")
    lines = reply.stdout.decode("utf-8").splitlines()
    require(len(lines) == 2, "reviewed-kit-receipt-shape")
    result = json.loads(lines[0])
    require(result["productTree"] == args.revision and result["qaTree"] == args.qa_tree
            and result["driver"] == DRIVER and result["fixturePinned"] is True
            and result["assets"] == len(ASSETS), "reviewed-kit-receipt-scope")
    asset_pins, brand_pin, _, _ = checked_capture(args)
    server_sha = verified_binary(args.server, reviewed["server"])
    fixture_sha = verified_binary(args.fixture, reviewed["fixture"])
    bridge_source, _ = verified_source(args.qa_root, BRIDGE_SOURCE, qa[BRIDGE_SOURCE])
    driver_source, _ = verified_source(args.qa_root, DRIVER, qa[DRIVER])
    return {"byteOnlyPreflight": result, "kitSha256": args.kit_sha256,
            "productTree": args.revision, "qaTree": args.qa_tree,
            "fixtureSha256": fixture_sha, "serverSha256": server_sha,
            "fixtureSourceSha256": bridge_source["sha256"],
            "driverSha256": driver_source["sha256"],
            "chromiumSha256": exact_executable(args.chromium, args.chromium_sha256),
            "ffprobeSha256": exact_executable(args.ffprobe, args.ffprobe_sha256),
            "assetSha256": {name: row["sha256"] for name, row in asset_pins.items()},
            "brandSha256": brand_pin["sha256"],
            "assetPins": asset_pins, "brandPin": brand_pin}


def video_receipt(args, path, root):
    # Newly produced recording, not an externally pinned input. Qualify the
    # exact bounded regular generated file around the real decoding probe.
    before, _ = stable_regular(path, VIDEO_LIMIT)
    reply = subprocess.run([str(args.ffprobe), "-v", "error", "-count_frames",
                            "-show_entries", "stream=width,height,nb_read_frames",
                            "-of", "json", str(path)],
                           cwd=root, env=isolated(root), capture_output=True, timeout=35, check=True)
    streams = json.loads(reply.stdout).get("streams")
    check(not reply.stderr and isinstance(streams, list) and len(streams) == 1
          and set(streams[0]) == {"width", "height", "nb_read_frames"}
          and type(streams[0]["width"]) is int and type(streams[0]["height"]) is int
          and {k: streams[0][k] for k in VIEW} == VIEW and before["bytes"] > 0,
          "actual-video-stream-dimensions")
    count = streams[0]["nb_read_frames"]
    check((type(count) is int and count > 0) or
          (isinstance(count, str) and re.fullmatch(r"[1-9][0-9]*", count) is not None),
          "actual-decoded-video-required")
    after, _ = stable_regular(path, VIDEO_LIMIT)
    check(after == before, "actual-recording-changed-during-decoding")
    return {"file": path.name, "bytes": after["bytes"], "sha256": after["sha256"],
            "actualPixelDimensions": VIEW, "actualDecodedFrames": int(count),
            "clock": "Approximate host monotonic case offsets, not application latency."}


class Bridge:
    """One actual enrollment stdio fixture. No raw protocol data in logs."""
    def __init__(self, args, root):
        self.child = subprocess.Popen([str(args.fixture)], stdin=subprocess.PIPE,
                                      stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                      cwd=root, env=isolated(root), bufsize=0)
        # select() only promises some writable capacity. A blocking write
        # of the full frame could hang beyond the same bounded deadline.
        os.set_blocking(self.child.stdin.fileno(), False)
        self.closed = False
        self.buffer = bytearray()

    def call(self, message):
        raw = (json.dumps(message, ensure_ascii=False, separators=(",", ":")) + "\n").encode()
        check(len(raw) <= FRAME, "fixture-input-bound")
        deadline = time.monotonic() + 4.5
        fd = self.child.stdin.fileno()
        while raw:
            remaining = deadline - time.monotonic()
            check(remaining > 0 and bool(select.select([], [fd], [], remaining)[1]), "fixture-write-timeout")
            try:
                size = os.write(fd, raw)
            except BlockingIOError:
                continue  # same absolute deadline, unsent suffix only
            check(size > 0, "fixture-write-closed")
            raw = raw[size:]
        fd = self.child.stdout.fileno()
        while b"\n" not in self.buffer:
            remaining = deadline - time.monotonic()
            check(remaining > 0 and bool(select.select([fd], [], [], remaining)[0]), "fixture-read-timeout")
            chunk = os.read(fd, 65536)
            check(bool(chunk), "fixture-closed")
            self.buffer.extend(chunk)
            check(len(self.buffer) <= OUTPUT, "fixture-output-bound")
        row, _, rest = self.buffer.partition(b"\n")
        self.buffer = bytearray(rest)
        check(not self.buffer, "unexpected-second-fixture-reply")
        return json.loads(row)

    def finish(self):
        if self.closed:
            return
        self.closed = True
        self.child.stdin.close()
        try:
            code = self.child.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.child.kill()
            self.child.wait(timeout=5)
            raise Oracle("fixture-shutdown-timeout") from None
        finally:
            self.child.stdout.close()
        check(code == 0, "actual-fixture-unrelated-state-check-or-close-failed")


def scope_scripts(args):
    # Execute the exact fixed native shell notification JS, not fake user
    # clicks and not an OS picker. The fixture controller chooses A/B.
    reviewed = reviewed_kit(args)
    project_path, provider_path = "desktop/src/shell/navigation.rs", "desktop/src/shell.rs"
    records = selected_source_records(reviewed["product"], args.revision, {project_path, provider_path})
    _, project_raw = verified_source(args.product_root, project_path, records[project_path],
                                     PRODUCT_PINS[project_path], keep=True)
    _, provider_raw = verified_source(args.product_root, provider_path, records[provider_path],
                                      PRODUCT_PINS[provider_path], keep=True)
    project = project_raw.decode("utf-8")
    provider = provider_raw.decode("utf-8")
    p = re.search(r'const PREFLIGHT: &str = r#"(.*?)"#;', project, re.S)
    r = re.search(r'let preflight = r#"(\(\(\) => \{\s*window.dispatchEvent\(new Event\(\'dreaming:provider-preflight\'\)\);.*?)"#;', provider, re.S)
    check(p is not None and r is not None, "exact-native-notification-source")
    check("dreaming:project-cancel" in project and "dreaming:provider-cancel" in provider,
          "exact-native-cancel-source")
    return {"project": p.group(1), "provider": r.group(1)}


def recorder():
    start, rows = time.monotonic(), []
    def mark(case):
        rows.append({"id": case, "approxOffsetSeconds": round(time.monotonic() - start, 3),
                     "verdict": "PROVISIONAL"})
    return rows, mark



def decode(raw):
    def object_pairs(pairs):
        result = {}
        for key, value in pairs:
            check(key not in result, "duplicate-response-or-request-field")
            result[key] = value
        return result
    return json.loads(raw, object_pairs_hook=object_pairs)


def deny_no_exposure(reply):
    raw = reply["body"]
    check(isinstance(raw, str), "denial-body")
    if raw:
        result = decode(raw)
        check(isinstance(result, dict) and not ({"ticket", "enrollment", "inspection", "selection",
              "enrollmentEpoch", "stamp", "session", "body"} & set(result)), "private-denial-leaked-details")
    check(not any(s in raw for s in ("fixture-private-", "SYNTHETIC_OWNER_", "ag-v1-", "al-v1-")),
          "private-denial-leaked-witness")


def decimal(value):
    return isinstance(value, str) and re.fullmatch(r"0|[1-9][0-9]*", value) is not None


def selection_shape(value):
    return (isinstance(value, dict) and set(value) == {"threadId", "turnId", "archiveRevision"}
            and all(isinstance(value[k], str) and re.fullmatch(HEX64, value[k]) for k in ("threadId", "turnId"))
            and type(value["archiveRevision"]) is int and 0 <= value["archiveRevision"] <= 2**32-1)


def identity(value, epoch):
    check(isinstance(value, dict) and set(value) == {"agentId", "lifetimeId"}, "exact-enrollment-identity")
    for key, prefix in (("agentId", "ag-v1-"), ("lifetimeId", "al-v1-")):
        check(isinstance(value[key], str) and re.fullmatch(prefix + r"[0-9a-f]{16}-[0-9a-f]{64}", value[key])
              and int(value[key][6:22], 16) == epoch, "opaque-enrollment-identity-epoch")


def exact_query(q):
    check(isinstance(q, dict), "query-object")
    action = q.get("operation")
    fields = {"operation", "projectId", "expectedRevision"}
    fields |= {"selection"} if action == "inspect" else ({"selection", "ticket"} if action == "enroll" else {"enrollment", "ticket"})
    check(action in {"inspect", "enroll", "revoke"} and set(q) == fields
          and re.fullmatch(PROJECT_ID, q["projectId"]) and decimal(q["expectedRevision"]), "closed-enrollment-query")
    if action != "revoke":
        check((q["selection"] is None and action == "inspect") or selection_shape(q["selection"]), "exact-selection-shape")
    if action != "inspect":
        check(re.fullmatch(TICKET, q["ticket"]) is not None, "opaque-ticket-shape")
    if action == "revoke":
        identity(q["enrollment"], int(q["enrollment"]["agentId"][6:22], 16))
    return action


def body_of(reply):
    check(set(reply) == {"status", "content_type", "cache_control", "body"}
          and type(reply["status"]) is int and reply["cache_control"] == "no-store"
          and isinstance(reply["body"], str), "real-embedded-frame")
    if reply["status"] == 200:
        check(reply["content_type"] == "application/json", "real-embedded-json")
        value = decode(reply["body"])
        check(isinstance(value, dict), "reply-object")
        return value
    return None


def accepted(row, epoch, state=None, relation=None, selected=None, expected_id=None):
    q, r = row["query"], row["reply"]
    check(row["status"] == 200 and r is not None and r["operation"] == q["operation"]
          and r["projectId"] == q["projectId"] and r["revision"] == q["expectedRevision"]
          and r["enrollmentEpoch"] == str(epoch), "exact-actual-enrollment-reply")
    check(len(row["raw"].encode())<=4096 and not any(s in row["raw"] for s in ("fixture-private-", "SYNTHETIC_OWNER_", "SYNTHETIC_LATER_",
              "Enrollment fixture", "originTipDigest", '"stamp"', '"session"', '"physical"')),
          "enrollment-wire-private-witness-leak")
    fields = {"operation", "projectId", "revision", "enrollmentEpoch"}
    if q["operation"] == "inspect":
        check(set(r) == fields | {"selection", "inspection"} and r["selection"] == q["selection"] == selected,
              "actual-inspect-scope")
        i = r["inspection"]
        if state == "unavailable":
            check(i == {"state": state}, "actual-unavailable-with-no-ticket")
        elif state == "eligible":
            check(set(i) == {"state", "ticket"} and i["state"] == state and epoch % 2 == 0
                  and re.fullmatch(TICKET, i["ticket"]), "actual-eligible-ticket")
        else:
            check(set(i) == {"state", "relation", "ticket", "enrollment"} and i["state"] == state
                  and i["relation"] == relation and re.fullmatch(TICKET, i["ticket"]), "actual-active-relation")
            identity(i["enrollment"], epoch)
            if expected_id is not None:
                check(i["enrollment"] == expected_id, "same-active-enrollment")
        return i
    if q["operation"] == "enroll":
        check(set(r) == fields | {"selection", "enrollment", "ticket"} and r["selection"] == q["selection"] == selected,
              "actual-enroll-selection")
        identity(r["enrollment"], epoch)
    else:
        check(set(r) == fields | {"enrollment", "ticket"} and r["enrollment"] == q["enrollment"] == expected_id,
              "actual-revoke-identity")
        identity(r["enrollment"], epoch-1)
    check(r["ticket"] == q["ticket"], "consumed-ticket-echo")
    return r["enrollment"]


class Ledger:
    def __init__(self, page, bridge, args, pins):
        self.page, self.bridge = page, bridge
        captured, brand, raw, brand_raw = checked_capture(args, pins, keep=True)
        self.assets = {url: (raw[file], mime) for url, (file, mime) in ASSETS.items()}
        self.assets["/brand.png"] = (brand_raw, "image/png")
        self.captured_assets = {"fiveAssets": captured, "brand": brand, "sameReviewedCapturedBytes": True}
        self.home_refresh_pair = None
        self.issued, self.delivered, self.forwarded, self.failures, self.faults = [], [], [], [], []
        self.rows, self.probes, self.controls = [], [], []
        self.workspace = self.chat = None
        self.hold = self.held = self.abort = self.aborted = None
        page.on("request", self.on_request)
        page.on("response", lambda r: self.delivered.append((r.request, r.status)))
        page.on("requestfailed", lambda r: self.failures.append(r))
        page.on("pageerror", lambda _: self.faults.append("page-error"))
        page.route("**/*", self.route)

    def on_request(self, req):
        self.issued.append(req)
        u = urlsplit(req.url)
        if req.url != ORIGIN + u.path:
            self.faults.append("outside-or-query")

    def posts(self):
        return sum(r.method == "POST" for r in self.issued)

    def quiet(self, before, all_requests=False):
        self.page.wait_for_timeout(QUIET)
        check((len(self.issued) if all_requests else self.posts()) == before and not self.faults,
              "unexpected-operation-in-quiet-window")

    @staticmethod
    def fulfill(route, reply):
        headers = {"cache-control": reply["cache_control"]}
        if reply["content_type"] is not None:
            headers["content-type"] = reply["content_type"]
        route.fulfill(status=reply["status"], headers=headers, body=reply["body"].encode("utf-8"))

    def route(self, route):
        req = route.request
        began = time.monotonic()
        try:
            path = urlsplit(req.url).path
            check(req.url == ORIGIN + path, "outside-or-query")
            if req.method == "GET" and path in self.assets:
                data, mime = self.assets[path]
                self.forwarded.append((req, 200, "asset", "forwarded"))
                route.fulfill(status=200, body=data, content_type=mime)
                return
            check((req.method, path) in {("GET", WORKSPACE), ("GET", CHAT), ("GET", APPEARANCE),
                  ("POST", ENROLLMENT), ("POST", KNOWLEDGE), ("POST", NOTES), ("POST", ARCHIVE)},
                  "unexpected-actual-api-request")
            original = [(i["name"].lower(), i["value"]) for i in req.headers_array()]
            allowed = ALLOW_HEADERS | ({"x-dreaming-chat-prefix"} if path == CHAT and req.method == "GET" else set())
            headers = [(k, v) for k, v in original if k in allowed]
            h = dict(headers)
            check(len(h) == len(headers) and not FORBIDDEN_HEADERS.intersection(k for k, _ in original)
                  and h.get("x-dreaming-view") == "workspace" and (req.method != "POST" or
                  (h.get("origin") == ORIGIN and h.get("content-type") == "application/json")), "actual-browser-marker-headers")
            if path == CHAT and req.method == "GET":
                prefix = h.get("x-dreaming-chat-prefix", "")
                match = re.fullmatch(r"v2:(0|[1-9][0-9]*):sha256:[0-9A-Fa-f]{64}", prefix)
                check(len(prefix) <= 80 and (prefix == "v1" or re.fullmatch(r"sha256:[0-9A-Fa-f]{64}", prefix)
                      or (match and int(match[1])<=65535)), "actual-recognized-chat-prefix")
            raw = req.post_data or ""
            q = decode(raw) if req.method == "POST" else None
            op = exact_query(q) if path == ENROLLMENT else ("list-notes" if path == NOTES else
                 ("knowledge" if path == KNOWLEDGE else ("archive" if path == ARCHIVE else "read")))
            if q is not None:
                check(self.workspace is not None and q.get("projectId") == self.workspace["projectId"], "actual-current-project")
                if path in (NOTES, ENROLLMENT):
                    check(q["expectedRevision"] == str(self.workspace["revision"]), "exact-decimal-revision")
                if path == NOTES:
                    check(q == {"operation":"list","projectId":self.workspace["projectId"],
                                 "expectedRevision":str(self.workspace["revision"])}, "notes-list-only")
                if path == KNOWLEDGE:
                    check(q["expectedRevision"] == self.workspace["revision"] and set(q) == {"projectId", "expectedRevision", "offset"}
                          and q["offset"] == 0, "exact-readonly-knowledge-list")
            reply = self.bridge.call({"op":"request", "method":req.method, "path":path, "headers":headers, "body":raw})
            value = body_of(reply)
            if path == WORKSPACE:
                check(value is not None and re.fullmatch(PROJECT_ID, value["projectId"]), "real-workspace")
                # This fixture selects C1c-only hosts, never opting in to C2.
                # All actual accepted private Workspace replies omit its marker.
                check("agentMemoryV1" not in value, "enrollment-only-fixture-memory-marker-absent")
                self.workspace = value
            elif path == CHAT:
                check(value is not None and value["projectId"] == self.workspace["projectId"]
                      and isinstance(value["threads"], list) and len(value["threads"]) == 2, "real-bounded-chat")
                self.chat = value
            elif path == APPEARANCE:
                check(reply["status"] == 403, "real-embedded-appearance-fallback")
            row = None
            if q is not None:
                row = {"op":op,"status":reply["status"],"query":q,"reply":value,"raw":reply["body"],"delivery":"forwarded"}
                self.rows.append(row)
                if path == ENROLLMENT and reply["status"] != 200:
                    deny_no_exposure(reply)
                if self.hold == op:
                    self.hold = None
                    check(reply["status"] == 200 and self.held is None, "real-host-response-hold")
                    row["delivery"] = "held"
                    self.held = (route, reply, row, began)
                    return
                if self.abort == op:
                    self.abort = None
                    check(reply["status"] == 200 and self.aborted is None, "real-committed-response-abort")
                    row["delivery"] = "aborted-after-actual-200"
                    self.aborted = req
                    self.forwarded.append((req, 200, op, row["delivery"]))
                    route.abort("failed")
                    return
            self.forwarded.append((req, reply["status"], op, "forwarded"))
            self.fulfill(route, reply)
        except Exception:
            self.faults.append("actual-route-or-oracle-failure")
            try:
                route.abort("failed")
            except Exception:
                pass

    def release(self):
        check(self.held is not None, "missing-actual-held-response")
        route, reply, row, started = self.held
        self.held = None
        row["delivery"] = "held-then-forwarded"
        self.forwarded.append((route.request, reply["status"], row["op"], row["delivery"]))
        self.fulfill(route, reply)
        check(time.monotonic() - started < 8.0, "actual-response-hold-exceeded-deadline")

    def native_probe(self, q, expected):
        # Separate test-controller explicit probe, NOT a browser gesture or
        # another renderer operation. Actual Embedded uses its own cookie.
        op = exact_query(q)
        reply = self.bridge.call({"op":"request","method":"POST","path":ENROLLMENT,
            "headers":[["x-dreaming-view","workspace"],["origin",ORIGIN],["content-type","application/json"]],
            "body":json.dumps(q,separators=(",",":"))})
        check(reply["status"] == expected != 200 and body_of(reply) is None, "actual-native-probe-status")
        deny_no_exposure(reply)
        self.probes.append((op, expected))

    def control(self, value, expected):
        check(self.bridge.call(value) == expected, "actual-fixture-control")
        self.controls.append(value["op"])

    def final(self, expected_rows, expected_probes, expected_controls, lost=False):
        # Every observed request, even during context teardown, must have
        # exactly one matching route and either actual response or the one
        # named abort after host commit. Nothing is silently subtracted.
        check(not self.faults and self.hold is None and self.held is None and self.abort is None,
              "final-route-faults-or-unsettled")
        check(len(self.forwarded) == len(self.issued) and len(self.failures) == int(lost)
              and (not lost or self.failures[0] == self.aborted)
              and len(self.delivered) == len(self.issued)-int(lost), "final-observed-route-response-counts")
        for req in self.issued:
            f = [r for r in self.forwarded if r[0] == req]
            d = [status for origin, status in self.delivered if origin == req]
            check(len(f) == 1 and (not d if lost and req == self.aborted else d == [f[0][1]]), "exact-per-request-final-receipt")
        check([(r["op"],r["status"],r["delivery"]) for r in self.rows] == expected_rows
              and self.probes == expected_probes and self.controls == expected_controls
              and self.posts() == len(self.rows), "final-exact-explicit-operation-ledger")
        check((self.home_refresh_pair is not None) == (not lost), "expected-home-post-denial-refresh-only-main")
        if self.home_refresh_pair is not None:
            check([(req.method, req.url) for req in self.home_refresh_pair] ==
                  [("GET", ORIGIN + WORKSPACE), ("GET", ORIGIN + CHAT)]
                  and all(req in self.issued and (req, 200) in self.delivered for req in self.home_refresh_pair),
                  "final-home-post-denial-exact-delivered-refresh-pair")
        return {"browserOperations":[{ "operation":r["op"], "actualEmbeddedStatus":r["status"],"delivery":r["delivery"]} for r in self.rows],
                "nativeExplicitProbes":[{"operation":o,"status":s} for o,s in self.probes],
                "fixedFixtureControls":self.controls,
                "actualObservedRequests":dict(Counter(r.method+" "+urlsplit(r.url).path for r in self.issued)),
                "actualResponses":len(self.delivered),"intentionalCommittedResponseAbort":int(lost),
                "finalAfterContextClose":True,
                "actualCapturedAssets":self.captured_assets,
                "homePostDenialRefresh":([{"method":"GET","path":WORKSPACE,"status":200},
                                            {"method":"GET","path":CHAT,"status":200}]
                                           if self.home_refresh_pair is not None else [])}


def ctl(dialog, name): return dialog.locator("#agent-enrollment-"+name)


def notes(dialog, name): return dialog.locator("#project-notes-"+name)


def mark_time(page):
    # Actual browser.rs::mark clears the previous named mark. Compare the
    # last startTime within the same page; this is a local renderer edge,
    # NOT a wire receipt or provider-message latency.
    return page.evaluate("name => performance.getEntriesByName(name).at(-1)?.startTime ?? -1", MARK)


def actual_chat_readback(page, ledger, action):
    prior = mark_time(page)
    issued_before = len(ledger.issued)
    with page.expect_response(lambda r:r.url==ORIGIN+CHAT and r.request.method=="GET") as response:
        action()
    actual = response.value
    check(actual.status==200 and actual.request in ledger.issued[issued_before:]
          and any(req==actual.request and status==200 and delivery=="forwarded"
                  for req,status,_,delivery in ledger.forwarded), "actual-new-accepted-chat-get-required")
    page.wait_for_function("([name,t]) => (performance.getEntriesByName(name).at(-1)?.startTime ?? -1) > t",
                           arg=[MARK,prior])
    page.wait_for_timeout(QUIET)
    check(any(req==actual.request and status==200 for req,status in ledger.delivered) and not ledger.faults,
          "actual-chat-get-delivered")
    expect(page.locator("#chat-error")).to_have_text("")
    expect(page.locator("#chat-pending")).to_have_text("")


def load(page, ledger, initial=False):
    ledger.workspace = ledger.chat = None
    if initial: page.goto(ORIGIN+"/", wait_until="domcontentloaded")
    else: page.reload(wait_until="domcontentloaded")
    expect(page.locator("#project-actions")).to_be_visible()
    expect(page.locator("#token")).to_have_count(0)
    page.wait_for_function("name => (performance.getEntriesByName(name).at(-1)?.startTime ?? -1) >= 0", arg=MARK)
    page.wait_for_timeout(QUIET)
    check(ledger.workspace is not None and ledger.chat is not None and not ledger.faults, "actual-accepted-initial-readback")
    return ledger.workspace


def choose(page, ledger, name, thread, turn, archived=False):
    row = page.locator(f'#chat-list button[data-action="chat.open"][data-id="{thread}"]')
    if archived:
        toggle = page.locator("#chat-archive-toggle")
        if toggle.get_attribute("aria-expanded") != "true": toggle.click()
    actual_chat_readback(page,ledger,row.click)
    expect(page.locator("#mission-title")).to_have_text(name)
    expect(row).to_have_attribute("aria-current", "true")
    check(any(t["id"]==thread and t["turnId"]==turn and t["status"]=="completed"
              and t["archived"] is archived for t in ledger.chat["threads"]), "actual-selected-current-turn-readback")


def popup(page, ledger, present=True):
    before = ledger.posts()
    page.locator("#project-actions").click()
    dialog = page.get_by_role("dialog",name="Project actions",exact=True)
    expect(dialog).to_be_visible()
    if present:
        expect(ctl(dialog,"open")).to_be_enabled()
        expect(ctl(dialog,"panel")).to_be_hidden()
    else:
        expect(ctl(dialog,"entry")).to_have_count(0)
        expect(ctl(dialog,"panel")).to_have_count(0)
        expect(dialog.locator("#project-notes")).to_have_count(0)
    # C2c's actual optional mount slots are not actionable controls in
    # this C1c-only host (Home or external), even though product code exists.
    expect(dialog.locator("#agent-memory-open")).to_have_count(0)
    expect(dialog.locator("#agent-memory-panel")).to_have_count(0)
    ledger.quiet(before)
    return dialog


def covered_attributes(dialog):
    # Read actual exact siblings and original attributes; no synthetic click.
    return dialog.evaluate("d => Array.from(d.children).filter(e=>!e.matches('.title,#workspace-path,#agent-enrollment-panel')).map(e=>[e,e.getAttribute('hidden'),e.getAttribute('inert')]).map(([e,h,i])=>[e.id||e.className||e.tagName,h,i])")


def enter(dialog, ledger):
    before = ledger.posts()
    ctl(dialog,"open").click()
    expect(ctl(dialog,"panel")).to_be_visible()
    expect(ctl(dialog,"check")).to_be_focused()
    expect(ctl(dialog,"status")).to_contain_text("Choose Check enrollment")
    expect(dialog.locator("#project-notes")).to_be_hidden()
    expect(dialog.locator("section[aria-labelledby='project-knowledge-title']")).to_be_hidden()
    check(dialog.locator("#project-notes").evaluate("e=>e.hasAttribute('inert')") and
          dialog.locator("section[aria-labelledby='project-knowledge-title']").evaluate("e=>e.hasAttribute('inert')"), "real-covered-inert-siblings")
    ledger.quiet(before)


def close(dialog):
    dialog.get_by_role("button",name="Close project actions").click()
    expect(dialog).to_have_count(0)


def back(dialog, ledger, old):
    before = ledger.posts()
    ctl(dialog,"back").click()
    expect(ctl(dialog,"panel")).to_be_hidden()
    expect(ctl(dialog,"open")).to_be_focused()
    check(covered_attributes(dialog) == old, "exact-sibling-attributes-after-back")
    ledger.quiet(before)
    close(dialog)


def no_panel_ids(dialog, rows):
    raw_values = []
    for r in rows:
        v = r["reply"]
        if v is None or r["op"] not in {"inspect","revoke","enroll"}: continue
        item = v.get("inspection",v)
        for raw in [item.get("ticket"),*item.get("enrollment",{}).values()]:
            if isinstance(raw,str):raw_values.append(raw)
    check(dialog.evaluate("(d,values)=>values.every(v=>!d.ownerDocument.documentElement.outerHTML.includes(v))",raw_values),"opaque-enrollment-value-in-dom")


def action(page, ledger, path, op, click, status=200):
    n=len(ledger.rows)
    with page.expect_response(lambda r:r.url==ORIGIN+path and r.request.method=="POST") as response: click()
    check(response.value.status==status and len(ledger.rows)==n+1 and ledger.rows[-1]["op"]==op,
          "one-deliberate-actual-post")
    return ledger.rows[-1]


def inspect(page, ledger, dialog, epoch, state, selected=None, relation=None, same=None):
    row=action(page,ledger,ENROLLMENT,"inspect",ctl(dialog,"check").click)
    result=accepted(row,epoch,state,relation,selected,same)
    expect(ctl(dialog,"epoch")).to_have_text(f"Enrollment revision {epoch} · owner-local record")
    expected={"eligible":"eligible for enrollment" if epoch==0 else "eligible for a new enrollment",
              "unavailable":"No eligible selected conversation" if epoch==0 else "prior lifetime was retired",
              "enrolled":"belongs to the selected conversation" if relation=="selected" else "not verified for the selected conversation"}[state]
    expect(ctl(dialog,"status")).to_contain_text(expected)
    if state == "eligible": expect(ctl(dialog,"review-enroll")).to_be_enabled()
    else: expect(ctl(dialog,"review-enroll")).to_be_disabled()
    if state == "enrolled": expect(ctl(dialog,"review-revoke")).to_be_enabled()
    else: expect(ctl(dialog,"review-revoke")).to_be_disabled()
    # Even an active checked C1 enrollment must not mount C2 controls
    # without this actual host's independent affirmative memory marker.
    expect(dialog.locator("#agent-memory-open")).to_have_count(0)
    expect(dialog.locator("#agent-memory-panel")).to_have_count(0)
    no_panel_ids(dialog,ledger.rows)
    return result


def review(dialog,ledger,kind):
    before=ledger.posts()
    ctl(dialog,"review-"+kind).click()
    expect(ctl(dialog,"confirm")).to_be_visible()
    expect(ctl(dialog,"confirm-cancel")).to_be_focused()
    expect(ctl(dialog,"confirm-action")).to_have_text("Enroll conversation" if kind=="enroll" else "Revoke enrollment")
    no_panel_ids(dialog,ledger.rows)
    ledger.quiet(before)


def blocked(page, ledger, dialog, scripts, pending):
    before=ledger.posts()
    for kind in ("project","provider"):
        check(page.evaluate(scripts[kind])=="blocked", "actual-current-native-preflight-blocked")
        expect(dialog).to_be_visible()
        expect(ctl(dialog,"status")).to_contain_text("Wait for enrollment to settle" if pending else "Cancel the enrollment review")
        check(not page.locator("#app").evaluate("e=>e.hasAttribute('inert')"), "blocked-preflight-inert-root")
        page.evaluate(f"window.dispatchEvent(new Event('dreaming:{kind}-cancel'))")
    dialog.get_by_role("button",name="Close project actions").click()
    expect(dialog).to_be_visible()
    page.keyboard.press("Escape")
    expect(dialog).to_be_visible()
    check(ledger.posts()==before,"blocked-close-preflight-extra-operation")


def switch(page, ledger, scripts, key):
    check(page.evaluate(scripts["project"])=="eligible", "actual-clean-native-switch-preflight")
    ledger.control({"op":"select","project":key},{"selected":key,"unrelated_state_verified":True})
    return load(page, ledger)


def restart(page, ledger, key):
    ledger.control({"op":"restart"},{"restarted":key,"same_physical_object":True,"unrelated_state_verified":True})
    return load(page,ledger)


def advance(page, ledger):
    ledger.control({"op":"advance_fixed_turn"},{"advanced":"synthetic-settled-turn","same_physical_object":True,"unrelated_state_verified":True})
    return load(page,ledger)


def selection(thread,turn,archive): return {"threadId":thread*64,"turnId":turn*64,"archiveRevision":archive}


def mutation_query(project, kind, value, ticket):
    return {"operation":kind,"projectId":project,"expectedRevision":"0","ticket":ticket,
            ("selection" if kind=="enroll" else "enrollment"):value}


def wait_hold(page, ledger, count):
    deadline=time.monotonic()+3
    while ledger.held is None and time.monotonic()<deadline:page.wait_for_timeout(20)
    check(ledger.held is not None and len(ledger.rows)==count+1,"actual-single-held-response")


def archive(page, ledger, archived, thread, turn, old):
    button=page.get_by_role("button",name="Archive chat" if archived else "Restore chat",exact=True)
    expect(button).to_be_visible()
    r=action(page,ledger,ARCHIVE,"archive",button.click)
    check(r["query"]=={"projectId":ledger.workspace["projectId"],"threadId":thread*64,"turnId":turn*64,
              "titleRevision":0,"pinRevision":0,"archiveRevision":old,"archived":archived}
          and r["reply"]=={**r["query"],"archiveRevision":old+1},"real-archive-receipt")
    # Actual archive command does not move/delete history. Readback may
    # remount the selection; explicitly choose the exact real visible row.
    if archived:
        toggle=page.locator("#chat-archive-toggle")
        if toggle.get_attribute("aria-expanded")!="true":toggle.click()
    page.locator(f'#chat-list button[data-id="{thread*64}"][data-archived]' if archived else
                 f'#chat-list button[data-id="{thread*64}"]:not([data-archived])').wait_for()
    choose(page,ledger,FIRST,thread*64,turn*64,archived)
    check(any(t["id"]==thread*64 and t["turnId"]==turn*64 and t["archiveRevision"]==old+1
              and t["archived"] is archived for t in ledger.chat["threads"]),"actual-accepted-archive-epoch-readback")


def refresh_home_after_denial(page, ledger, home):
    # Real existing single Workspace refresh action. On this idle desktop
    # the source also requests Chat refresh; neither is a fabricated probe.
    # A marker alone is only a renderer edge and cannot prove acceptance.
    check(ledger.home_refresh_pair is None, "single-home-post-denial-refresh")
    def chat_scope(snapshot):
        return (snapshot["projectId"], snapshot.get("selectedThreadId"),
                [(t["id"], t["turnId"], t["archiveRevision"], t["archived"], t["status"])
                 for t in snapshot["threads"]])
    before_chat = chat_scope(ledger.chat)
    before_selected = page.locator('#chat-list button[aria-current=true]').evaluate_all(
        "rows=>rows.map(e=>e.getAttribute('data-id'))")
    before_feed = page.locator("#feed").get_attribute("data-draft")
    expect(page.locator("#busy")).to_have_text("")
    expect(page.locator("#chat-pending")).to_have_text("")
    expect(page.locator("#chat-error")).to_have_text("")
    ledger.quiet(len(ledger.issued),all_requests=True)
    check(len(ledger.issued) == len(ledger.forwarded) == len(ledger.delivered)
          and not ledger.failures and ledger.held is None and ledger.abort is None,
          "settled-home-refresh-precondition")
    start = len(ledger.issued)
    before_workspace_mark = page.evaluate(
        "() => performance.getEntriesByName('dreaming:readback-dom').at(-1)?.startTime ?? -1")
    before_chat_mark = mark_time(page)
    check(before_workspace_mark >= 0 and before_chat_mark >= 0, "existing-home-render-marks-precondition")
    button = page.get_by_role("button",name="Refresh workspace",exact=True)
    expect(button).to_be_visible()
    with page.expect_response(lambda r:r.url==ORIGIN+CHAT and r.request.method=="GET") as refreshed_chat:
        with page.expect_response(lambda r:r.url==ORIGIN+WORKSPACE and r.request.method=="GET") as refreshed_workspace:
            button.click()
    wr, cr = refreshed_workspace.value, refreshed_chat.value
    page.wait_for_function(
        "([w,c]) => (performance.getEntriesByName('dreaming:readback-dom').at(-1)?.startTime ?? -1)>w && "
        "(performance.getEntriesByName('dreaming:chat-readback').at(-1)?.startTime ?? -1)>c",
        arg=[before_workspace_mark,before_chat_mark])
    expect(page.locator("#busy")).to_have_text("")
    expect(page.locator("#chat-pending")).to_have_text("")
    expect(page.locator("#chat-error")).to_have_text("")
    page.wait_for_timeout(QUIET)
    pair=(wr.request,cr.request)
    check(wr.status==cr.status==200 and ledger.issued[start:]==list(pair)
          and all((req,200) in ledger.delivered and
                  [(status,delivery) for q,status,_,delivery in ledger.forwarded if q==req]==[(200,"forwarded")]
                  for req in pair) and not ledger.faults,
          "actual-exact-home-workspace-and-follow-on-chat-get-pair")
    fresh=wr.json(); fresh_chat=cr.json()
    check(isinstance(fresh,dict) and fresh==ledger.workspace and fresh["projectId"]==home["projectId"]
          and fresh["revision"]==home["revision"] and fresh["projectPath"]==home["projectPath"]
          and all(key not in fresh for key in ("agentEnrollmentV1","projectNotesV1","agentMemoryV1"))
          and fresh_chat==ledger.chat and chat_scope(fresh_chat)==before_chat
          and fresh_chat["projectId"]==home["projectId"], "post-denial-accepted-same-home-scope-no-markers")
    check(page.locator('#chat-list button[aria-current=true]').evaluate_all(
              "rows=>rows.map(e=>e.getAttribute('data-id'))")==before_selected
          and page.locator("#feed").get_attribute("data-draft")==before_feed,
          "post-denial-current-home-chat-view")
    dialog=popup(page,ledger,False)
    expect(dialog.locator("#workspace-path")).to_have_text(fresh["projectPath"])
    close(dialog)
    ledger.quiet(start+2,all_requests=True)
    ledger.home_refresh_pair=pair


def main_journey(page,ledger,scripts,mark):
    home=load(page,ledger,initial=True)
    check("agentEnrollmentV1" not in home and "projectNotesV1" not in home,"home-marker-absent")
    dialog=popup(page,ledger,False);close(dialog)
    ledger.native_probe({"operation":"inspect","projectId":home["projectId"],"expectedRevision":"0","selection":None},403)
    refresh_home_after_denial(page,ledger,home)
    mark(MAIN_CASES[0])
    a=switch(page,ledger,scripts,"a"); project=a["projectId"]
    check(a.get("agentEnrollmentV1") is True and a.get("projectNotesV1") is True and project!=home["projectId"],"external-real-authorized-marker")
    # No existing selected conversation: explicit New conversation navigation,
    # no Send. The actual Inspect must carry null, not a guessed old selection.
    actual_chat_readback(page,ledger,page.locator('nav button[data-action="chat.new"]').click)
    expect(page.locator("#feed[data-draft=true]")).to_be_visible()
    expect(page.locator('#chat-list button[aria-current=true]')).to_have_count(0)
    dialog=popup(page,ledger);old=covered_attributes(dialog);enter(dialog,ledger)
    inspect(page,ledger,dialog,0,"unavailable",None);back(dialog,ledger,old);mark(MAIN_CASES[1])
    choose(page,ledger,FIRST,"a"*64,"b"*64)
    first=selection("a","b",4); other=selection("c","d",8)
    dialog=popup(page,ledger);old=covered_attributes(dialog)
    n=action(page,ledger,NOTES,"list-notes",notes(dialog,"list").click)
    check(n["reply"]["notes"]==[] and n["reply"]["noteRevision"]=="0","actual-notes-list-empty")
    field=notes(dialog,"draft");expect(field).to_be_enabled();field.click();page.keyboard.insert_text("Giữ nội dung chưa lưu 🧪")
    page.keyboard.press("Control+Home")
    for _ in range(6):page.keyboard.press("ArrowRight")
    page.keyboard.press("Shift+ArrowLeft");page.keyboard.press("Shift+ArrowLeft")
    caret=field.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]")
    body=field.input_value();check(caret==[4,6,"backward"],"actual-backward-draft-selection")
    before=ledger.posts();ctl(dialog,"open").click();expect(notes(dialog,"discard")).to_be_visible();expect(ctl(dialog,"panel")).to_be_hidden()
    notes(dialog,"keep").click();expect(field).to_have_value(body)
    check(field.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]")==caret,"notes-keep-caret")
    ctl(dialog,"open").click();expect(notes(dialog,"discard")).to_be_visible();notes(dialog,"discard-action").click()
    expect(field).to_have_value("");expect(ctl(dialog,"panel")).to_be_hidden();ledger.quiet(before);mark(MAIN_CASES[2])
    # Actual Knowledge POST's genuine response is held before renderer
    # delivery. Remove just the old display marker as a named fault; no fake
    # test signal, click, response, or hidden control dispatch. Actual Rc must
    # still block the real trusted Manage gesture until response settles.
    k=dialog.locator("#project-knowledge-results");ledger.hold="knowledge";n=len(ledger.rows)
    with page.expect_request(lambda r:r.url==ORIGIN+KNOWLEDGE):dialog.locator("#project-knowledge-list").click()
    wait_hold(page,ledger,n)
    try:
        expect(k).to_have_attribute("aria-busy","true")
        k.evaluate("e=>e.removeAttribute('aria-busy')")
        check(k.evaluate("e=>e.isConnected&&!e.hasAttribute('aria-busy')"),"named-knowledge-display-marker-fault")
        before=ledger.posts();ctl(dialog,"open").click();expect(ctl(dialog,"entry-status")).to_contain_text("Wait for Project knowledge")
        expect(ctl(dialog,"panel")).to_be_hidden();expect(dialog.locator("#project-notes")).to_be_visible();ledger.quiet(before)
    finally:ledger.release()
    expect(dialog.locator("#project-knowledge-list")).not_to_have_attribute("aria-disabled","true")
    enter(dialog,ledger);mark(MAIN_CASES[3]); eligible=inspect(page,ledger,dialog,0,"eligible",first)
    review(dialog,ledger,"enroll");blocked(page,ledger,dialog,scripts,False)
    before=ledger.posts();ctl(dialog,"confirm-cancel").click();expect(ctl(dialog,"confirm")).to_be_hidden()
    expect(ctl(dialog,"review-enroll")).to_be_enabled();ledger.quiet(before)
    review(dialog,ledger,"enroll");ledger.hold="enroll";n=len(ledger.rows)
    with page.expect_request(lambda r:r.url==ORIGIN+ENROLLMENT):ctl(dialog,"confirm-action").click()
    wait_hold(page,ledger,n)
    try:
        expect(ctl(dialog,"panel")).to_have_attribute("aria-busy","true")
        expect(ctl(dialog,"check")).to_be_disabled();expect(ctl(dialog,"back")).to_be_disabled()
        blocked(page,ledger,dialog,scripts,True)
        no_panel_ids(dialog,ledger.rows)
    finally:ledger.release()
    expect(ctl(dialog,"status")).to_contain_text("Enrollment confirmed")
    row=ledger.rows[-1];enrolled=accepted(row,1,selected=first);no_panel_ids(dialog,ledger.rows)
    check(row["query"]["ticket"]==eligible["ticket"],"actual-confirmed-eligible-ticket")
    ledger.native_probe(row["query"],409)
    active=inspect(page,ledger,dialog,1,"enrolled",first,"selected",enrolled)
    back(dialog,ledger,old);mark(MAIN_CASES[4])
    choose(page,ledger,OTHER,"c"*64,"d"*64)
    dialog=popup(page,ledger);old=covered_attributes(dialog);enter(dialog,ledger)
    elsewhere=inspect(page,ledger,dialog,1,"enrolled",other,"otherOrUnavailable",enrolled)
    check(FIRST not in ctl(dialog,"panel").inner_text(),"no-prior-enrolled-chat-label-in-other-context")
    old_revoke=mutation_query(project,"revoke",enrolled,elsewhere["ticket"])
    back(dialog,ledger,old);mark(MAIN_CASES[5])
    current=restart(page,ledger,"a");check(current["projectId"]==project and current.get("agentEnrollmentV1") is True,"real-reopen-a")
    ledger.native_probe(old_revoke,409)
    choose(page,ledger,FIRST,"a"*64,"b"*64);dialog=popup(page,ledger);old=covered_attributes(dialog);enter(dialog,ledger)
    inspect(page,ledger,dialog,1,"enrolled",first,"selected",enrolled);back(dialog,ledger,old);mark(MAIN_CASES[6])
    current=advance(page,ledger);check(current["projectId"]==project,"later-synthetic-same-project")
    choose(page,ledger,FIRST,"a"*64,"e"*64);later=selection("a","e",4)
    dialog=popup(page,ledger);old=covered_attributes(dialog);enter(dialog,ledger)
    inspect(page,ledger,dialog,1,"enrolled",later,"selected",enrolled);back(dialog,ledger,old);mark(MAIN_CASES[7])
    archive(page,ledger,True,"a","e",4)
    dialog=popup(page,ledger);old=covered_attributes(dialog);enter(dialog,ledger)
    inspect(page,ledger,dialog,1,"enrolled",None,"otherOrUnavailable",enrolled);back(dialog,ledger,old)
    archive(page,ledger,False,"a","e",5);restored=selection("a","e",6)
    dialog=popup(page,ledger);old=covered_attributes(dialog);enter(dialog,ledger)
    active=inspect(page,ledger,dialog,1,"enrolled",restored,"otherOrUnavailable",enrolled)
    foreign_ticket=active["ticket"];back(dialog,ledger,old);mark(MAIN_CASES[8])
    b=switch(page,ledger,scripts,"b");check(b["projectId"] not in (project,home["projectId"]) and b.get("agentEnrollmentV1") is True,"independent-b")
    choose(page,ledger,FIRST,"5"*64,"6"*64);b_first=selection("5","6",4)
    dialog=popup(page,ledger);old=covered_attributes(dialog);enter(dialog,ledger)
    b_initial=inspect(page,ledger,dialog,0,"eligible",b_first)
    ledger.native_probe(mutation_query(b["projectId"],"revoke",enrolled,foreign_ticket),409)
    # A rejection alone is not proof B stayed unmodified. Require the next
    # explicit trusted Check to read the same B selection, zero epoch and
    # a fresh Eligible purpose, with no adopted A identity.
    b_after=inspect(page,ledger,dialog,0,"eligible",b_first)
    check(b_after["ticket"]!=b_initial["ticket"] and "enrollment" not in b_after,"actual-b-still-empty-after-foreign-rejection")
    back(dialog,ledger,old);returned=switch(page,ledger,scripts,"a");check(returned["projectId"]==project,"return-a")
    choose(page,ledger,FIRST,"a"*64,"e"*64);dialog=popup(page,ledger);old=covered_attributes(dialog);enter(dialog,ledger)
    active=inspect(page,ledger,dialog,1,"enrolled",restored,"otherOrUnavailable",enrolled);mark(MAIN_CASES[9])
    review(dialog,ledger,"revoke");row=action(page,ledger,ENROLLMENT,"revoke",ctl(dialog,"confirm-action").click)
    check(row["query"]["ticket"]==active["ticket"],"exact-current-revoke-ticket");accepted(row,2,expected_id=enrolled)
    expect(ctl(dialog,"status")).to_contain_text("Revocation confirmed");no_panel_ids(dialog,ledger.rows)
    expect(ctl(dialog,"review-enroll")).to_be_disabled();expect(ctl(dialog,"review-revoke")).to_be_disabled()
    ledger.quiet(ledger.posts());eligible=inspect(page,ledger,dialog,2,"eligible",restored)
    review(dialog,ledger,"enroll");row=action(page,ledger,ENROLLMENT,"enroll",ctl(dialog,"confirm-action").click)
    new=accepted(row,3,selected=restored);check(eligible["ticket"]==row["query"]["ticket"] and new!=enrolled
        and new["agentId"]!=enrolled["agentId"] and new["lifetimeId"]!=enrolled["lifetimeId"],"distinct-new-lifetime")
    expect(ctl(dialog,"status")).to_contain_text("Enrollment confirmed");no_panel_ids(dialog,ledger.rows);back(dialog,ledger,old);mark(MAIN_CASES[10])
    current=restart(page,ledger,"a");check(current["projectId"]==project,"same-project-new-lifetime-restart")
    choose(page,ledger,FIRST,"a"*64,"e"*64);dialog=popup(page,ledger);old=covered_attributes(dialog);enter(dialog,ledger)
    inspect(page,ledger,dialog,3,"enrolled",restored,"selected",new);back(dialog,ledger,old);mark(MAIN_CASES[11])


def lost_journey(page,ledger,scripts,mark):
    load(page,ledger,initial=True);a=switch(page,ledger,scripts,"a")
    choose(page,ledger,FIRST,"a"*64,"b"*64);first=selection("a","b",4)
    dialog=popup(page,ledger);enter(dialog,ledger);eligible=inspect(page,ledger,dialog,0,"eligible",first)
    review(dialog,ledger,"enroll");ledger.abort="enroll"
    with page.expect_request(lambda r:r.url==ORIGIN+ENROLLMENT):ctl(dialog,"confirm-action").click()
    expect(ctl(dialog,"status")).to_contain_text("Enrollment change not confirmed. It may have been committed")
    expect(ctl(dialog,"review-enroll")).to_be_disabled();expect(ctl(dialog,"epoch")).to_be_hidden()
    row=ledger.rows[-1];check(row["delivery"]=="aborted-after-actual-200" and row["query"]["ticket"]==eligible["ticket"],"lost-original-host-receipt")
    enrolled=accepted(row,1,selected=first);ledger.quiet(2);mark(LOST_CASES[0])
    inspect(page,ledger,dialog,1,"enrolled",first,"selected",enrolled)
    ledger.native_probe(row["query"],409);ledger.quiet(3);mark(LOST_CASES[1])
    nodes=[ctl(dialog,n).element_handle() for n in ("status","selected","epoch","confirm-message")]
    ledger.control({"op":"deny_next"},{"armed":True})
    action(page,ledger,ENROLLMENT,"inspect",ctl(dialog,"check").click,403)
    expect(page.get_by_role("heading",name="Workspace unavailable")).to_be_visible()
    expect(page.locator("#workspace-actions")).to_have_count(0)
    check(all(n is not None and n.evaluate("e=>!e.isConnected&&e.textContent==='' ") for n in nodes),"actual-original-pair-detached-raw-scrub")
    ledger.quiet(4);mark(LOST_CASES[2])


def w2_journey(page, ledger, scripts, mark):
    # A separate disposable real-store scenario. Home denial/readback is
    # the existing non-loss Ledger precondition, not another scored case.
    home=load(page,ledger,initial=True)
    check("agentEnrollmentV1" not in home and "projectNotesV1" not in home,"w2-home-marker-absent")
    close(popup(page,ledger,False))
    ledger.native_probe({"operation":"inspect","projectId":home["projectId"],"expectedRevision":"0","selection":None},403)
    refresh_home_after_denial(page,ledger,home)

    a=switch(page,ledger,scripts,"a");project_a=a["projectId"]
    check(a.get("agentEnrollmentV1") is True and project_a!=home["projectId"] and a["revision"]==0,"w2-a-scope")
    first_a=selection("a","b",4)
    choose(page,ledger,FIRST,"a"*64,"b"*64)
    dialog=popup(page,ledger);old=covered_attributes(dialog);enter(dialog,ledger)
    eligible_a=inspect(page,ledger,dialog,0,"eligible",first_a)
    review(dialog,ledger,"enroll")
    row=action(page,ledger,ENROLLMENT,"enroll",ctl(dialog,"confirm-action").click)
    check(row["query"]==mutation_query(project_a,"enroll",first_a,eligible_a["ticket"]),"w2-a-exact-enroll")
    identity_a=accepted(row,1,selected=first_a)
    expect(ctl(dialog,"status")).to_contain_text("Enrollment confirmed")
    no_panel_ids(dialog,ledger.rows)
    active_a=inspect(page,ledger,dialog,1,"enrolled",first_a,"selected",identity_a)
    check(active_a["ticket"]!=eligible_a["ticket"],"w2-a-fresh-active-ticket")
    back(dialog,ledger,old)

    b=switch(page,ledger,scripts,"b");project_b=b["projectId"]
    check(b.get("agentEnrollmentV1") is True and project_b not in (project_a,home["projectId"])
          and b["revision"]==a["revision"]==0,"w2-b-distinct-scope-same-workspace-revision")
    first_b=selection("5","6",4)
    # Identical actual displayed title, different selected thread/turn and
    # different physical project. An equal local epoch is not identity.
    choose(page,ledger,FIRST,"5"*64,"6"*64)
    dialog=popup(page,ledger);old=covered_attributes(dialog);enter(dialog,ledger)
    eligible_b=inspect(page,ledger,dialog,0,"eligible",first_b)
    review(dialog,ledger,"enroll")
    row=action(page,ledger,ENROLLMENT,"enroll",ctl(dialog,"confirm-action").click)
    check(row["query"]==mutation_query(project_b,"enroll",first_b,eligible_b["ticket"]),"w2-b-exact-enroll")
    identity_b=accepted(row,1,selected=first_b)
    check(identity_a["agentId"]!=identity_b["agentId"] and identity_a["lifetimeId"]!=identity_b["lifetimeId"],
          "w2-same-title-and-epoch-independent-identities")
    expect(ctl(dialog,"status")).to_contain_text("Enrollment confirmed")
    no_panel_ids(dialog,ledger.rows)
    active_b=inspect(page,ledger,dialog,1,"enrolled",first_b,"selected",identity_b)
    check(active_b["ticket"] not in (eligible_b["ticket"],active_a["ticket"]),"w2-b-fresh-active-ticket")

    # Two actual native denials, not lost responses. First a foreign
    # ticket, then B's matching ticket with the foreign identity. The
    # latter may consume that ticket before identity rejection; never
    # use it again, and explicitly inspect B for its durable active state.
    before=ledger.posts()
    ledger.native_probe(mutation_query(project_b,"revoke",identity_a,active_a["ticket"]),409)
    ledger.native_probe(mutation_query(project_b,"revoke",identity_a,active_b["ticket"]),409)
    ledger.quiet(before)
    after_denied=inspect(page,ledger,dialog,1,"enrolled",first_b,"selected",identity_b)
    check(after_denied["ticket"] not in (active_a["ticket"],active_b["ticket"]),"w2-b-still-active-fresh-ticket-after-denials")
    back(dialog,ledger,old)

    returned=switch(page,ledger,scripts,"a")
    check(returned==a,"w2-return-exact-a-workspace")
    choose(page,ledger,FIRST,"a"*64,"b"*64)
    dialog=popup(page,ledger);old=covered_attributes(dialog);enter(dialog,ledger)
    current_a=inspect(page,ledger,dialog,1,"enrolled",first_a,"selected",identity_a)
    check(current_a["ticket"] not in (active_a["ticket"],after_denied["ticket"]),"w2-a-new-current-ticket")
    review(dialog,ledger,"revoke")
    row=action(page,ledger,ENROLLMENT,"revoke",ctl(dialog,"confirm-action").click)
    check(row["query"]==mutation_query(project_a,"revoke",identity_a,current_a["ticket"]),"w2-a-only-exact-revoke")
    accepted(row,2,expected_id=identity_a)
    expect(ctl(dialog,"status")).to_contain_text("Revocation confirmed")
    no_panel_ids(dialog,ledger.rows)
    retired=inspect(page,ledger,dialog,2,"eligible",first_a)
    check("enrollment" not in retired,"w2-a-retired-without-identity")
    back(dialog,ledger,old)

    returned=switch(page,ledger,scripts,"b")
    check(returned==b,"w2-return-exact-b-workspace")
    choose(page,ledger,FIRST,"5"*64,"6"*64)
    dialog=popup(page,ledger);old=covered_attributes(dialog);enter(dialog,ledger)
    unchanged=inspect(page,ledger,dialog,1,"enrolled",first_b,"selected",identity_b)
    check(unchanged["ticket"] not in (active_a["ticket"],active_b["ticket"],after_denied["ticket"],current_a["ticket"]),
          "w2-b-reopened-original-active-lifetime-fresh-ticket")
    no_panel_ids(dialog,ledger.rows);back(dialog,ledger,old)
    mark(W2_CASE)


def expected_main():
    f="forwarded"; h="held-then-forwarded"
    return ([('inspect',200,f),('list-notes',200,f),('knowledge',200,h),('inspect',200,f),('enroll',200,h),
             ('inspect',200,f),('inspect',200,f),('inspect',200,f),('inspect',200,f),('archive',200,f),
             ('inspect',200,f),('archive',200,f),('inspect',200,f),('inspect',200,f),('inspect',200,f),('inspect',200,f),
             ('revoke',200,f),('inspect',200,f),('enroll',200,f),('inspect',200,f)],
            [('inspect',403),('enroll',409),('revoke',409),('revoke',409)],
            ['select','restart','advance_fixed_turn','select','select','restart'])


def expected_lost():
    f="forwarded"
    return ([('inspect',200,f),('enroll',200,'aborted-after-actual-200'),('inspect',200,f),('inspect',403,f)],
            [('enroll',409)],['select','deny_next'])


def expected_w2():
    f="forwarded"
    return ([('inspect',200,f),('enroll',200,f),('inspect',200,f),
             ('inspect',200,f),('enroll',200,f),('inspect',200,f),('inspect',200,f),
             ('inspect',200,f),('revoke',200,f),('inspect',200,f),('inspect',200,f)],
            [('inspect',403),('revoke',409),('revoke',409)],
            ['select','select','select','select'])


def private_case(args,browser,root,name,journey,ids,expected,pins,loss=False):
    scratch=root/name;scratch.mkdir(mode=0o700);bridge=Bridge(args,scratch)
    context=None;ledger=None;rows,mark=recorder()
    try:
        context=browser.new_context(viewport=VIEW,record_video_dir=str(scratch),record_video_size=VIEW,service_workers="block")
        page=context.new_page();page.set_default_timeout(TIMEOUT);video=page.video
        check(page.viewport_size==VIEW,"actual-requested-viewport")
        ledger=Ledger(page,bridge,args,pins);journey(page,ledger,scope_scripts(args),mark)
        page.wait_for_timeout(QUIET);context.close();context=None
        result=ledger.final(*expected(),lost=loss);bridge.finish()
        check(tuple(r["id"] for r in rows)==ids,"complete-private-case-order")
        media=video_receipt(args,Path(video.path()),scratch);media["relativeDirectory"]=name
        return {"cases":rows,"video":media,"actualRequestEvidence":result,"actualFixtureExit":0,
                "fixtureCheck":"actual closed stores/workspace, exact seeded chat plus named later-turn and actual archive receipts, no Notes saves, current owner rule empty, canary and eligible native SLP queued-head hint only; no full queue or DB byte-equality claim"}
    finally:
        if context is not None:
            if ledger is not None and ledger.held is not None:
                try:ledger.release()
                except Exception:pass
            context.close()
        bridge.finish()

def w2_case(args,browser,root,pins):
    result=private_case(args,browser,root,"two-active-projects",w2_journey,(W2_CASE,),expected_w2,pins)
    # This scenario never advances or archives either seeded conversation.
    # State evidence is from the actual scoped reads and the fixture's
    # closed-store checks, not an inferred database or provider success.
    result["fixtureCheck"]="actual closed stores/workspace, unchanged seeded synthetic chat, no later-turn or archive, no Notes saves, current owner rule empty, canary and eligible native SLP queued-head hint only; no full queue or DB byte-equality claim"
    return result


def remote_case(args, browser, root, helpers, pins):
    scratch = root / "paired-negative"
    scratch.mkdir(mode=0o700)
    # Pair off-record; authenticated stock browser intentionally has no Enrollment
    # capability. No token/cookie/body printed, recorded or put in a report.
    served_directory = scratch / "assets"
    require(not os.path.lexists(served_directory), "fresh-stock-asset-copy-destination")
    served_before = None
    served_after = None
    scenario_result = None
    try:
        with helpers.service(args, scratch) as (origin, code):
            origin = origin.rstrip("/")
            served_before, _ = exact_asset_directory(served_directory)
            check(content_pins(served_before) == pins["assetPins"], "actual-stock-served-copy-reviewed-pins")
            assets = set(ASSETS) | {"/brand.png"}
            allowed_get = assets | {WORKSPACE, CHAT, "/api/v1/events"}
            off = browser.new_context(service_workers="block")
            seed_faults, seed_requests, seed_responses, seed_closed_events, seed_issued = [], [], [], [], []
            seed_closing = False
            try:
                page = off.new_page()
                def seed_guard(route):
                    request = route.request
                    path = urlsplit(request.url).path
                    if request.url == origin + path and request.method == "GET" and path in allowed_get:
                        seed_requests.append(("GET", path))
                        route.continue_()
                    elif (request.url == origin + "/api/v1/pair" and request.method == "POST"
                          and ("POST", "/api/v1/pair") not in seed_requests):
                        # Pairing body and cookie are deliberately never inspected.
                        seed_requests.append(("POST", "/api/v1/pair"))
                        route.continue_()
                    else:
                        seed_faults.append("unapproved-off-record-route")
                        route.abort()
                def seed_received(reply):
                    path = urlsplit(reply.url).path
                    if reply.url == origin + path:
                        seed_responses.append((reply.request.method, path, reply.status))
                def seed_failed(request):
                    if (seed_closing and request.method == "GET" and request.url == origin + "/api/v1/events"
                        and ("GET", "/api/v1/events", 200) in seed_responses):
                        seed_closed_events.append("connected-event-stream-closed-with-context")
                    else:
                        seed_faults.append("off-record-unexpected-request-failure")
                page.route("**/*", seed_guard)
                page.on("request", lambda r: seed_issued.append((r.method,urlsplit(r.url).path if r.url == origin+urlsplit(r.url).path else "outside")))
                page.on("pageerror", lambda _: seed_faults.append("off-record-page-error"))
                page.on("response", seed_received)
                page.on("requestfailed", seed_failed)
                page.goto(origin + "/", wait_until="domcontentloaded")
                page.locator("#token").wait_for(timeout=TIMEOUT)
                page.locator("#token").fill(code)
                with page.expect_response(lambda r: r.url == origin + "/api/v1/pair"
                                          and r.request.method == "POST", timeout=TIMEOUT) as paired:
                    page.get_by_role("button", name="Connect", exact=True).click()
                check(paired.value.status == 200, "actual-pair-not-accepted")
                page.locator("#project-actions").wait_for(timeout=TIMEOUT)
                expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
                page.wait_for_timeout(QUIET)
                # The real HttpOnly session is scoped to Path=/api/v1, not
                # the bare origin. Read only the applicable existing cookie in
                # memory; never log the value or use it on an unrelated origin.
                cookies = off.cookies(origin + WORKSPACE)
                check(len(cookies) == 1 and cookies[0].get("name") == "dreaming_session"
                      and cookies[0].get("domain") == urlsplit(origin).hostname
                      and cookies[0].get("path") == "/api/v1"
                      and cookies[0].get("httpOnly") is True
                      and cookies[0].get("sameSite") == "Strict"
                      and cookies[0].get("secure") is False
                      and isinstance(cookies[0].get("value"), str)
                      and re.fullmatch(TICKET, cookies[0]["value"]) is not None,
                      "actual-paired-route-scoped-httponly-session-missing")
            finally:
                seed_closing = True
                off.close()
            check(not seed_faults and Counter(seed_issued)==Counter(seed_requests) and Counter((m,p) for m,p,_ in seed_responses)==Counter(seed_requests) and seed_requests.count(("POST", "/api/v1/pair")) == 1
                  and seed_responses.count(("POST", "/api/v1/pair", 200)) == 1
                  and ("GET", WORKSPACE, 200) in seed_responses
                  and ("GET", "/api/v1/events", 200) in seed_responses
                  and len(seed_closed_events) <= seed_requests.count(("GET", "/api/v1/events"))
                  and all(m == "GET" or (m == "POST" and p == "/api/v1/pair") for m, p in seed_requests),
                  "final-off-record-pairing-ledger")
            context = browser.new_context(viewport=VIEW, service_workers="block",
                                          record_video_dir=str(scratch), record_video_size=VIEW)
            faults, requests, observed, responses, closed_events, issued = [], [], {}, [], [], []
            expected_probe = False
            closing = False
            rows, mark = recorder()
            try:
                context.add_cookies(cookies)
                page = context.new_page()
                page.set_default_timeout(TIMEOUT)
                check(page.viewport_size == VIEW,"actual-paired-viewport")
                video = page.video
                def guard(route):
                    req = route.request
                    path = urlsplit(req.url).path
                    if req.url == origin + path and req.method == "GET" and path in allowed_get:
                        requests.append(("GET", path))
                        route.continue_()
                    elif (req.url == origin + ENROLLMENT and req.method == "POST" and expected_probe
                          and ("POST", ENROLLMENT) not in requests):
                        requests.append(("POST", ENROLLMENT))
                        route.continue_()
                    else:
                        faults.append("unapproved-paired-route")
                        route.abort()
                def response(reply):
                    path = urlsplit(reply.url).path
                    if reply.url == origin + path:
                        responses.append((reply.request.method, path, reply.status))
                    if reply.url == origin + WORKSPACE and reply.status == 200:
                        observed["workspace"] = reply.json()
                def failed(request):
                    if (closing and request.method == "GET" and request.url == origin + "/api/v1/events"
                        and ("GET", "/api/v1/events", 200) in responses):
                        closed_events.append("connected-event-stream-closed-with-context")
                    else:
                        faults.append("paired-unexpected-request-failure")
                page.on("request", lambda r: issued.append((r.method,urlsplit(r.url).path if r.url == origin+urlsplit(r.url).path else "outside")))
                page.on("response", response)
                page.on("requestfailed", failed)
                page.on("pageerror", lambda _: faults.append("page-error"))
                page.route("**/*", guard)
                page.goto(origin + "/", wait_until="domcontentloaded")
                expect(page.locator("#project-actions")).to_be_visible()
                expect(page.locator("#token")).to_have_count(0)
                expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
                check("workspace" in observed and "agentEnrollmentV1" not in observed["workspace"]
                      and "projectNotesV1" not in observed["workspace"] and "agentMemoryV1" not in observed["workspace"],
                      "actual-paired-browser-marker-present")
                page.locator("#project-actions").click()
                dialog = page.get_by_role("dialog", name="Project actions", exact=True)
                expect(dialog).to_be_visible()
                expect(dialog.locator("#agent-enrollment-entry")).to_have_count(0)
                expect(dialog.locator("#agent-enrollment-panel")).to_have_count(0)
                expect(dialog.locator("#project-notes")).to_have_count(0)
                expect(dialog.locator("#agent-memory-open")).to_have_count(0)
                expect(dialog.locator("#agent-memory-panel")).to_have_count(0)
                check(("POST", ENROLLMENT) not in requests, "paired-menu-auto-request")
                # Explicit API refusal probe, separate from the visible UI
                # (which properly has no such control), on this actual paired server.
                ws = observed["workspace"]
                expected_probe = True
                result = page.evaluate("""async q => {
                const res = await fetch('/api/v1/agent-enrollment', {method:'POST',
                    credentials:'same-origin', mode:'same-origin', redirect:'error',
                    headers:{'Content-Type':'application/json'}, body:JSON.stringify(q)});
                return {status:res.status, body:await res.text()};
            }""", {"operation":"inspect", "projectId":ws["projectId"],
                        "expectedRevision":str(ws["revision"]), "selection":None})
                expected_probe = False
                # The authenticated stock router excludes the private route:
                # after the real guard passes, POST reaches its asset fallback
                # and returns exactly405. A 401/403/5xx is NOT this evidence.
                check(result["status"] == 405, "paired-private-route-absent-exact-405")
                deny_no_exposure(result)
                before_gets = requests.count(("GET", WORKSPACE))
                after = page.evaluate("""async () => {
                const res = await fetch('/api/v1/workspace', {method:'GET',
                    credentials:'same-origin', mode:'same-origin', redirect:'error'});
                return {status:res.status, body:await res.json()};
            }""")
                check(after["status"] == 200 and isinstance(after["body"], dict)
                      and after["body"]["projectId"] == ws["projectId"]
                      and after["body"]["revision"] == ws["revision"]
                      and "agentEnrollmentV1" not in after["body"] and "projectNotesV1" not in after["body"]
                      and "agentMemoryV1" not in after["body"]
                      and requests.count(("GET", WORKSPACE)) == before_gets + 1,
                      "post-probe-actual-authenticated-same-workspace-200")
                expect(dialog.locator("#agent-enrollment-entry")).to_have_count(0)
                expect(dialog.locator("#agent-enrollment-panel")).to_have_count(0)
                expect(dialog.locator("#project-notes")).to_have_count(0)
                expect(dialog.locator("#agent-memory-open")).to_have_count(0)
                expect(dialog.locator("#agent-memory-panel")).to_have_count(0)
                page.wait_for_timeout(QUIET)
                mark(REMOTE_CASE)
                closing = True
                context.close()
                context = None
                check(not faults and Counter(issued)==Counter(requests) and Counter((m,p) for m,p,_ in responses)==Counter(requests) and requests.count(("POST", ENROLLMENT)) == 1
                      and responses.count(("POST", ENROLLMENT, 405)) == 1
                      and responses.count(("GET", WORKSPACE, 200)) >= 2
                      and ("GET", "/api/v1/events", 200) in responses
                      and len(closed_events) <= requests.count(("GET", "/api/v1/events"))
                      and all(m == "GET" or (m == "POST" and p == ENROLLMENT) for m, p in requests),
                      "final-paired-probe-ledger")
                video_info = video_receipt(args, Path(video.path()), scratch)
                video_info["relativeDirectory"] = "paired-negative"
                scenario_result = {"cases": rows, "video": video_info, "nativePrivateRoute": False,
                        "actualPairedDirectProbeStatus": result["status"],
                        "directProbeNotAVisibleControl": True,
                        "actualPostProbeWorkspaceStatus": after["status"],
                        "offRecordPairRequests": dict(Counter(m + " " + p for m, p in seed_requests)),
                        "offRecordResponseStatuses": [{"method":m, "path":p, "status":s} for m,p,s in seed_responses],
                        "offRecordExpectedClosedStreams": len(seed_closed_events),
                        "actualRecordedResponseStatuses": [{"method":m, "path":p, "status":s} for m,p,s in responses],
                        "recordedExpectedClosedStreams": len(closed_events),
                        "browserRequestCounts": dict(Counter(m + " " + p for m, p in requests))}
            finally:
                if context is not None:
                    closing = True
                    context.close()
                del cookies
    finally:
        # The stock helper has now closed its actual owned host, including
        # failures. Verify identical five regular files, directory/file
        # identities, modes and raw content at this second boundary.
        if served_before is not None:
            served_after, _ = exact_asset_directory(served_directory)
            check(served_after == served_before
                  and content_pins(served_after) == pins["assetPins"], "stock-served-copy-changed-after-owned-host-close")
    check(scenario_result is not None and served_before is not None and served_after is not None,
          "stock-served-copy-and-scenario-not-complete")
    scenario_result["actualStockServedCopy"] = {"beforeBrowser": content_pins(served_before),
        "afterOwnedHostClose": content_pins(served_after), "sameDirectoryAndFileIdentities": True,
        "twoBoundaryObservationOnly": True}
    return scenario_result


def main():
    try:
        args = arguments()
        pins = preflight(args)
    except Exception:
        raise SystemExit("Agent enrollment QA NOT_RUN: reviewed release kit or executable prerequisite unavailable") from None
    # Import only the exact reviewed existing paired helper after preflight.
    sys.path.insert(0, str(args.qa_root / "ui/tests"))
    import browser as helpers
    require(Path(helpers.__file__).resolve() == (args.qa_root / "ui/tests/browser.py").resolve(),
            "reviewed-helper-import")
    args.out.mkdir(mode=0o700)
    report = {"kit": pins, "scope": "Actual Linux Embedded persisted Store + Release WASM/Chromium",
              "desktopMenuNotifications": "Simulated exact native PREFLIGHT/CANCEL only; no OS chooser or WebView2.",
              "windows": "NOT_RUN", "provider": "NOT_RUN", "originalCookieExpiry": "NOT_RUN: separate existing native cfg(test) original-cookie commit/expiry oracle; no bridge bypass",
              "laterTurn": "Fixed synthetic durable later-turn fixture, not a provider continuation",
              "memoryCaptureOrRecall": "NOT_IMPLEMENTED_BY_C1c; not tested",
              "secureErasure": "NOT_CLAIMED", "nativeWindowsRestart": "NOT_RUN", "oldPairDelayedDenial": "NOT_RUN: legitimate pending guard prevents native rebind",
              "performance": "NOT_RUN", "cases": [], "scenarios": [], "complete": False}
    provisional = []
    try:
        with sync_playwright() as pw:
            launch_home = args.out / "browser-home"
            launch_home.mkdir(mode=0o700)
            browser = pw.chromium.launch(executable_path=str(args.chromium), headless=True,
                                          chromium_sandbox=True, env=isolated(launch_home),
                                          args=["--disable-background-networking"])
            try:
                for name, fn in [
                    ("main", lambda: private_case(args, browser, args.out, "main", main_journey,
                                                  MAIN_CASES, expected_main, pins)),
                    ("lost", lambda: private_case(args, browser, args.out, "lost", lost_journey,
                                                  LOST_CASES, expected_lost, pins, loss=True)),
                    ("paired-negative", lambda: remote_case(args, browser, args.out, helpers, pins)),
                    ("two-active-projects", lambda: w2_case(args, browser, args.out, pins)),
                ]:
                    try:
                        result = fn()
                        result["scenario"] = name
                        provisional.append(result)
                    except Exception:
                        report["scenarios"].append({"scenario": name, "verdict": "FAILED_OR_INCOMPLETE",
                                                    "passingCaseRowsPublished": 0})
            finally:
                browser.close()
    except Exception:
        report["runnerFailure"] = "browser-or-fixture-incomplete"
    # No PASS before complete postflight identity requalification.
    qualified = False
    try:
        qualified = preflight(args) == pins
    except Exception:
        pass
    report["postflight"] = {"qualified": qualified, "sameReviewedKit": qualified}
    for result in provisional:
        result["verdict"] = "PASS" if qualified else "UNQUALIFIED_INPUT_IDENTITY"
        result["passingCaseRowsPublished"] = len(result["cases"]) if qualified else 0
        for row in result["cases"]:
            row["verdict"] = result["verdict"]
            report["cases"].append(row)
        report["scenarios"].append(result)
    expected = (*MAIN_CASES, *LOST_CASES, REMOTE_CASE, W2_CASE)
    report["complete"] = (qualified and "runnerFailure" not in report
                          and tuple(row["id"] for row in report["cases"]) == expected
                          and all(row["verdict"] == "PASS" for row in report["cases"]))
    (args.out / "cases.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    if not report["complete"]:
        raise SystemExit("Agent enrollment QA incomplete; see private case receipt without raw bodies/tickets")
    print(f"PASS: {len(report['cases'])} qualified Agent enrollment states; Linux fixture, not Windows or provider acceptance.")


if __name__ == "__main__":
    main()
