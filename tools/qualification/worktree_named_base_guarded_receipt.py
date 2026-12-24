r"""Offline integrity verifier for the exact guarded L6-047 keyboard receipt.

This supports only the reviewed named-base reopen-reset driver, not L6-080
repository context or other Worktree journeys. The driver emits a flat
receipt without case ID, completion, platform, media size or process exit.
The reviewer independently supplies the L6-047 plan, exact fixture OIDs
and keyboard trace, run identity and both manifest SHA-256 values. The
trace is evidence of recorded claims, not independent keyboard observation.

Before importing the candidate driver, run trusted browser_kit_preflight.py
on the complete immutable product and QA exports, independently reviewed
manifest and tree IDs, actual executable server and exactly five assets.
This journey uses no extra fixture binary. Establish source-to-build,
actual execution and visual/recording provenance separately.

The receipt manifest pins the fixed approved driver and four helpers,
candidate/product/QA tree IDs, preflight manifest digest, exact named base
source, branch, selectedBase, primaryHead, keys and all actual artifacts.
The separate driver kit keeps its original four-field schema.
Reviewer-held process-exit.txt is exactly 0 LF captured after the run;
it is not an emitted report field or cryptographic execution attestation.

  python3 -B tools/qualification/worktree_named_base_guarded_receipt.py "$RECEIPT" \
    --manifest-sha256 "$RECEIPT_DIGEST" --candidate "$PRODUCT_COMMIT" \
    --tree "$PRODUCT_TREE" --qa-tree "$QA_TREE" \
    --preflight-manifest "$KIT_MANIFEST" --preflight-manifest-sha256 "$KIT_DIGEST" \
    --product-root "$PRODUCT_ROOT" --qa-root "$QA_ROOT" --packet "$OUTPUT" \
    --server "$SERVER" --dist "$DIST" --kit "$DRIVER_KIT"

Use trusted verifier modules outside candidate source roots. A nonempty
clip with matching digest is not proof of media playback, actual focus,
visual correctness, native pointer input, Windows, provider behavior or
product qualification. No source, executable or clip is executed here.
"""
import argparse
from pathlib import Path
import sys

import browser_kit_preflight as preflight
import browser_receipt as common

KIND = "dreaming-worktree-named-base-guarded-receipt"
CASE_ID = "L6-047"
DRIVER_PATH = "ui/tests/worktree_named_base_input.py"
NAMED_BASE_SOURCE = "ca26914971ac2c93579f77505dd60f5aaaf3f1d8"
BRANCH = "fixture/older-base"
SCOPE = "Paired Linux Chromium; keyboard selector only, native pointer NOT_RUN."
HELPERS = ("browser.py", "worktree_cleanup_preview.py",
           "worktrees_manager.py", "worktree_read_guard.py")
# Source-only approved historical QA successor 27881e25; not an app build pin.
APPROVED_DRIVER = {
    "bytes": 8976,
    "sha256": "641fc07d09b3ac1dcc734c8ad5b9ec37db87e22c2e665cd3debc433055b5ac30",
}
APPROVED_HELPERS = {
    "browser.py": {
        "bytes": 63114,
        "sha256": "7295a7bf7c7c6520dc2c81a9a231ae801119aaf9ba8beda4be4201cfb9279ada",
    },
    "worktree_cleanup_preview.py": {
        "bytes": 9491,
        "sha256": "39d675b47d8c7e924bbaf0d7aff6c4cca394d1da40433d27a8eaf330a6386bed",
    },
    "worktrees_manager.py": {
        "bytes": 11912,
        "sha256": "7cb4fbd801cd9b005c62e4a8d38fac6acdb7b99c801f24e07760667a3efeb628",
    },
    "worktree_read_guard.py": {
        "bytes": 624,
        "sha256": "97aadb158aefdb0c41017e74db00e8a0c1eceab2f1be21c14313b5e3dd3b7fc3",
    },
}
MANIFEST_FIELDS = ("schema kind candidate tree qaTree preflightManifestSha256 profile platform browser "
                   "caseIds namedBaseSource branch selectedBase primaryHead keys "
                   "server driver kit report video exit assets helpers")
REPORT_FIELDS = ("candidate namedBaseSource profile browser sha256 keyboard pointer keys branch "
                 "selectedBase primaryHead inventoryReads createPosts blockedCreateAttempts "
                 "gitStateUnchanged videoSha256 scope")
