"""Owner-saved agent statements: actual private Embedded / durable Store,
release WASM and Linux Chromium. The named synthetic fixture, exact native
menu notification, retained-node presentation faults and controlled response
delivery are qualification mechanisms, not provider runs, Windows, native
chooser, cookie expiry or automatic memory recall. No raw IDs/tickets/bodies
in the case report; recording contains only the named synthetic statements.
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

DRIVER = "ui/tests/agent_memory.py"
BRIDGE_SOURCE = "crates/server/examples/agent_enrollment_preview.rs"
ORIGIN = "https://dreaming.localhost"
ENROLLMENT = "/api/v1/agent-enrollment"
MEMORY = "/api/v1/agent-memory"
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
    "crates/dreaming-web/src/browser.rs": "46fdd4889bfe88371424a8bdd09159dc95de28402d0315d27e58306698018cdf",
    "crates/dreaming-web/src/browser/palette.rs": "f2d8e31d537fbb5e41dd339b68c3051d3b14e07583874cf1badc7ab1af3dea0c",
    "crates/dreaming-web/src/browser/chatting.rs": "ae8e2e420a215a45d20eda1b52004c268bb7ca36b4af86db0a99dae1268e0b83",
    "crates/dreaming-web/src/browser/chatting/archive.rs": "0ee30266a88a3b210804f0b5f3f1fd42af670c99f3df2203988105525436e1ac",
    "crates/dreaming-web/src/browser/chatting/pin.rs": "e5b56d54785e81a77d2b0940f97d84834228c9b1a98070ecda8790d907b2a684",
    "crates/dreaming-web/src/browser/rebind.rs": "b8fcff455492d43a2ac73e42500f9aee4b82927ee0e0716c8590638ae9ea3351",
    "crates/dreaming-web/src/browser/workspace.rs": "24db1baebb67021f7d2bc725d535f6fa75756801d35c243bb8041f5be6ac8202",
    "crates/dreaming-web/src/browser/workspace/agent_enrollment.rs": "37564796d372edad0e98a17a2e3d3f8fdc335c0d1a92f29b0094a7827e28d568",
    "crates/dreaming-web/src/browser/workspace/agent_enrollment/memory.rs": "8ba2305b964d93334b91d84bec661d79036824d5720c031d363148f5a8aa5bf9",
    "crates/dreaming-web/src/browser/workspace/project_notes.rs": "53482c8fe336c57a54f68a8fcf7165908540e578ea6a727ee17b83957a55c2dd",
    "crates/dreaming-web/src/chat.rs": "c9972e09d64647b5263957bcfa1b4eac176581b15b42c43fa6eefbdaf39e76fb",
    "crates/dreaming-web/src/view.rs": "3cabe5a34739e80c9b05e9334d8be129bc3ecb76a26477ccf48422ffceedf617",
    "crates/dreaming-web/src/palette_query.rs": "423e9e266f86739900458bd4a523788cf47c04be0641dbcc61fe623280b0d5d5",
    "crates/dreaming-web/src/view/mission_handoff.rs": "324122596af0212bf36cc0938fc57bd8d8003c99be6d406331e5a2d14c03bdf9",
    "crates/dreaming-web/src/view/runtime_activity.rs": "13814cd18b36f027f293732f5db4556793e81adc1dd03bb5a7a65f1cf79c6802",
    "crates/dreaming-web/src/view/workspace.rs": "0dca575e56fac905ef59053dc59872b0e1082466ddf1f310a54b495460c55412",
    "crates/dreaming-web/src/view/workspace/agent_enrollment.rs": "7814dbf9e378860dd2e439aad4fa825eae437ca5d08b928fec7b86287357fbbc",
    "crates/dreaming-web/src/view/workspace/agent_enrollment/memory.rs": "2df4af7670d4339129dc9b36ae752f89822bf6b504f8b4621a0740bff56b9cea",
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
    "crates/server/src/native/project_notes.rs": "1517df1892841ee89ed947fa195963dc24f7161bea2b9989add5c530099f600b",
    "crates/server/src/service.rs": "81eae16dec03d2882b9d8bd90b3f19f99a3d0136a5666dd30ecd2780bc2d08c8",
    "crates/server/src/service/worker.rs": "02a665bbc0437bb1f20ea96cf2728ebc66b23bd23939aeb4d24543d6e376fff2",
    "crates/store/src/agent_enrollment.rs": "6c08b7bcc662bbe70dd9094eef36890f77b97291116b6ee9970a4d3021d40ed3",
    "crates/store/src/agent_enrollment/memory.rs": "184f3106b7db02439b4d293fcc6583d96a994af9d2dd37f25ad01b244f37f5fc",
    "crates/store/src/lib.rs": "411ad835abda073463d51d2daa1bcff19137947a8c36c31a7923cb89540847a5",
    "crates/store/src/project_notes.rs": "0e744f3ca28f82654b54c66460b8cc90ee668d8e1449cec62a7f168845903ae9",
    "crates/store/src/schema_guard.rs": "fe0b1dbdf5fff37b11ff829ee9b77f8f0cab1ca347143db19658133dc35f56f4",
    "crates/ui-contract/src/agent_enrollment.rs": "a3a30bfab0988a356568a4124b8943c23041f75ef20c6f1b5bf561b1f5e7ef06",
    "crates/ui-contract/src/agent_memory.rs": "f6362a830df03895214c24ca55737e7f54df1714473a44381dc8c5dd96898c24",
    "crates/ui-contract/src/lib.rs": "133dac16d045a7fe27a2d5ac6c16c78d2a46e965cb94512f5e39b0f49eadb09c",
    "crates/ui-contract/src/project_notes.rs": "99be18d3a829f9723ad500a56c94de27a7daaea3412a95af32bb9def0abc122e",
    "desktop/src/local.rs": "2e69ec1ad7501efcbd70a2f70b67d5bc0b044e7888f8308da427a40b3534f341",
    "desktop/src/shell.rs": "afdaa5b2114c92560f69492f0254669263f23872b79c9ef42500cb835fb00a52",
    "desktop/src/shell/navigation.rs": "e79637cc115afb68c31f0b6fdaca26571eb74fe2d1e4b1bfde0f0d128b4a42ec",
    "crates/dreaming-web/src/lib.rs": "5f0984a830c18c67e6dc8866e8e1fe102cc752390b579fefcb27f978deb525d7",
    "crates/server/Cargo.toml": "fbf6a0d8a2eb87c052d9cd866cbfba664decaba04b435b50c09f2ff669bb4fbe",
    "Cargo.lock": "da4779f087b15c1916ccfc6a0706c2d0630f3cefbd694f159f4e8fce5da1cc32",
    "ui/conversations.css": "ab8f484774868875f6037f839cd6a2658b11898edffc2a0c865f12f953c9cb55",
}
QA_REFS = {
    "ui/tests/agent_enrollment.py": "f9029fb8b4eefb92138a9d34d186ba57536098795db5b0a6cf57b2a679f56177",
    "ui/tests/browser.py": "7295a7bf7c7c6520dc2c81a9a231ae801119aaf9ba8beda4be4201cfb9279ada",
    "tools/qualification/browser_kit_preflight.py": "d11dbd12f12f1615c4f7ff158299363c9f1f575412007f45f5027bfe149626d6",
    "ui/tests/project_notes.py": "ade53795bc74412f5b4d0fc83c716bdc4b37497023d94e8ac14d09381f9a02e3",
    "crates/server/examples/project_notes_preview.rs": "d3049cba4b19ed4f4f1cddd1999691314dc909b4219b327edc174340ff756b7f",
    "ui/tests/project_knowledge.py": "1970c20886aabdd84b37136b48723d7857e97707eee4163baf5219f9a7c6fbf1",
    "crates/server/examples/project_knowledge_preview.rs": "e9f1e31e8e4e850bb18869b95b937b14a9afc039e7f506fc5ef14604577587b7",
}
BODY_MAX = "🧪" * 1024
BODY_A, BODY_B = "p" * 256 + "-A", "p" * 256 + "-B"
BODY_LATER = "same-thread later owner statement 🧪"
BODY_LOST = "lost reply owner statement 🧪"
DRAFT = "Unsaved synthetic statement 🧪"
MAIN_CASES = (
    "home-memory-marker-absent-real-private-denial",
    "explicit-enroll-manage-list-empty-and-utf8-boundary-held-save",
    "same-preview-accessible-ordinals-and-exact-full-distinct-bodies",
    "legitimate-refresh-scrubs-retained-row-text-and-stale-reinsert",
    "missing-current-row-view-blocks-preserves-draft",
    "missing-current-row-withdraw-review-blocks-preserves-draft",
    "missing-current-row-confirm-blocks-preserves-draft",
    "held-real-read-selected-row-moved-rejects-late-body",
    "actual-withdraw-and-new-distinct-identity",
    "other-conversation-owner-maintenance-not-save",
    "later-same-thread-current-save-archive-restore-maintenance-only",
    "other-physical-project-no-adoption",
    "ordinary-revoke-refuses-live-memory-and-retires-both-books",
    "prepare-cancel-explicit-positive-count-dual-revoke",
    "restart-new-lifetime-empty-no-inheritance",
)
LOST_CASES = (
    "actual-committed-save-response-lost-no-resend",
    "fresh-list-one-statement-old-tickets-rejected",
    "actual-wrong-window-memory-denial-scrubs-detached-raw",
)
REMOTE_CASE = "paired-browser-memory-marker-absent-actual-route-refusal"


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
    with tempfile.TemporaryDirectory(prefix="agent-memory-kit-") as temp:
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
    """One actual opt-in owner-memory stdio fixture. No raw protocol data in logs."""
    def __init__(self, args, root):
        self.child = subprocess.Popen([str(args.fixture), "--agent-memory"], stdin=subprocess.PIPE,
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
              "enrollmentEpoch", "stamp", "session", "body", "noteId", "notes", "memoryRevision",
              "liveCount", "withdrawnCount", "consumedTicket", "provenance"} & set(result)), "private-denial-leaked-details")
    check(not any(s in raw for s in ("fixture-private-", "SYNTHETIC_OWNER_", "ag-v1-", "al-v1-", "amt-v1-", "am-v1-")),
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
    def __init__(self, page, bridge, args, pins, plan):
        self.page, self.bridge = page, bridge
        captured, brand, raw, brand_raw = checked_capture(args, pins, keep=True)
        self.assets = {url: (raw[file], mime) for url, (file, mime) in ASSETS.items()}
        self.assets["/brand.png"] = (brand_raw, "image/png")
        self.captured_assets = {"fiveAssets": captured, "brand": brand, "sameReviewedCapturedBytes": True}
        self.fixture_selection = "home"
        self.home_refresh_pair = None
        self.plan = plan
        self.armed = None
        self.issued, self.delivered, self.forwarded, self.failures, self.faults = [], [], [], [], []
        self.rows, self.probes, self.controls = [], [], []
        self.workspace = self.chat = None
        self.hold = self.held = self.abort = self.aborted = None
        context=page.context
        context.on("request", self.on_request)
        context.on("response", lambda r: self.delivered.append((r.request, r.status)))
        context.on("requestfailed", lambda r: self.failures.append(r))
        context.on("page",lambda p:self.faults.append("unexpected-extra-page") if p!=page else None)
        page.on("pageerror", lambda _: self.faults.append("page-error"))
        context.route("**/*", self.route)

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
            check(req.url == ORIGIN + path and req.frame.page==self.page, "outside-or-unowned-page")
            if req.method == "GET" and path in self.assets:
                data, mime = self.assets[path]
                self.forwarded.append((req, 200, "asset", "forwarded"))
                route.fulfill(status=200, body=data, content_type=mime)
                return
            check((req.method, path) in {("GET", WORKSPACE), ("GET", CHAT), ("GET", APPEARANCE),
                  ("POST", ENROLLMENT), ("POST", MEMORY), ("POST", ARCHIVE)},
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
            op = exact_query(q) if path == ENROLLMENT else ("memory-"+exact_memory_query(q) if path == MEMORY else
                 ("archive" if path == ARCHIVE else "read"))
            if q is not None:
                check(self.workspace is not None and q.get("projectId") == self.workspace["projectId"], "actual-current-project")
                if path in (ENROLLMENT, MEMORY):
                    check(q["expectedRevision"] == str(self.workspace["revision"]), "exact-decimal-revision")
                # Do not forward unexpected mutations, even to this isolated
                # fixture; every browser POST has a finite ordered plan.
                check(len(self.rows)<len(self.plan) and self.plan[len(self.rows)][0]==op,
                      "unexpected-browser-operation-before-host")
                if path == MEMORY:
                    check(len(raw.encode())<=32*1024 and self.fixture_selection!="home"
                          and self.workspace.get("agentMemoryV1") is True,"actual-memory-renderer-scope")
                if op in ("enroll","revoke","archive","memory-save","memory-withdraw",
                          "memory-prepareRevoke","memory-revokeWithMemory"):
                    check(self.armed==(op,q),"exact-one-armed-query-before-host")
                    self.armed=None
            reply = self.bridge.call({"op":"request", "method":req.method, "path":path, "headers":headers, "body":raw})
            value = body_of(reply)
            if path == WORKSPACE:
                check(value is not None and re.fullmatch(PROJECT_ID, value["projectId"]), "real-workspace")
                flags=("agentEnrollmentV1","projectNotesV1","agentMemoryV1")
                check(all(k not in value for k in flags) if self.fixture_selection=="home"
                      else all(value.get(k) is True for k in flags), "actual-named-mode-only-external-markers")
                self.workspace = value
            elif path == CHAT:
                check(value is not None and value["projectId"] == self.workspace["projectId"]
                      and isinstance(value["threads"], list) and len(value["threads"]) == 2, "real-bounded-chat")
                self.chat = value
            elif path == APPEARANCE:
                check(reply["status"] == 403, "real-embedded-appearance-fallback")
            row = None
            if q is not None:
                check(reply["status"] == self.plan[len(self.rows)][1], "actual-planned-host-status")
                if path==MEMORY:
                    check(len(reply["body"].encode())<=256*1024, "actual-memory-response-bound")
                row = {"op":op,"status":reply["status"],"query":q,"reply":value,"raw":reply["body"],"delivery":"forwarded"}
                self.rows.append(row)
                if path in (ENROLLMENT,MEMORY) and reply["status"] != 200:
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

    def native_probe(self, q, expected, path=ENROLLMENT):
        # Separate test-controller exact negative probe, NOT a UI gesture
        # or another renderer request. Original Embedded is authoritative.
        check(path in (ENROLLMENT,MEMORY),"finite-private-probe-route")
        op = exact_query(q) if path==ENROLLMENT else "memory-"+exact_memory_query(q)
        reply = self.bridge.call({"op":"request","method":"POST","path":path,
            "headers":[["x-dreaming-view","workspace"],["origin",ORIGIN],["content-type","application/json"]],
            "body":json.dumps(q,separators=(",",":"))})
        check(reply["status"] == expected != 200 and body_of(reply) is None, "actual-native-probe-status")
        deny_no_exposure(reply)
        self.probes.append((op, expected))

    def arm(self,op,q):
        check(self.armed is None and op in ("enroll","revoke","archive","memory-save","memory-withdraw",
              "memory-prepareRevoke","memory-revokeWithMemory"),"one-explicit-finite-host-intent")
        self.armed=(op,q)

    def control(self, value, expected):
        check(self.bridge.call(value) == expected, "actual-fixture-control")
        self.controls.append(value["op"])
        if value["op"]=="select":self.fixture_selection=value["project"]

    def final(self, expected_rows, expected_probes, expected_controls, lost=False):
        # Every observed request, even during context teardown, must have
        # exactly one matching route and either actual response or the one
        # named abort after host commit. Nothing is silently subtracted.
        check(not self.faults and self.hold is None and self.held is None and self.abort is None and self.armed is None,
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
        check((self.home_refresh_pair is not None)==(not lost),"expected-main-home-real-refresh-pair")
        if self.home_refresh_pair is not None:
            check([(req.method,req.url) for req in self.home_refresh_pair]==
                  [("GET",ORIGIN+WORKSPACE),("GET",ORIGIN+CHAT)]
                  and all(req in self.issued and (req,200) in self.delivered for req in self.home_refresh_pair),
                  "final-exact-home-delivered-workspace-chat-refresh-pair")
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
    if present:
        expect(mem(dialog,"open")).to_be_hidden()
        expect(mem(dialog,"panel")).to_be_hidden()
    else:
        expect(mem(dialog,"open")).to_have_count(0)
        expect(mem(dialog,"panel")).to_have_count(0)
        expect(dialog.locator("#agent-memory-entry-slot,#agent-memory-panel-slot")).to_have_count(0)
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
    n=len(ledger.rows);start=len(ledger.issued)
    with page.expect_response(lambda r:r.url==ORIGIN+path and r.request.method=="POST") as response: click()
    actual=response.value
    check(actual.status==status and len(ledger.rows)==n+1 and ledger.rows[-1]["op"]==op
          and [(st,o,delivery) for req,st,o,delivery in ledger.forwarded if req==actual.request]
             ==[(status,op,"forwarded")],"one-deliberate-actual-post")
    if path==MEMORY:
        ledger.quiet(start+1,all_requests=True)
        check(ledger.issued[start:]==[actual.request] and (actual.request,status) in ledger.delivered,
              "one-exact-memory-post-no-follow-on-request")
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
    if state=="enrolled":
        expect(mem(dialog,"open")).to_be_visible()
        expect(mem(dialog,"open")).to_be_enabled()
    else:
        expect(mem(dialog,"open")).to_be_hidden()
    expect(mem(dialog,"panel")).to_be_hidden()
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
    ledger.arm("archive",{"projectId":ledger.workspace["projectId"],"threadId":thread*64,"turnId":turn*64,
              "titleRevision":0,"pinRevision":0,"archiveRevision":old,"archived":archived})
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


def private_markers_absent(value):
    return isinstance(value,dict) and all(k not in value for k in (
        "agentEnrollmentV1","projectNotesV1","agentMemoryV1"))


def synthetic_identity():
    return {"agentId":"ag-v1-0000000000000001-"+"1"*64,
            "lifetimeId":"al-v1-0000000000000001-"+"2"*64}


def manage_token(value):
    return isinstance(value,str) and re.fullmatch(r"amt-v1-m-[0-9a-f]{64}",value) is not None


def revoke_token(value):
    return isinstance(value,str) and re.fullmatch(r"amt-v1-r-[0-9a-f]{64}",value) is not None


def note_ordinal(value,epoch):
    match=re.fullmatch(r"am-v1-([0-9a-f]{16})-([0-9a-f]{16})-[0-9a-f]{64}",value) if isinstance(value,str) else None
    check(match is not None and int(match[1],16)==epoch and int(match[2],16)>0,"exact-memory-note-ordinal")
    return int(match[2],16)


def exact_memory_query(q):
    check(isinstance(q,dict),"memory-request-object")
    op=q.get("operation")
    fields={"operation","projectId","expectedRevision","enrollment"}
    extras={"list":{"selection"},"read":{"ticket","noteId"},"withdraw":{"ticket","noteId"},
            "save":{"ticket","selection","body"},"prepareRevoke":{"ticket"},
            "revokeWithMemory":{"ticket","confirmedLiveCount"}}
    check(op in extras and set(q)==fields|extras[op]
          and re.fullmatch(PROJECT_ID,q["projectId"]) is not None and decimal(q["expectedRevision"]),
          "closed-memory-request-shape")
    epoch=int(q["enrollment"]["agentId"][6:22],16)
    identity(q["enrollment"],epoch)
    check(epoch>0 and epoch%2==1,"active-identity-only")
    if op in ("list","save"):
        check(selection_shape(q["selection"]) or (op=="list" and q["selection"] is None),"memory-exact-selection")
    if op=="save":
        check(q["body"] in (BODY_MAX,BODY_A,BODY_B,BODY_LATER,BODY_LOST)
              and 0<len(q["body"].encode())<=4096,"named-synthetic-save-only")
    if op in ("read","withdraw"):note_ordinal(q["noteId"],epoch)
    if op=="revokeWithMemory":
        check(revoke_token(q["ticket"]) and type(q["confirmedLiveCount"]) is int and 1<=q["confirmedLiveCount"]<=128,
              "count-bound-distinct-revoke-ticket")
    elif op!="list":
        check(manage_token(q["ticket"]),"manage-token-only")
    return op


def mem(dialog,name): return dialog.locator("#agent-memory-"+name)


def memory_row(dialog,slot): return mem(dialog,"results").locator(f"button[data-memory-slot='{slot}']")


def current_caret(field): return field.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]")


def set_draft(page,dialog,ledger,body,backward=False):
    field=mem(dialog,"draft"); before=len(ledger.issued)
    expect(field).to_be_enabled();check(field.evaluate("e=>!e.readOnly"),"actual-editable-statement-field")
    field.click();page.keyboard.press("Control+a");page.keyboard.insert_text(body)
    expect(field).to_have_value(body)
    # Committed Chromium insertion, not real OS IME or hardware typing.
    expect(mem(dialog,"count")).to_contain_text(f"{len(body.encode())} / 4096 UTF-8 bytes")
    if backward:
        page.keyboard.press("Control+Home")
        for _ in range(6):page.keyboard.press("ArrowRight")
        page.keyboard.press("Shift+ArrowLeft");page.keyboard.press("Shift+ArrowLeft")
        check(current_caret(field)==[4,6,"backward"],"actual-backward-memory-draft-caret")
    ledger.quiet(before,all_requests=True)
    return current_caret(field)


def assert_draft(dialog,body,caret=None):
    expect(mem(dialog,"draft")).to_have_value(body)
    if caret is not None:check(current_caret(mem(dialog,"draft"))==caret,"actual-memory-draft-caret-preserved")


def empty_rendered_list(dialog):
    expect(mem(dialog,"results").locator("button[data-memory-slot]")).to_have_count(0)
    expect(mem(dialog,"read")).to_be_hidden()
    expect(mem(dialog,"body")).to_have_value("")
    expect(mem(dialog,"revision")).to_be_hidden()


def no_memory_ids(dialog,ledger):
    values=[]
    for row in ledger.rows:
        if not row["op"].startswith("memory-") or row["reply"] is None:continue
        r=row["reply"]
        values.extend(v for v in (r.get("ticket"),r.get("consumedTicket"),r.get("noteId")) if isinstance(v,str))
        values.extend(n["id"] for n in r.get("notes",[]))
        values.extend(r["enrollment"].values())
    check(dialog.evaluate("(d,values)=>values.every(v=>!d.ownerDocument.documentElement.outerHTML.includes(v))",values),
          "opaque-memory-values-not-in-dom")
    no_panel_ids(dialog,ledger.rows)


def open_memory(dialog,ledger):
    before=len(ledger.issued)
    expect(mem(dialog,"open")).to_be_enabled()
    mem(dialog,"open").click()
    expect(mem(dialog,"panel")).to_be_visible()
    expect(mem(dialog,"list")).to_be_focused()
    expect(mem(dialog,"status")).to_have_text("Choose List to read the current saved statements.")
    expect(ctl(dialog,"check")).to_be_hidden()
    expect(dialog.locator("#project-notes")).to_be_hidden()
    check(ctl(dialog,"check").evaluate("e=>!!e.closest('[inert]')") and
          dialog.locator("#project-notes").evaluate("e=>e.hasAttribute('inert')"),"actual-covered-owner-controls")
    empty_rendered_list(dialog);expect(mem(dialog,"draft")).to_be_disabled()
    ledger.quiet(before,all_requests=True)


def leave_memory(dialog,ledger,discard=False,page=None,scripts=None):
    before=len(ledger.issued)
    if discard:
        check(page is not None and scripts is not None,"dirty-native-preflight-actual-notification-required")
        raw=mem(dialog,"draft").input_value();caret=current_caret(mem(dialog,"draft"))
        check(raw==BODY_LOST and caret==[4,6,"backward"],"actual-unsaved-current-draft-and-utf16-caret-required")
        for kind in ("project","provider"):
            # This is the exact existing manual native PREFLIGHT notification
            # from the pinned shell source, not an OS picker or hidden click.
            check(page.evaluate(scripts[kind])=="blocked","actual-dirty-native-preflight-memory-block")
            expect(dialog).to_be_visible();expect(mem(dialog,"panel")).to_be_visible()
            expect(mem(dialog,"discard")).to_be_visible()
            expect(mem(dialog,"status")).to_contain_text("Keep editing or explicitly discard the unsaved statement")
            expect(mem(dialog,"keep")).to_be_focused()
            check(not page.locator("#app").evaluate("e=>e.hasAttribute('inert')"),"actual-dirty-root-not-inert")
            assert_draft(dialog,raw,caret)
            page.evaluate(f"window.dispatchEvent(new Event('dreaming:{kind}-cancel'))")
            expect(mem(dialog,"discard")).to_be_visible()
            mem(dialog,"keep").click();expect(mem(dialog,"discard")).to_be_hidden()
            assert_draft(dialog,raw,caret)
            ledger.quiet(before,all_requests=True)
        # Still no mutation and no implicit navigation: explicitly discard,
        # then separately press Back on the same current child.
        mem(dialog,"back").click();expect(mem(dialog,"discard")).to_be_visible()
        mem(dialog,"discard-action").click();assert_draft(dialog,"")
    else:assert_draft(dialog,"")
    mem(dialog,"back").click()
    expect(mem(dialog,"panel")).to_be_hidden()
    expect(ctl(dialog,"check")).to_be_focused()
    expect(ctl(dialog,"status")).to_have_text("Choose Check enrollment to read the current local record.")
    expect(ctl(dialog,"review-revoke")).to_be_disabled()
    ledger.quiet(before,all_requests=True)


def blocked_memory(page,ledger,dialog,scripts,pending):
    before=len(ledger.issued)
    for kind in ("project","provider"):
        check(page.evaluate(scripts[kind])=="blocked","actual-native-notification-memory-block")
        expect(dialog).to_be_visible()
        expect(mem(dialog,"status")).to_contain_text("Wait for the statement action to settle" if pending
                                                    else "Cancel the statement or enrollment review")
        check(not page.locator("#app").evaluate("e=>e.hasAttribute('inert')"),"blocked-memory-native-root")
        page.evaluate(f"window.dispatchEvent(new Event('dreaming:{kind}-cancel'))")
    dialog.get_by_role("button",name="Close project actions").click()
    expect(dialog).to_be_visible()
    page.keyboard.press("Escape");expect(dialog).to_be_visible()
    check(len(ledger.issued)==before,"pending-review-no-additional-request")


def preview(body):
    line=next(line for line in body.split("\n") if line.strip())
    return line.encode()[:256].decode("utf-8",errors="ignore")


class StatementOracle:
    """Independent expected live bodies/ordinal order from explicit actual
    operation receipts, checked against query, actual Store replies and DOM.
    All private values stay in this in-memory synthetic test; not report rows."""
    def __init__(self,project,ident,epoch):
        self.project,self.ident,self.epoch=project,ident,epoch
        identity(ident,epoch)
        self.rev=0
        self.live={}
        self.used=set()
        self.ticket=None
        self.selection=None
        self.can_save=False
        self.revoke_ticket=None

    def query(self,op,**extras):
        return {"operation":op,"projectId":self.project,"expectedRevision":"0",
                "enrollment":self.ident,**extras}

    def common(self,row,op,revision,count,epoch=None):
        q,r=row["query"],row["reply"]
        expected_epoch=self.epoch if epoch is None else epoch
        check(row["op"]=="memory-"+op and row["status"]==200 and r is not None
              and q["projectId"]==r["projectId"]==self.project
              and q["expectedRevision"]==r["revision"]=="0"
              and q["enrollment"]==r["enrollment"]==self.ident
              and r["operation"]==op and r["enrollmentEpoch"]==str(expected_epoch)
              and r["memoryRevision"]==str(revision) and type(r["liveCount"]) is int and r["liveCount"]==count,
              "actual-memory-receipt-scope-revision-count")
        check(not any(token in row["raw"] for token in ("fixture-private-","SYNTHETIC_OWNER_","SYNTHETIC_LATER_",
                  '"stamp"','"scope"','"session"','"physical"','"directTip"')),"memory-wire-private-witness-leak")
        fields={"operation","projectId","revision","enrollment","enrollmentEpoch","memoryRevision","liveCount"}
        extras={"list":{"selection","ticket","notes","canSave"},"read":{"ticket","noteId","body","provenance"},
                "save":{"ticket","noteId","selection"},"withdraw":{"ticket","noteId"},
                "prepareRevoke":{"ticket","consumedTicket"},"revokeWithMemory":{"ticket","withdrawnCount"}}
        check(set(r)==fields|extras[op],"actual-closed-memory-reply")
        return q,r

    def list(self,page,ledger,dialog,selection,can_save):
        prior=self.ticket
        row=action(page,ledger,MEMORY,"memory-list",mem(dialog,"list").click)
        q,r=self.common(row,"list",self.rev,len(self.live))
        check(q==self.query("list",selection=selection) and r["selection"]==selection
              and r["canSave"] is can_save and manage_token(r["ticket"]) and r["ticket"]!=prior,
              "actual-new-current-list-ticket-selection")
        expected=[{"id":key,"preview":preview(body),"bodyBytes":len(body.encode()),
                   "previewTruncated":preview(body)!=body} for key,body in self.live.items()]
        check(isinstance(r["notes"],list) and r["notes"]==expected
              and all(type(n["bodyBytes"]) is int and type(n["previewTruncated"]) is bool for n in r["notes"]),
              "actual-persisted-summary-content-order")
        check([note_ordinal(n["id"],self.epoch) for n in r["notes"]]==
              sorted(note_ordinal(k,self.epoch) for k in self.live),"strict-identities-ordered")
        self.ticket,self.selection,self.can_save=r["ticket"],selection,can_save
        self.revoke_ticket=None
        expect(mem(dialog,"status")).to_contain_text("Current saved statements checked")
        expect(mem(dialog,"revision")).to_have_text(
              f"Enrollment revision {self.epoch} · memory revision {self.rev} · {len(self.live)} live statements")
        expect(mem(dialog,"results").locator("button[data-memory-slot]")).to_have_count(len(self.live))
        if not self.live:expect(mem(dialog,"results")).to_have_text("No saved statements in this checked lifetime.")
        for n,summary in enumerate(expected):
            control=memory_row(dialog,n)
            expect(control).to_be_visible();expect(control).to_be_enabled()
            expect(control).to_have_attribute("aria-pressed","false")
            # Native accessible names distinguish equal prefixes, not ids.
            title=f"Statement {n+1} · {summary['preview']}"
            if summary["previewTruncated"]:title+=" …"
            title+=f" · {summary['bodyBytes']} bytes"
            expect(control).to_have_accessible_name(title)
            expect(control.locator("bdi").first).to_have_attribute("dir","ltr")
        expect(mem(dialog,"view")).to_be_disabled()
        if can_save:expect(mem(dialog,"draft")).to_be_enabled()
        else:
            expect(mem(dialog,"draft")).to_be_disabled()
            expect(mem(dialog,"review-save")).to_be_disabled()
        expect(mem(dialog,"body")).to_have_value("")
        no_memory_ids(dialog,ledger)
        return row

    def select(self,dialog,ledger,key):
        index=list(self.live).index(key);before=len(ledger.issued)
        memory_row(dialog,index).click()
        expect(memory_row(dialog,index)).to_have_attribute("aria-pressed","true")
        expect(mem(dialog,"view")).to_be_enabled();expect(mem(dialog,"read")).to_be_hidden()
        expect(mem(dialog,"body")).to_have_value("")
        ledger.quiet(before,all_requests=True)
        return index

    def read_receipt(self,row,key):
        q,r=self.common(row,"read",self.rev,len(self.live))
        check(q==self.query("read",ticket=self.ticket,noteId=key)
              and r["ticket"]==self.ticket and r["noteId"]==key and r["body"]==self.live[key]
              and r["provenance"]=="owner-statement","exact-actual-full-body-current-identity")
        return r

    def read(self,page,ledger,dialog,key,selected=False):
        if not selected:self.select(dialog,ledger,key)
        row=action(page,ledger,MEMORY,"memory-read",mem(dialog,"view").click)
        self.read_receipt(row,key)
        expect(mem(dialog,"status")).to_have_text("Full owner statement checked.")
        expect(mem(dialog,"body")).to_have_value(self.live[key])
        check(mem(dialog,"body").evaluate("e=>e.readOnly"),"actual-full-readonly-owner-body")
        expect(mem(dialog,"review-withdraw")).to_be_enabled()
        no_memory_ids(dialog,ledger)
        return row

    def review_save(self,dialog,ledger,body):
        check(self.can_save and self.ticket is not None,"current-eligible-list-before-save")
        expect(mem(dialog,"draft")).to_have_value(body)
        before=len(ledger.issued);mem(dialog,"review-save").click()
        expect(mem(dialog,"confirm-message")).to_have_text(
            "Save this exact owner statement for the checked enrollment? It is not sent to any agent.")
        expect(mem(dialog,"confirm-action")).to_have_text("Save statement")
        expect(mem(dialog,"confirm-cancel")).to_be_focused()
        ledger.quiet(before,all_requests=True)

    def saved_receipt(self,row,body):
        q,r=self.common(row,"save",self.rev+1,len(self.live)+1)
        check(q==self.query("save",ticket=self.ticket,selection=self.selection,body=body)
              and r["selection"]==self.selection and r["ticket"]==self.ticket
              and note_ordinal(r["noteId"],self.epoch)==self.rev+1 and r["noteId"] not in self.used,
              "one-exact-consumed-ticket-new-identity-saved")
        self.rev+=1;self.used.add(r["noteId"]);self.live[r["noteId"]]=body
        self.ticket=None
        return r["noteId"]

    def save(self,page,ledger,dialog,body):
        set_draft(page,dialog,ledger,body);self.review_save(dialog,ledger,body)
        ledger.arm("memory-save",self.query("save",ticket=self.ticket,selection=self.selection,body=body))
        row=action(page,ledger,MEMORY,"memory-save",mem(dialog,"confirm-action").click)
        key=self.saved_receipt(row,body)
        expect(mem(dialog,"status")).to_contain_text("Save confirmed")
        assert_draft(dialog,"");empty_rendered_list(dialog)
        expect(mem(dialog,"review-save")).to_be_disabled()
        no_memory_ids(dialog,ledger)
        return key,row

    def review_withdraw(self,dialog,ledger,key):
        expect(mem(dialog,"body")).to_have_value(self.live[key])
        before=len(ledger.issued);mem(dialog,"review-withdraw").click()
        expect(mem(dialog,"confirm-message")).to_have_text(
            "Withdraw this exact viewed owner statement from the live list? Backups and copies are not erased.")
        expect(mem(dialog,"confirm-action")).to_have_text("Withdraw statement")
        expect(mem(dialog,"confirm-cancel")).to_be_focused()
        ledger.quiet(before,all_requests=True)

    def withdraw(self,page,ledger,dialog,key):
        self.review_withdraw(dialog,ledger,key)
        ledger.arm("memory-withdraw",self.query("withdraw",ticket=self.ticket,noteId=key))
        row=action(page,ledger,MEMORY,"memory-withdraw",mem(dialog,"confirm-action").click)
        q,r=self.common(row,"withdraw",self.rev+1,len(self.live)-1)
        check(q==self.query("withdraw",ticket=self.ticket,noteId=key)
              and r["ticket"]==self.ticket and r["noteId"]==key,"exact-withdraw-consumed-ticket")
        del self.live[key];self.rev+=1;self.ticket=None
        expect(mem(dialog,"status")).to_contain_text("Withdrawal confirmed")
        empty_rendered_list(dialog);no_memory_ids(dialog,ledger)

    def prepare(self,page,ledger,dialog):
        assert_draft(dialog,"")
        ledger.arm("memory-prepareRevoke",self.query("prepareRevoke",ticket=self.ticket))
        row=action(page,ledger,MEMORY,"memory-prepareRevoke",mem(dialog,"prepare-revoke").click)
        q,r=self.common(row,"prepareRevoke",self.rev,len(self.live))
        check(q==self.query("prepareRevoke",ticket=self.ticket) and r["consumedTicket"]==self.ticket
              and revoke_token(r["ticket"]) and r["liveCount"]>0,"actual-positive-count-readonly-prepare")
        self.ticket=None;self.revoke_ticket=r["ticket"];count=len(self.live)
        expect(mem(dialog,"confirm-message")).to_have_text(
            f"Withdraw all {count} live owner statements and revoke this checked enrollment in one change? Backups and copies are not erased.")
        expect(mem(dialog,"confirm-action")).to_have_text(f"Withdraw {count} and revoke enrollment")
        expect(mem(dialog,"confirm-cancel")).to_be_focused();no_memory_ids(dialog,ledger)
        return row

    def revoke(self,page,ledger,dialog):
        count=len(self.live);check(count>0 and self.revoke_ticket is not None,"checked-positive-dual-revoke")
        ledger.arm("memory-revokeWithMemory",self.query("revokeWithMemory",ticket=self.revoke_ticket,confirmedLiveCount=count))
        row=action(page,ledger,MEMORY,"memory-revokeWithMemory",mem(dialog,"confirm-action").click)
        q,r=self.common(row,"revokeWithMemory",0,0,self.epoch+1)
        check(q==self.query("revokeWithMemory",ticket=self.revoke_ticket,confirmedLiveCount=count)
              and r["ticket"]==self.revoke_ticket and type(r["withdrawnCount"]) is int
              and r["withdrawnCount"]==count,"actual-dual-stamps-count-retired")
        expect(mem(dialog,"status")).to_contain_text(f"Withdrew {count} live owner statements and revoked this enrollment.")
        expect(mem(dialog,"list")).to_be_disabled()
        empty_rendered_list(dialog);self.live.clear();self.rev=0;self.revoke_ticket=None
        return row


def enroll(page,ledger,dialog,epoch,selection):
    entry=inspect(page,ledger,dialog,epoch,"eligible",selection)
    review(dialog,ledger,"enroll")
    ledger.arm("enroll",mutation_query(ledger.workspace["projectId"],"enroll",selection,entry["ticket"]))
    row=action(page,ledger,ENROLLMENT,"enroll",ctl(dialog,"confirm-action").click)
    result=accepted(row,epoch+1,selected=selection)
    check(row["query"]["ticket"]==entry["ticket"],"accepted-current-enrollment-ticket")
    expect(ctl(dialog,"status")).to_contain_text("Enrollment confirmed")
    active=inspect(page,ledger,dialog,epoch+1,"enrolled",selection,"selected",result)
    return result,active


def retain_row(dialog,slot):
    control=memory_row(dialog,slot).element_handle()
    check(control is not None,"real-mounted-row")
    # Keep exact original native node handles; do not clone raw text.
    bundle=control.evaluate_handle("""b=>({b,row:b.parentElement,ordinal:b.children[0],preview:b.children[1],
           texts:[b.parentElement,b,b.children[0],b.children[1]].flatMap(e=>Array.from(e.childNodes).filter(n=>n.nodeType===Node.TEXT_NODE)),
           previewTexts:Array.from(b.children[1].childNodes).filter(n=>n.nodeType===Node.TEXT_NODE)})""")
    check(bundle.evaluate("r=>r.b.isConnected&&r.ordinal.tagName==='BDI'&&r.preview.tagName==='BDI'&&r.texts.length>0&&r.preview.textContent.length>0&&r.previewTexts.length>0&&r.previewTexts.every(n=>n.nodeValue.length>0)"),
          "actual-retained-dynamic-text-nodes")
    return bundle


def scrubbed(bundle):
    check(bundle.evaluate("""r=>!r.b.isConnected&&r.b.disabled&&!r.b.hasAttribute('data-memory-slot')
       &&!r.b.hasAttribute('aria-pressed')&&r.ordinal.textContent===''&&r.preview.textContent===''
       &&r.texts.every(n=>n.nodeValue==='')&&r.previewTexts.every(n=>n.nodeValue==='')&&r.b.textContent===''&&r.row.textContent===''"""),
          "actual-retained-original-text-and-slot-scrub")


def stale_reinsert(dialog,ledger,old):
    before=len(ledger.issued)
    # Named presentation-only fault: reinsert the ORIGINAL already scrubbed
    # control in its old row, restore only harmless numeric slot/enable for
    # the trusted pointer; no text, model, token, request or response replaced.
    handle=old.evaluate_handle("""r=>{const stage=document.querySelector('#agent-memory-results > div');
        if(!stage)throw Error('stage');r.row.appendChild(r.b);stage.appendChild(r.row);
        r.b.disabled=false;r.b.setAttribute('data-memory-slot','0');
        r.b.setAttribute('style','min-width:40px;min-height:24px');return r.b;}""")
    el=handle.as_element();check(el is not None and el.is_visible(),"actual-reinserted-old-presentation-visible")
    try:
        el.click()
        expect(mem(dialog,"view")).to_be_disabled()
        expect(mem(dialog,"body")).to_have_value("")
        check(mem(dialog,"results").locator("button[aria-pressed=true]").count()==0,"stale-row-cannot-adopt-slot")
        ledger.quiet(before,all_requests=True)
    finally:
        old.evaluate("r=>r.row.remove()")
        handle.dispose()


def detach_selected(dialog,index,move=False):
    old=retain_row(dialog,index)
    # Only move/remove the actual mounted presentation row, never the
    # model or backend. The real static action remains trusted.
    check(old.evaluate("""(r,move)=>{const stage=r.row.parentElement;
        if(!stage||!r.b.isConnected||r.b.getAttribute('aria-pressed')!=='true')return false;
        if(move){const i=Array.from(stage.children).indexOf(r.row);if(i<0||stage.children.length<2)return false;
          if(stage.lastElementChild===r.row)stage.prepend(r.row);else stage.appendChild(r.row);
          return r.b.isConnected&&Array.from(stage.children).indexOf(r.row)!==i;}r.row.remove();return !r.b.isConnected;}""",move),
          "named-current-selected-row-presentation-fault")
    return old


def guard_fault(page,ledger,dialog,statements,key,action_name,draft,caret):
    index=list(statements.live).index(key)
    old=detach_selected(dialog,index)
    before=len(ledger.issued)
    try:
        expect(mem(dialog,action_name)).to_be_enabled()
        mem(dialog,action_name).click()
        expect(mem(dialog,"status")).to_contain_text("Statement selection changed. No request was sent.")
        empty_rendered_list(dialog);expect(mem(dialog,"confirm")).to_be_hidden()
        assert_draft(dialog,draft,caret)
        expect(mem(dialog,"view")).to_be_disabled();expect(mem(dialog,"review-withdraw")).to_be_disabled()
        scrubbed(old);ledger.quiet(before,all_requests=True)
    finally:old.dispose()


def refresh_home_after_denial(page, ledger, home):
    # Real existing single Workspace refresh action. On this idle desktop
    # the source also requests Chat refresh; neither is a fabricated probe.
    # A marker alone is only a renderer edge and cannot prove acceptance.
    check(ledger.home_refresh_pair is None, "single-home-post-denial-refresh")
    def chat_scope(snapshot):
        # The actual GET may compact a previously authenticated settled
        # transcript via messagePrefix; raw transport arrays need not be
        # byte-identical. Compare all current non-prefix control metadata
        # and row identities, then separately check the actual prefix proof.
        return ({k:v for k,v in snapshot.items() if k not in ("messagePrefix","threads")},
                [{k:v for k,v in t.items() if k!="messages"} for t in snapshot["threads"]])
    def settled_wire(snapshot):
        prefix=snapshot.get("messagePrefix")
        expected=[{"at_ms":1,"role":"user","text":"SYNTHETIC_OWNER_PROMPT"},
                  {"at_ms":2,"role":"assistant","text":"SYNTHETIC_OWNER_ANSWER"}]
        check(len(snapshot["threads"])==2 and all(t["status"]=="completed" for t in snapshot["threads"]),
              "home-two-exact-settled-synthetic-rows")
        if prefix is None:
            check(all(t["messages"]==expected for t in snapshot["threads"]),"actual-full-home-transcript")
            return None
        check(set(prefix)=={"id","counts","reused"} and re.fullmatch(PROJECT_ID,prefix["id"])
              and prefix["counts"]==[2,2] and type(prefix["reused"]) is bool,
              "actual-settled-home-prefix-receipt")
        check(all(t["messages"]==([] if prefix["reused"] else expected) for t in snapshot["threads"]),
              "actual-home-full-or-exact-settled-prefix-wire")
        return prefix
    check(ledger.workspace==home and private_markers_absent(home)
          and isinstance(ledger.chat,dict) and ledger.chat.get("projectId")==home["projectId"],
          "actual-original-home-scope-before-refresh")
    before_prefix=settled_wire(ledger.chat)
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
          and private_markers_absent(fresh)
          and fresh_chat==ledger.chat and chat_scope(fresh_chat)==before_chat
          and fresh_chat["projectId"]==home["projectId"], "post-denial-accepted-same-home-scope-no-markers")
    fresh_prefix=settled_wire(fresh_chat)
    if fresh_prefix is not None and fresh_prefix["reused"]:
        check(before_prefix is not None and fresh_prefix["id"]==before_prefix["id"]
              and fresh_prefix["counts"]==before_prefix["counts"],"actual-same-home-authenticated-settled-prefix")
    # A non-reused refreshed wire is independently full, and the strictly
    # newer real browser readback mark above proves renderer acceptance.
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
    home=load(page,ledger,initial=True);check(private_markers_absent(home),"actual-home-private-markers-absent")
    dialog=popup(page,ledger,False);close(dialog)
    ledger.native_probe({"operation":"list","projectId":home["projectId"],"expectedRevision":"0",
                         "selection":None,"enrollment":synthetic_identity()},403,MEMORY)
    refresh_home_after_denial(page,ledger,home)
    mark(MAIN_CASES[0])

    a=switch(page,ledger,scripts,"a");project=a["projectId"]
    check(project!=home["projectId"] and a.get("agentMemoryV1") is True,"external-explicit-memory-mode")
    choose(page,ledger,FIRST,"a"*64,"b"*64)
    first=selection("a","b",4);other=selection("c","d",8)
    dialog=popup(page,ledger);outer=covered_attributes(dialog);enter(dialog,ledger)
    ident,_=enroll(page,ledger,dialog,0,first)
    m=StatementOracle(project,ident,1)
    open_memory(dialog,ledger);m.list(page,ledger,dialog,first,True)
    # The over-budget UTF8 value fits the HTML UTF16 maxlength. The exact
    # real committed text and count must be observed, not assumed/truncated.
    check(len(BODY_MAX.encode())==4096 and len((BODY_MAX+"x").encode())==4097,"synthetic-byte-boundary")
    set_draft(page,dialog,ledger,BODY_MAX+"x")
    expect(mem(dialog,"review-save")).to_be_disabled()
    expect(mem(dialog,"count")).to_have_text("4097 / 4096 UTF-8 bytes · Unsupported or blank text")
    before=len(ledger.issued)
    disabled=mem(dialog,"review-save");disabled.scroll_into_view_if_needed()
    box=disabled.bounding_box();check(box is not None and box["width"]>0 and box["height"]>0,"actual-disabled-review-control-visible")
    # Actual pointer attempt on native disabled control; no forced DOM click.
    page.mouse.click(box["x"]+box["width"]/2,box["y"]+box["height"]/2)
    ledger.quiet(before,all_requests=True)
    check(mem(dialog,"draft").input_value()==BODY_MAX+"x","over-budget-representation-unchanged")
    set_draft(page,dialog,ledger,BODY_MAX)
    field=mem(dialog,"draft");field.click();page.keyboard.press("Control+Home")
    for _ in range(6):page.keyboard.press("ArrowRight")
    page.keyboard.press("Shift+ArrowLeft");page.keyboard.press("Shift+ArrowLeft")
    held_caret=current_caret(field)
    # 1024 supplementary-plane characters are exactly 2048 JS UTF16 units;
    # capture the actual noncollapsed backward selection before review.
    check(held_caret==[8,12,"backward"] and field.evaluate("e=>e.value.length")==2048,
          "actual-4096-byte-raw-utf16-caret-before-held-save")
    assert_draft(dialog,BODY_MAX,held_caret)
    m.review_save(dialog,ledger,BODY_MAX);blocked_memory(page,ledger,dialog,scripts,False)
    assert_draft(dialog,BODY_MAX,held_caret)
    ledger.arm("memory-save",m.query("save",ticket=m.ticket,selection=first,body=BODY_MAX))
    ledger.hold="memory-save";n=len(ledger.rows);issued_before=len(ledger.issued)
    with page.expect_request(lambda r:r.url==ORIGIN+MEMORY and r.method=="POST"):
        mem(dialog,"confirm-action").click()
    wait_hold(page,ledger,n)
    try:
        expect(mem(dialog,"panel")).to_have_attribute("aria-busy","true")
        expect(mem(dialog,"list")).to_be_disabled();expect(mem(dialog,"back")).to_be_disabled()
        expect(mem(dialog,"review-save")).to_be_disabled()
        check(field.evaluate("e=>e.readOnly&&e.value.length===2048"),"actual-held-save-draft-locked")
        assert_draft(dialog,BODY_MAX,held_caret)
        blocked_memory(page,ledger,dialog,scripts,True)
        # Host has genuinely answered, but the actual renderer has NOT yet
        # received it. Busy state, exact raw value and UTF16 caret survive.
        check(ledger.held is not None and ledger.rows[-1]["status"]==200,"actual-held-host-ack-before-delivery")
        expect(mem(dialog,"panel")).to_have_attribute("aria-busy","true")
        assert_draft(dialog,BODY_MAX,held_caret)
    finally:ledger.release()
    max_id=m.saved_receipt(ledger.rows[-1],BODY_MAX)
    expect(mem(dialog,"status")).to_contain_text("Save confirmed");assert_draft(dialog,"")
    ledger.quiet(issued_before+1,all_requests=True);m.list(page,ledger,dialog,first,True)
    mark(MAIN_CASES[1])

    a_id,_=m.save(page,ledger,dialog,BODY_A)
    m.list(page,ledger,dialog,first,True)
    b_id,_=m.save(page,ledger,dialog,BODY_B)
    actual=m.list(page,ledger,dialog,first,True)["reply"]["notes"]
    check(a_id!=b_id and actual[1]["preview"]==actual[2]["preview"] and actual[1]["bodyBytes"]==actual[2]["bodyBytes"],
          "real-distinct-identities-equal-preview-and-byte-count")
    m.read(page,ledger,dialog,a_id);m.read(page,ledger,dialog,b_id)
    check(BODY_A!=BODY_B,"exact-distinct-full-suffix")
    mark(MAIN_CASES[2])

    old=[retain_row(dialog,i) for i in range(len(m.live))]
    try:
        m.list(page,ledger,dialog,first,True)
        for o in old:scrubbed(o)
        stale_reinsert(dialog,ledger,old[1])
    finally:
        for o in old:o.dispose()
    # A distinct named fault removes one exact original preview Text node
    # before the next legitimate List. Holding the disconnected node must
    # not bypass recursive scrub of original renderer-owned Text handles.
    independent=retain_row(dialog,1)
    try:
        check(independent.evaluate("""r=>{const n=r.previewTexts[0];if(!n||!n.isConnected)return false;
            n.remove();return !n.isConnected&&n.nodeValue.length>0;}"""),"named-independent-preview-text-detach")
        m.list(page,ledger,dialog,first,True);scrubbed(independent)
    finally:independent.dispose()
    mark(MAIN_CASES[3])

    caret=set_draft(page,dialog,ledger,DRAFT,backward=True)
    m.select(dialog,ledger,a_id)
    guard_fault(page,ledger,dialog,m,a_id,"view",DRAFT,caret)
    mark(MAIN_CASES[4])

    m.list(page,ledger,dialog,first,True);assert_draft(dialog,DRAFT,caret)
    m.read(page,ledger,dialog,a_id)
    guard_fault(page,ledger,dialog,m,a_id,"review-withdraw",DRAFT,caret)
    mark(MAIN_CASES[5])

    m.list(page,ledger,dialog,first,True);m.read(page,ledger,dialog,b_id)
    m.review_withdraw(dialog,ledger,b_id)
    guard_fault(page,ledger,dialog,m,b_id,"confirm-action",DRAFT,caret)
    mark(MAIN_CASES[6])

    m.list(page,ledger,dialog,first,True);index=m.select(dialog,ledger,a_id)
    before=len(ledger.rows);issued_before=len(ledger.issued);ledger.hold="memory-read"
    with page.expect_request(lambda r:r.url==ORIGIN+MEMORY and r.method=="POST"):
        mem(dialog,"view").click()
    wait_hold(page,ledger,before)
    witness=None
    try:
        expect(mem(dialog,"panel")).to_have_attribute("aria-busy","true")
        expect(memory_row(dialog,index)).to_be_disabled()
        m.read_receipt(ledger.rows[-1],a_id) # actual host200, not yet renderer
        witness=detach_selected(dialog,index,move=True)
    finally:ledger.release()
    expect(mem(dialog,"status")).to_contain_text("Could not verify the requested statement information")
    empty_rendered_list(dialog);assert_draft(dialog,DRAFT,caret)
    check(len(ledger.rows)==before+1 and ledger.rows[-1]["delivery"]=="held-then-forwarded",
          "one-genuine-read-response-retired-not-zero-requests")
    if witness is not None:
        try:scrubbed(witness)
        finally:witness.dispose()
    ledger.quiet(issued_before+1,all_requests=True)
    m.list(page,ledger,dialog,first,True)
    mark(MAIN_CASES[7])

    m.read(page,ledger,dialog,a_id);m.withdraw(page,ledger,dialog,a_id)
    m.list(page,ledger,dialog,first,True)
    assert_draft(dialog,DRAFT,caret)
    new_a,_=m.save(page,ledger,dialog,BODY_A)
    check(new_a!=a_id and a_id not in m.live,"withdrawn-id-never-reused")
    m.list(page,ledger,dialog,first,True);m.read(page,ledger,dialog,new_a)
    leave_memory(dialog,ledger);back(dialog,ledger,outer)
    mark(MAIN_CASES[8])

    choose(page,ledger,OTHER,"c"*64,"d"*64)
    dialog=popup(page,ledger);outer=covered_attributes(dialog);enter(dialog,ledger)
    inspect(page,ledger,dialog,1,"enrolled",other,"otherOrUnavailable",ident)
    open_memory(dialog,ledger);m.list(page,ledger,dialog,other,False)
    m.read(page,ledger,dialog,max_id);m.withdraw(page,ledger,dialog,max_id)
    m.list(page,ledger,dialog,other,False)
    check(max_id not in m.live,"maintenance-without-save")
    leave_memory(dialog,ledger);back(dialog,ledger,outer)
    mark(MAIN_CASES[9])

    current=advance(page,ledger);check(current["projectId"]==project,"later-fixture-same-project")
    later=selection("a","e",4)
    choose(page,ledger,FIRST,"a"*64,"e"*64)
    dialog=popup(page,ledger);outer=covered_attributes(dialog);enter(dialog,ledger)
    inspect(page,ledger,dialog,1,"enrolled",later,"selected",ident)
    open_memory(dialog,ledger);m.list(page,ledger,dialog,later,True)
    later_id,_=m.save(page,ledger,dialog,BODY_LATER);m.list(page,ledger,dialog,later,True)
    leave_memory(dialog,ledger);back(dialog,ledger,outer)
    archive(page,ledger,True,"a","e",4)
    dialog=popup(page,ledger);outer=covered_attributes(dialog);enter(dialog,ledger)
    inspect(page,ledger,dialog,1,"enrolled",None,"otherOrUnavailable",ident)
    open_memory(dialog,ledger);m.list(page,ledger,dialog,None,False);m.read(page,ledger,dialog,later_id)
    leave_memory(dialog,ledger);back(dialog,ledger,outer)
    archive(page,ledger,False,"a","e",5)
    restored=selection("a","e",6)
    dialog=popup(page,ledger);outer=covered_attributes(dialog);enter(dialog,ledger)
    inspect(page,ledger,dialog,1,"enrolled",restored,"otherOrUnavailable",ident)
    open_memory(dialog,ledger);m.list(page,ledger,dialog,restored,False)
    foreign=m.query("read",ticket=m.ticket,noteId=later_id)
    leave_memory(dialog,ledger);back(dialog,ledger,outer)
    mark(MAIN_CASES[10])

    b=switch(page,ledger,scripts,"b");check(b["projectId"] not in (project,home["projectId"]),"distinct-physical-b")
    choose(page,ledger,FIRST,"5"*64,"6"*64);b_first=selection("5","6",4)
    dialog=popup(page,ledger);outer=covered_attributes(dialog);enter(dialog,ledger)
    start=inspect(page,ledger,dialog,0,"eligible",b_first)
    ledger.native_probe({**foreign,"projectId":b["projectId"]},409,MEMORY)
    end=inspect(page,ledger,dialog,0,"eligible",b_first)
    check(start["ticket"]!=end["ticket"] and "enrollment" not in end,"foreign-memory-not-adopted-b")
    back(dialog,ledger,outer)
    returned=switch(page,ledger,scripts,"a");check(returned["projectId"]==project,"return-a")
    choose(page,ledger,FIRST,"a"*64,"e"*64)
    dialog=popup(page,ledger);outer=covered_attributes(dialog);enter(dialog,ledger)
    inspect(page,ledger,dialog,1,"enrolled",restored,"otherOrUnavailable",ident)
    open_memory(dialog,ledger);m.list(page,ledger,dialog,restored,False)
    old_manage=m.query("read",ticket=m.ticket,noteId=later_id)
    leave_memory(dialog,ledger)
    mark(MAIN_CASES[11])

    active=inspect(page,ledger,dialog,1,"enrolled",restored,"otherOrUnavailable",ident)
    review(dialog,ledger,"revoke")
    expect(ctl(dialog,"confirm-message")).to_contain_text("only if no live saved statements remain")
    ledger.arm("revoke",mutation_query(project,"revoke",ident,active["ticket"]))
    row=action(page,ledger,ENROLLMENT,"revoke",ctl(dialog,"confirm-action").click,422)
    check(row["query"]==mutation_query(project,"revoke",ident,active["ticket"]),"ordinary-revoke-exact-live-refusal")
    expect(ctl(dialog,"status")).to_contain_text("Enrollment change not confirmed")
    ledger.native_probe(old_manage,409,MEMORY)
    ledger.native_probe(row["query"],409)
    inspect(page,ledger,dialog,1,"enrolled",restored,"otherOrUnavailable",ident)
    open_memory(dialog,ledger);m.list(page,ledger,dialog,restored,False)
    mark(MAIN_CASES[12])

    old_manage=m.query("read",ticket=m.ticket,noteId=later_id)
    m.prepare(page,ledger,dialog);pending=len(ledger.issued)
    mem(dialog,"confirm-cancel").click();expect(mem(dialog,"confirm")).to_be_hidden()
    ledger.quiet(pending,all_requests=True)
    ledger.native_probe(old_manage,409,MEMORY)
    m.list(page,ledger,dialog,restored,False)
    m.prepare(page,ledger,dialog)
    row=m.revoke(page,ledger,dialog)
    ledger.native_probe(row["query"],409,MEMORY)
    leave_memory(dialog,ledger);mark(MAIN_CASES[13])

    new,_=enroll(page,ledger,dialog,2,restored)
    check(new!=ident and new["agentId"]!=ident["agentId"] and new["lifetimeId"]!=ident["lifetimeId"],
          "actual-new-lifetime-distinct")
    fresh=StatementOracle(project,new,3);open_memory(dialog,ledger)
    fresh.list(page,ledger,dialog,restored,True);leave_memory(dialog,ledger);back(dialog,ledger,outer)
    check(restart(page,ledger,"a")["projectId"]==project,"same-physical-reopen")
    choose(page,ledger,FIRST,"a"*64,"e"*64)
    dialog=popup(page,ledger);outer=covered_attributes(dialog);enter(dialog,ledger)
    inspect(page,ledger,dialog,3,"enrolled",restored,"selected",new)
    open_memory(dialog,ledger);fresh.list(page,ledger,dialog,restored,True)
    leave_memory(dialog,ledger);back(dialog,ledger,outer)
    mark(MAIN_CASES[14])


def lost_journey(page,ledger,scripts,mark):
    load(page,ledger,initial=True);a=switch(page,ledger,scripts,"a")
    project=a["projectId"];first=selection("a","b",4)
    choose(page,ledger,FIRST,"a"*64,"b"*64)
    dialog=popup(page,ledger);enter(dialog,ledger)
    ident,active=enroll(page,ledger,dialog,0,first)
    m=StatementOracle(project,ident,1);open_memory(dialog,ledger)
    m.list(page,ledger,dialog,first,True)
    old_c1=mutation_query(project,"revoke",ident,active["ticket"])
    set_draft(page,dialog,ledger,BODY_LOST);m.review_save(dialog,ledger,BODY_LOST)
    ledger.arm("memory-save",m.query("save",ticket=m.ticket,selection=first,body=BODY_LOST))
    ledger.abort="memory-save";before=len(ledger.issued)
    with page.expect_request(lambda r:r.url==ORIGIN+MEMORY and r.method=="POST"):
        mem(dialog,"confirm-action").click()
    expect(mem(dialog,"status")).to_contain_text("Statement or enrollment change not confirmed. It may have been committed.")
    assert_draft(dialog,BODY_LOST);empty_rendered_list(dialog)
    expect(mem(dialog,"review-save")).to_be_disabled()
    row=ledger.rows[-1]
    check(row["delivery"]=="aborted-after-actual-200","genuine-committed-host-ack-only")
    key=m.saved_receipt(row,BODY_LOST);ledger.quiet(before+1,all_requests=True)
    mark(LOST_CASES[0])

    ledger.native_probe(old_c1,409)
    ledger.native_probe(row["query"],409,MEMORY)
    field=mem(dialog,"draft");expect(field).to_be_enabled();field.click();page.keyboard.press("Control+Home")
    for _ in range(6):page.keyboard.press("ArrowRight")
    page.keyboard.press("Shift+ArrowLeft");page.keyboard.press("Shift+ArrowLeft")
    assert_draft(dialog,BODY_LOST,[4,6,"backward"])
    leave_memory(dialog,ledger,discard=True,page=page,scripts=scripts)
    inspect(page,ledger,dialog,1,"enrolled",first,"selected",ident)
    open_memory(dialog,ledger);m.list(page,ledger,dialog,first,True)
    m.read(page,ledger,dialog,key);check(len(m.live)==1,"exactly-one-persisted-statement-after-lost-response")
    mark(LOST_CASES[1])

    set_draft(page,dialog,ledger,DRAFT,backward=True)
    retained=retain_row(dialog,0)
    draft=mem(dialog,"draft").element_handle();body=mem(dialog,"body").element_handle()
    text_nodes=[mem(dialog,n).element_handle() for n in ("status","revision","confirm-message")]
    try:
        ledger.control({"op":"deny_memory_next"},{"armed":True})
        action(page,ledger,MEMORY,"memory-read",mem(dialog,"view").click,403)
        expect(page.get_by_role("heading",name="Workspace unavailable")).to_be_visible()
        expect(page.locator("#workspace-actions")).to_have_count(0)
        scrubbed(retained)
        check(draft is not None and body is not None and draft.evaluate("e=>!e.isConnected&&e.value===''&&e.disabled")
              and body.evaluate("e=>!e.isConnected&&e.value===''")
              and all(e is not None and e.evaluate("n=>!n.isConnected&&n.textContent===''") for e in text_nodes),
              "actual-wrong-window-denial-detached-raw-and-review-scrub")
        ledger.quiet(len(ledger.issued),all_requests=True)
    finally:retained.dispose()
    mark(LOST_CASES[2])


def expected_main():
    f="forwarded";h="held-then-forwarded"
    rows=[
        ("inspect",200,f),("enroll",200,f),("inspect",200,f),
        ("memory-list",200,f),("memory-save",200,h),("memory-list",200,f),
        ("memory-save",200,f),("memory-list",200,f),("memory-save",200,f),("memory-list",200,f),
        ("memory-read",200,f),("memory-read",200,f),
        ("memory-list",200,f),("memory-list",200,f), # genuine scrub and stale reinsertion recovery
        ("memory-list",200,f),("memory-read",200,f), # detached View, then real Read before detached Withdraw
        ("memory-list",200,f),("memory-read",200,f), # detached Withdraw review, then real Read before detached Confirm
        ("memory-list",200,f),("memory-read",200,h),("memory-list",200,f), # actual held stale Read + recovery
        ("memory-read",200,f),("memory-withdraw",200,f),("memory-list",200,f),
        ("memory-save",200,f),("memory-list",200,f),("memory-read",200,f),
        ("inspect",200,f),("memory-list",200,f),("memory-read",200,f),("memory-withdraw",200,f),("memory-list",200,f),
        ("inspect",200,f),("memory-list",200,f),("memory-save",200,f),("memory-list",200,f),
        ("archive",200,f),("inspect",200,f),("memory-list",200,f),("memory-read",200,f),
        ("archive",200,f),("inspect",200,f),("memory-list",200,f),
        ("inspect",200,f),("inspect",200,f), # B unchanged after foreign probe
        ("inspect",200,f),("memory-list",200,f),("inspect",200,f),("revoke",422,f),
        ("inspect",200,f),("memory-list",200,f),("memory-prepareRevoke",200,f),
        ("memory-list",200,f),("memory-prepareRevoke",200,f),("memory-revokeWithMemory",200,f),
        ("inspect",200,f),("enroll",200,f),("inspect",200,f),("memory-list",200,f),
        ("inspect",200,f),("memory-list",200,f),
    ]
    probes=[("memory-list",403),("memory-read",409),("memory-read",409),("revoke",409),
            ("memory-read",409),("memory-revokeWithMemory",409)]
    return rows,probes,["select","advance_fixed_turn","select","select","restart"]


def expected_lost():
    f="forwarded"
    return ([("inspect",200,f),("enroll",200,f),("inspect",200,f),("memory-list",200,f),
             ("memory-save",200,"aborted-after-actual-200"),("inspect",200,f),("memory-list",200,f),
             ("memory-read",200,f),("memory-read",403,f)],
            [("revoke",409),("memory-save",409)],["select","deny_memory_next"])


def private_case(args,browser,root,name,journey,ids,expected,pins,loss=False):
    scratch=root/name;scratch.mkdir(mode=0o700);bridge=Bridge(args,scratch)
    context=None;ledger=None;rows,mark=recorder()
    try:
        context=browser.new_context(viewport=VIEW,record_video_dir=str(scratch),record_video_size=VIEW,service_workers="block")
        page=context.new_page();page.set_default_timeout(TIMEOUT);video=page.video
        check(page.viewport_size==VIEW,"actual-requested-viewport")
        plan=expected();ledger=Ledger(page,bridge,args,pins,plan[0]);journey(page,ledger,scope_scripts(args),mark)
        page.wait_for_timeout(QUIET);context.close();context=None
        bridge.finish();result=ledger.final(*plan,lost=loss)
        check(tuple(r["id"] for r in rows)==ids,"complete-private-case-order")
        media=video_receipt(args,Path(video.path()),scratch);media["relativeDirectory"]=name
        return {"cases":rows,"video":media,"actualRequestEvidence":result,"actualFixtureExit":0,
                "fixtureCheck":"actual closed stores/workspace, exact seeded chat plus named later-turn and actual archive receipts, no Notes saves, current owner rule empty, canary and eligible native SLP queued-head hint only; no full queue or DB byte-equality claim"}
    finally:
        try:
            if context is not None:
                if ledger is not None and ledger.held is not None:
                    try:ledger.release()
                    except Exception:pass
                context.close()
        finally:bridge.finish()

def stock_identity_ledger(issued,routed,responded,closed):
    # Exact context request identities, not only aggregate equal path counts.
    check(len(issued)==len(routed)==len(responded),"stock-context-route-response-count")
    for req in issued:
        check(sum(req==r for r in routed)==1 and sum(req==r for r,_ in responded)==1,
              "stock-exact-request-object-once")
    check(all(sum(req==r for r in issued)==1 and (req,200) in responded
              and req.method=="GET" and urlsplit(req.url).path=="/api/v1/events"
              for req in closed) and all(sum(req==r for r in closed)==1 for req in closed),
          "only-connected-stock-event-stream-close")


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
            seed_faults, seed_requests, seed_responses, seed_closed_events, seed_issued, seed_workspaces = [], [], [], [], [], []
            seed_objects,seed_routed,seed_replies,seed_closed_objects=[],[],[],[]
            seed_closing = False
            try:
                page = off.new_page()
                def seed_guard(route):
                    request = route.request
                    path = urlsplit(request.url).path
                    if request.frame.page!=page:
                        seed_faults.append("unowned-off-record-page");route.abort();return
                    if request.url == origin + path and request.method == "GET" and path in allowed_get:
                        seed_requests.append(("GET", path));seed_routed.append(request)
                        route.continue_()
                    elif (request.url == origin + "/api/v1/pair" and request.method == "POST"
                          and ("POST", "/api/v1/pair") not in seed_requests):
                        # Pairing body and cookie are deliberately never inspected.
                        seed_requests.append(("POST", "/api/v1/pair"));seed_routed.append(request)
                        route.continue_()
                    else:
                        seed_faults.append("unapproved-off-record-route")
                        route.abort()
                def seed_received(reply):
                    path = urlsplit(reply.url).path
                    if reply.url == origin + path:
                        seed_replies.append((reply.request,reply.status))
                        seed_responses.append((reply.request.method, path, reply.status))
                        if path==WORKSPACE and reply.status==200:
                            try: seed_workspaces.append(private_markers_absent(reply.json()))
                            except Exception: seed_faults.append("off-record-workspace-decode-failed")
                def seed_failed(request):
                    if (seed_closing and request.method == "GET" and request.url == origin + "/api/v1/events"
                        and (request,200) in seed_replies):
                        seed_closed_events.append("connected-event-stream-closed-with-context")
                        seed_closed_objects.append(request)
                    else:
                        seed_faults.append("off-record-unexpected-request-failure")
                def seed_issued_event(r):
                    seed_objects.append(r)
                    seed_issued.append((r.method,urlsplit(r.url).path if r.url==origin+urlsplit(r.url).path else "outside"))
                off.route("**/*",seed_guard)
                off.on("request",seed_issued_event)
                off.on("response",seed_received)
                off.on("requestfailed",seed_failed)
                off.on("page",lambda p:seed_faults.append("unexpected-off-record-page") if p!=page else None)
                page.on("pageerror", lambda _: seed_faults.append("off-record-page-error"))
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
            stock_identity_ledger(seed_objects,seed_routed,seed_replies,seed_closed_objects)
            check(not seed_faults and Counter(seed_issued)==Counter(seed_requests) and Counter((m,p) for m,p,_ in seed_responses)==Counter(seed_requests) and seed_requests.count(("POST", "/api/v1/pair")) == 1
                  and seed_responses.count(("POST", "/api/v1/pair", 200)) == 1
                  and ("GET", WORKSPACE, 200) in seed_responses
                  and ("GET", "/api/v1/events", 200) in seed_responses
                  and len(seed_workspaces)==seed_responses.count(("GET",WORKSPACE,200)) and all(seed_workspaces)
                  and len(seed_closed_events) <= seed_requests.count(("GET", "/api/v1/events"))
                  and all(m == "GET" or (m == "POST" and p == "/api/v1/pair") for m, p in seed_requests),
                  "final-off-record-pairing-ledger")
            context = browser.new_context(viewport=VIEW, service_workers="block",
                                          record_video_dir=str(scratch), record_video_size=VIEW)
            faults, requests, observed, responses, closed_events, issued = [], [], {}, [], [], []
            observed_objects,routed_objects,response_objects,closed_objects=[],[],[],[]
            expected_probe = False
            probe_query=None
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
                    if req.frame.page!=page:
                        faults.append("unowned-recorded-page");route.abort();return
                    if req.url == origin + path and req.method == "GET" and path in allowed_get:
                        requests.append(("GET", path));routed_objects.append(req)
                        route.continue_()
                    elif (req.url == origin + MEMORY and req.method == "POST" and expected_probe
                          and ("POST", MEMORY) not in requests):
                        if decode(req.post_data or "")!=probe_query:
                            faults.append("unexpected-paired-probe-body");route.abort();return
                        requests.append(("POST", MEMORY));routed_objects.append(req)
                        route.continue_()
                    else:
                        faults.append("unapproved-paired-route")
                        route.abort()
                def response(reply):
                    path = urlsplit(reply.url).path
                    if reply.url == origin + path:
                        response_objects.append((reply.request,reply.status))
                        responses.append((reply.request.method, path, reply.status))
                    if reply.url == origin + WORKSPACE and reply.status == 200:
                        try:
                            body=reply.json()
                            if private_markers_absent(body):observed["workspace"]=body
                            else:faults.append("recorded-private-marker-present")
                        except Exception:faults.append("recorded-workspace-decode-failed")
                def failed(request):
                    if (closing and request.method == "GET" and request.url == origin + "/api/v1/events"
                        and (request,200) in response_objects):
                        closed_events.append("connected-event-stream-closed-with-context")
                        closed_objects.append(request)
                    else:
                        faults.append("paired-unexpected-request-failure")
                def recorded_issued_event(r):
                    observed_objects.append(r)
                    issued.append((r.method,urlsplit(r.url).path if r.url==origin+urlsplit(r.url).path else "outside"))
                context.on("request",recorded_issued_event)
                context.on("response",response)
                context.on("requestfailed",failed)
                context.on("page",lambda p:faults.append("unexpected-recorded-page") if p!=page else None)
                page.on("pageerror", lambda _: faults.append("page-error"))
                context.route("**/*", guard)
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
                expect(dialog.locator("#agent-memory-entry-slot,#agent-memory-panel-slot")).to_have_count(0)
                check(("POST", MEMORY) not in requests, "paired-menu-auto-request")
                # Explicit API refusal probe, separate from the visible UI
                # (which properly has no such control), on this actual paired server.
                ws = observed["workspace"]
                probe_query={"operation":"list","projectId":ws["projectId"],"expectedRevision":str(ws["revision"]),
                             "enrollment":synthetic_identity(),"selection":None}
                check(exact_memory_query(probe_query)=="list","valid-shaped-stock-refusal-probe")
                expected_probe = True
                result = page.evaluate("""async q => {
                const res = await fetch('/api/v1/agent-memory', {method:'POST',
                    credentials:'same-origin', mode:'same-origin', redirect:'error',
                    headers:{'Content-Type':'application/json'}, body:JSON.stringify(q)});
                return {status:res.status, body:await res.text()};
            }""", probe_query)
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
                expect(dialog.locator("#agent-memory-entry-slot,#agent-memory-panel-slot")).to_have_count(0)
                page.wait_for_timeout(QUIET)
                mark(REMOTE_CASE)
                closing = True
                context.close()
                context = None
                stock_identity_ledger(observed_objects,routed_objects,response_objects,closed_objects)
                check(not faults and Counter(issued)==Counter(requests) and Counter((m,p) for m,p,_ in responses)==Counter(requests) and requests.count(("POST", MEMORY)) == 1
                      and responses.count(("POST", MEMORY, 405)) == 1
                      and responses.count(("GET", WORKSPACE, 200)) >= 2
                      and ("GET", "/api/v1/events", 200) in responses
                      and len(closed_events) <= requests.count(("GET", "/api/v1/events"))
                      and all(m == "GET" or (m == "POST" and p == MEMORY) for m, p in requests),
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
        raise SystemExit("Agent memory QA NOT_RUN: reviewed release kit or executable prerequisite unavailable") from None
    # Import only the exact reviewed existing paired helper after preflight.
    sys.dont_write_bytecode=True
    sys.path.insert(0, str(args.qa_root / "ui/tests"))
    import browser as helpers
    require(Path(helpers.__file__).resolve() == (args.qa_root / "ui/tests/browser.py").resolve(),
            "reviewed-helper-import")
    args.out.mkdir(mode=0o700)
    report = {"kit": pins, "scope": "Actual Linux Embedded persisted Store + Release WASM/Chromium",
              "desktopMenuNotifications": "Simulated exact native PREFLIGHT/CANCEL only; no OS chooser or WebView2.",
              "windows": "NOT_RUN", "provider": "NOT_RUN", "originalCookieExpiry": "NOT_RUN: separate existing native cfg(test) original-cookie commit/expiry oracle; no bridge bypass",
              "laterTurn": "Fixed synthetic durable later-turn fixture, not a provider continuation",
              "memoryCaptureOrRecall": "NOT_IMPLEMENTED_BY_C2c; not tested",
              "secureErasure": "NOT_CLAIMED", "nativeWindowsRestart": "NOT_RUN", "oldPairDelayedDenial": "NOT_RUN: legitimate pending guard prevents native rebind",
              "namedDomFaults":"Retained row/Text handles and presentation-only detach/reinsert/move; actual trusted click and unchanged host responses.",
              "performance": "NOT_RUN", "cases": [], "scenarios": [], "complete": False}
    provisional = []
    browser_closed=False;playwright_closed=False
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
                browser_closed=True
        # The Playwright context must also exit successfully. Its shutdown
        # failure must never promote previously collected provisional rows.
        playwright_closed=True
    except Exception:
        report["runnerFailure"] = "browser-or-fixture-incomplete"
    expected = (*MAIN_CASES, *LOST_CASES, REMOTE_CASE)
    same_kit=False
    try:
        same_kit = preflight(args) == pins
    except Exception:
        pass
    all_scenarios=(not report["scenarios"] and
                   tuple(r["scenario"] for r in provisional)==("main","lost","paired-negative") and
                   tuple(row["id"] for r in provisional for row in r["cases"])==expected)
    # A globally incomplete run leaves diagnostic request, fixture and
    # video witnesses intact, with zero promoted/passing labels or counts.
    qualified=(same_kit and browser_closed and playwright_closed and all_scenarios and "runnerFailure" not in report)
    report["postflight"] = {"qualified": qualified, "sameReviewedKit": same_kit,
                            "browserClosed":browser_closed,"playwrightClosed":playwright_closed,
                            "allScenariosSettled":all_scenarios}
    for result in provisional:
        result["verdict"] = "PASS" if qualified else "UNQUALIFIED_GLOBAL_RUN"
        result["passingCaseRowsPublished"] = len(result["cases"]) if qualified else 0
        for row in result["cases"]:
            row["verdict"] = result["verdict"]
            report["cases"].append(row)
        report["scenarios"].append(result)
    report["complete"] = (qualified
                          and tuple(row["id"] for row in report["cases"]) == expected
                          and all(row["verdict"] == "PASS" for row in report["cases"]))
    (args.out / "cases.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    if not report["complete"]:
        raise SystemExit("Agent memory QA incomplete; see private case receipt without raw bodies/tickets")
    print(f"PASS: {len(report['cases'])} qualified owner-saved agent-statement states; Linux fixture, not Windows or provider acceptance.")


if __name__ == "__main__":
    main()
