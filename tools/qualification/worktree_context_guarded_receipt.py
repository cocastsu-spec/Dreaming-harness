r"""Offline integrity verifier for the exact guarded Worktrees context driver.

Separate L6-080 receipt contract for the reviewed checkout-create fence.
The original worktree_context_receipt.py remains unchanged and fixed to
the original driver. The new flat report adds blockedCreateAttempts, not
completion, case ID, platform, media size, process-exit or all-write proof.
The guard covers checkout-create POST attempts only, not a network firewall.

Before any candidate driver import, run the trusted browser_kit_preflight.py
with separately reviewed manifest digest and expected product/QA tree IDs
on complete stable source exports, actual executable server and exact five
release assets. No additional fixture binary is used by this journey.
Establish actual source-to-build and recording provenance separately.

The independently held receipt manifest adds qaTree and
preflightManifestSha256 to the old shape, uses the new kind, binds four
exact source helpers (including worktree_read_guard.py) and only the fixed
guarded driver. The original four-field driver kit is a separate file.
Reviewer-held process-exit.txt is exactly 0 LF, captured after the driver
process exits; this is not an emitted report field or execution attestation.

  python3 -B tools/qualification/worktree_context_guarded_receipt.py "$RECEIPT" \
    --manifest-sha256 "$RECEIPT_DIGEST" --candidate "$PRODUCT_COMMIT" \
    --tree "$PRODUCT_TREE" --qa-tree "$QA_TREE" \
    --preflight-manifest "$KIT_MANIFEST" --preflight-manifest-sha256 "$KIT_DIGEST" \
    --product-root "$PRODUCT_ROOT" --qa-root "$QA_ROOT" --packet "$OUTPUT" \
    --server "$SERVER" --dist "$DIST" --kit "$DRIVER_KIT"

Use trusted verifier modules outside the candidate source roots. This
post-capture byte/tree check does not attest earlier preflight, actual
execution, a build lineage, playable video, visual/HTML-escaping correctness,
Windows, provider behavior or product acceptance.
"""
import argparse
from pathlib import Path
import sys

import browser_kit_preflight as preflight
import browser_receipt as common
import worktree_context_receipt as original

KIND = "dreaming-worktree-context-guarded-receipt"
CASE_ID = "L6-080"
DRIVER_PATH = "ui/tests/worktree_repository_context.py"
HELPERS = (*original.HELPERS, "worktree_read_guard.py")
APPROVED_DRIVER = {
    "bytes": 6459,
    "sha256": "227ed8591328427beb3b7bf9dfed77ab76ab8d0277aefc5b386c9baa635031b8",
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
MANIFEST_FIELDS = original.MANIFEST_FIELDS + " qaTree preflightManifestSha256"
REPORT_FIELDS = original.REPORT_FIELDS + " blockedCreateAttempts"


def manifest(data, candidate, tree, qa_tree, preflight_manifest_sha256):
    common.shape(data, MANIFEST_FIELDS, "guarded worktree context manifest")
    common.require(type(data["schema"]) is int and data["schema"] == 1 and data["kind"] == KIND,
                   "Unsupported guarded worktree context manifest")
    common.hash_value(candidate, 40, "expected candidate")
    common.hash_value(tree, 40, "expected product tree")
    common.hash_value(qa_tree, 40, "expected QA tree")
    common.hash_value(preflight_manifest_sha256, 64, "independently reviewed preflight manifest")
    common.require(data["candidate"] == candidate and data["tree"] == tree
                   and data["qaTree"] == qa_tree,
                   "Candidate or tree differs from independently expected source")
    common.require(data["preflightManifestSha256"] == preflight_manifest_sha256,
                   "Receipt does not bind the independently reviewed preflight manifest")
    common.require(data["profile"] == "release" and common.nonempty(data["platform"])
                   and data["platform"].startswith("Linux-") and common.nonempty(data["browser"]),
                   "Expected independently reviewed release Linux Chromium scope")
    common.require(data["caseIds"] == [CASE_ID]
                   and data["repositoryContextSource"] == original.CONTEXT_SOURCE,
                   "Unexpected planned case or repository context source")
    common.shape(data["assets"], " ".join(common.ASSETS), "asset pins")
    common.shape(data["helpers"], " ".join(HELPERS), "guarded helper pins")
    for name in common.ASSETS:
        common.pin(data["assets"][name], common.ASSET_LIMIT, name)
    for name in HELPERS:
        common.pin(data["helpers"][name], common.SOURCE_LIMIT, name)
    for name, limit in (("server", common.BINARY_LIMIT), ("driver", common.SOURCE_LIMIT),
                        ("kit", common.MANIFEST_LIMIT), ("report", common.REPORT_LIMIT),
                        ("video", common.VIDEO_LIMIT), ("exit", original.EXIT_LIMIT)):
        common.pin(data[name], limit, name)
    common.require(data["driver"] == APPROVED_DRIVER,
                   "Driver is not the exact approved guarded worktree source")
    common.require(data["helpers"] == APPROVED_HELPERS,
                   "Helpers are not the exact approved guarded worktree sources")


def inspect(report, reviewed):
    common.shape(report, REPORT_FIELDS, "guarded worktree context report")
    common.require(type(report["blockedCreateAttempts"]) is int
                   and report["blockedCreateAttempts"] == 0,
                   "Unexpected blocked checkout-create attempts")
    # Exact shape has already been checked. Reuse the original strict report
    # oracle for all retained fields, without changing its old driver contract.
    original.inspect({name: report[name] for name in original.REPORT_FIELDS.split()}, reviewed)


def verify(reviewed_manifest, manifest_sha256, candidate, tree, qa_tree, *,
           preflight_manifest, preflight_manifest_sha256, product_root, qa_root,
           packet, server, dist, kit):
    """Compare independently reviewed source/receipt/artifact identities only."""
    common.require(sys.platform.startswith("linux"), "This offline verifier requires Linux")
    common.hash_value(manifest_sha256, 64, "independently reviewed receipt manifest")
    reviewed_manifest, packet, qa_root, kit = map(
        preflight.explicit_path, (reviewed_manifest, packet, qa_root, kit))
    digest, raw = common.read_local(reviewed_manifest, common.MANIFEST_LIMIT,
                                    "guarded worktree context manifest", keep=True)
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
                   "Preflight does not bind the exact guarded worktree context journey")
    # Flat receipt may precede successful browser/process shutdown. Keep
    # the independently reviewed exact exit evidence required by the old contract.
    raw = common.artifact(reviewed["exit"], packet / "process-exit.txt",
                          original.EXIT_LIMIT, "process exit", keep=True)
    common.require(raw == b"0\n", "Reviewed capture process did not have exact zero exit record")
    raw = common.artifact(reviewed["report"], packet / "cases.json",
                          common.REPORT_LIMIT, "report", keep=True)
    inspect(common.decode(raw), reviewed)
    raw = common.artifact(reviewed["kit"], kit, common.MANIFEST_LIMIT, "driver kit", keep=True)
    original.inspect_kit(common.decode(raw), reviewed)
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
        parser.exit(1, "Integrity rejected: invalid guarded worktree context manifest or byte/receipt mismatch\n")
    print("Integrity matched:", result["candidate"], result["tree"], result["qaTree"],
          "1 separately reviewed guarded planned case ID.")
    print("Byte/tree/receipt check only; not execution, source-build provenance, HTML escaping, visual,"
          " media playback or product acceptance.")


if __name__ == "__main__":
    main()