KIT_FIELDS = "revision profile namedBaseSource sha256"
EXIT_LIMIT = 32
KEY_PREFIX = ["Tab", "Tab", "Enter", "Shift+Tab", "Alt+ArrowDown"]
# Commit native selection; Cancel; reopen; Cancel. Actual DOM/focus is not attested.
KEY_SUFFIX = ["Enter", "Tab", "Enter", "Enter", "Enter"]


def pins(data):
    return {"server": data["server"]["sha256"],
            **{name: data["assets"][name]["sha256"] for name in common.ASSETS}}


def key_trace(keys):
    common.require(isinstance(keys, list), "Invalid named-base keyboard trace")
    count = len(keys) - len(KEY_PREFIX) - len(KEY_SUFFIX)
    # HEAD is option zero; local branch choices come from at most 96 refs.
    common.require(1 <= count <= 96
                   and keys == KEY_PREFIX + ["ArrowDown"] * count + KEY_SUFFIX,
                   "Invalid named-base keyboard/reopen trace")


def manifest(data, candidate, tree, qa_tree, preflight_manifest_sha256):
    common.shape(data, MANIFEST_FIELDS, "guarded named-base manifest")
    common.require(type(data["schema"]) is int and data["schema"] == 1 and data["kind"] == KIND,
                   "Unsupported guarded named-base manifest")
    for value, label in ((candidate, "expected candidate"), (tree, "expected product tree"),
                         (qa_tree, "expected QA tree")):
        common.hash_value(value, 40, label)
    common.hash_value(preflight_manifest_sha256, 64, "independently reviewed preflight manifest")
    common.require(data["candidate"] == candidate and data["tree"] == tree
                   and data["qaTree"] == qa_tree
                   and data["preflightManifestSha256"] == preflight_manifest_sha256,
                   "Candidate, tree or preflight differs from independently expected source")
    common.require(data["profile"] == "release" and common.nonempty(data["platform"])
                   and data["platform"].startswith("Linux-") and common.nonempty(data["browser"]),
                   "Expected independently reviewed release Linux Chromium scope")
    common.require(data["caseIds"] == [CASE_ID] and data["namedBaseSource"] == NAMED_BASE_SOURCE
                   and data["branch"] == BRANCH, "Unexpected planned case or named-base source")
    selected, primary = data["selectedBase"], data["primaryHead"]
    common.require(isinstance(selected, str) and isinstance(primary, str)
                   and len(selected) in (40, 64) and len(primary) == len(selected),
                   "Reviewed fixture commit OIDs must have the same supported width")
    for key in ("selectedBase", "primaryHead"):
        common.hash_value(data[key], len(selected), "reviewed " + key)
    common.require(selected != primary, "Reviewed named-base and primary commit must differ")
    key_trace(data["keys"])
    common.shape(data["assets"], " ".join(common.ASSETS), "asset pins")
    common.shape(data["helpers"], " ".join(HELPERS), "guarded helper pins")
    for name in common.ASSETS:
        common.pin(data["assets"][name], common.ASSET_LIMIT, name)
    for name in HELPERS:
        common.pin(data["helpers"][name], common.SOURCE_LIMIT, name)
    for name, limit in (("server", common.BINARY_LIMIT), ("driver", common.SOURCE_LIMIT),
                        ("kit", common.MANIFEST_LIMIT), ("report", common.REPORT_LIMIT),
                        ("video", common.VIDEO_LIMIT), ("exit", EXIT_LIMIT)):
        common.pin(data[name], limit, name)
    common.require(data["driver"] == APPROVED_DRIVER,
                   "Driver is not the exact approved named-base reopen-reset source")
    common.require(data["helpers"] == APPROVED_HELPERS,
                   "Helpers are not the exact approved guarded named-base sources")


def inspect_kit(kit, reviewed):
    common.shape(kit, KIT_FIELDS, "reviewed named-base driver kit")
    common.require(kit["revision"] == reviewed["candidate"] and kit["profile"] == reviewed["profile"]
                   and kit["namedBaseSource"] == NAMED_BASE_SOURCE
                   and kit["sha256"] == pins(reviewed), "Reviewed named-base driver kit mismatch")


def inspect(report, reviewed):
    common.shape(report, REPORT_FIELDS, "guarded named-base report")
    for key in ("candidate", "namedBaseSource", "profile", "browser", "branch",
                "selectedBase", "primaryHead", "keys"):
        common.require(report[key] == reviewed[key], "Receipt scope or trace mismatch: " + key)
    common.require(report["scope"] == SCOPE and report["keyboard"] == "PASS"
                   and report["pointer"] == "NOT_RUN", "Unsupported named-base recording scope")
    common.require(report["sha256"] == pins(reviewed), "Receipt server or asset inventory mismatch")
    for key, count in (("inventoryReads", 1), ("createPosts", 0), ("blockedCreateAttempts", 0)):
        common.require(type(report[key]) is int and report[key] == count,
                       "Unexpected named-base request count: " + key)
    common.require(report["gitStateUnchanged"] is True, "Recorded fixture Git state was not unchanged")
    common.require(report["videoSha256"] == reviewed["video"]["sha256"], "Receipt video digest mismatch")


def verify(reviewed_manifest, manifest_sha256, candidate, tree, qa_tree, *,
           preflight_manifest, preflight_manifest_sha256, product_root, qa_root,
           packet, server, dist, kit):
    """Compare only independently reviewed source/receipt/artifact identities."""
    common.require(sys.platform.startswith("linux"), "This offline verifier requires Linux")
    common.hash_value(manifest_sha256, 64, "independently reviewed receipt manifest")
    reviewed_manifest, packet, qa_root, kit = map(
        preflight.explicit_path, (reviewed_manifest, packet, qa_root, kit))
    digest, raw = common.read_local(reviewed_manifest, common.MANIFEST_LIMIT,
                                    "guarded named-base manifest", keep=True)
    common.require(digest == manifest_sha256, "Receipt manifest differs from independently reviewed digest")
    reviewed = common.decode(raw)
    manifest(reviewed, candidate, tree, qa_tree, preflight_manifest_sha256)
    try:
        checked = preflight.verify(preflight_manifest, preflight_manifest_sha256, tree, qa_tree,
                                   product_root=product_root, qa_root=qa_root,
                                   server=server, fixture=None, dist=dist)
    except (OSError, RecursionError):
        raise ValueError("Cannot check the explicit browser kit") from None
    common.require(checked["productTree"] == tree and checked["qaTree"] == qa_tree
                   and checked["driver"] == DRIVER_PATH and checked["fixturePinned"] is False,
                   "Preflight does not bind the exact guarded named-base journey")
    raw = common.artifact(reviewed["exit"], packet / "process-exit.txt",
                          EXIT_LIMIT, "process exit", keep=True)
    common.require(raw == b"0\n", "Reviewed capture process did not have exact zero exit record")
    raw = common.artifact(reviewed["report"], packet / "cases.json",
                          common.REPORT_LIMIT, "report", keep=True)
    inspect(common.decode(raw), reviewed)
    raw = common.artifact(reviewed["kit"], kit, common.MANIFEST_LIMIT, "driver kit", keep=True)
    inspect_kit(common.decode(raw), reviewed)
    for name, path, limit in (
            ("server", server, common.BINARY_LIMIT),
            ("driver", qa_root / DRIVER_PATH, common.SOURCE_LIMIT),
            ("video", packet / "journey.webm", common.VIDEO_LIMIT)):
        common.artifact(reviewed[name], path, limit, name)
    for name in common.ASSETS:
        common.artifact(reviewed["assets"][name], Path(dist) / name, common.ASSET_LIMIT, name)
    for name in HELPERS:
        common.artifact(reviewed["helpers"][name], qa_root / "ui/tests" / name,
                        common.SOURCE_LIMIT, name)
    return {"candidate": candidate, "tree": tree, "qaTree": qa_tree, "caseIds": [CASE_ID]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--manifest-sha256", required=True)
    parser.add_argument("--candidate", required=True)
    parser.add_argument("--tree", required=True)
    parser.add_argument("--qa-tree", required=True)
    parser.add_argument("--preflight-manifest", type=Path, required=True)
    parser.add_argument("--preflight-manifest-sha256", required=True)
    for name in ("product-root", "qa-root", "packet", "server", "dist", "kit"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    try:
        result = verify(args.manifest, args.manifest_sha256, args.candidate, args.tree, args.qa_tree,
                        preflight_manifest=args.preflight_manifest,
                        preflight_manifest_sha256=args.preflight_manifest_sha256,
                        product_root=args.product_root, qa_root=args.qa_root,
                        packet=args.packet, server=args.server, dist=args.dist, kit=args.kit)
    except (ValueError, OSError, RecursionError):
        parser.exit(1, "Integrity rejected: invalid guarded named-base manifest or byte/receipt mismatch\n")
    print("Integrity matched:", result["candidate"], result["tree"], result["qaTree"],
          "1 separately reviewed guarded planned case ID.")
    print("Byte/tree/receipt check only; not execution, source-build provenance, actual keyboard focus,"
          " visual, media playback or product acceptance.")


if __name__ == "__main__":
    main()
