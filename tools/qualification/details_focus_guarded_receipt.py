r"""Offline integrity verifier for the exact guarded Details focus driver (Linux).

The original details_focus_receipt.py remains a different, fixed source
contract. This successor never accepts the original or a caller-selected
driver, helper, or guard. It uses the same original report/AX/case schema.

Use separately reviewed receipt and browser-kit manifest digests and separate
expected product commit, product tree and QA tree. The guarded manifest
retains the original fields and adds qaTree, preflightManifestSha256 and
guardHelper ({bytes, sha256}); its kind is dreaming-details-focus-guarded-receipt.

Before any driver import, run the trusted browser_kit_preflight.py with the
reviewed kit manifest/digest and expected product+QA trees, explicit stable
clean source roots, server and DIST (no fixture for this Details journey).
Separately prove the actual build and qualified recording. After capture:

  python3 -B tools/qualification/details_focus_guarded_receipt.py "$RECEIPT" \
    --manifest-sha256 "$RECEIPT_DIGEST" --candidate "$PRODUCT_COMMIT" \
    --tree "$PRODUCT_TREE" --qa-tree "$QA_TREE" \
    --preflight-manifest "$KIT" --preflight-manifest-sha256 "$KIT_DIGEST" \
    --product-root "$PRODUCT_ROOT" --qa-root "$QA_ROOT" \
    --packet "$OUTPUT" --server "$SERVER" --dist "$DIST"

The trusted verifier modules are not loaded from either candidate source
root. The post-capture preflight recheck and fixed artifact byte checks do
not attest that preflight occurred before capture, prove a source-to-build
chain, execution, visual/AX/OS behavior or media playback.
"""
import argparse
from pathlib import Path
import sys

import browser_kit_preflight as kit
import browser_receipt as common
import details_focus_receipt as original

KIND = "dreaming-details-focus-guarded-receipt"
CASE_ID = "details-settings-html-modal-ownership"
DRIVER_PATH = "ui/tests/details_focus_ownership.py"
HELPER_PATH = "ui/tests/browser.py"
GUARD_PATH = "ui/tests/details_post_guard.py"
APPROVED_DRIVER = {
    "bytes": 11725,
    "sha256": "e60944c841b3239b4423c92b53105ff6d4acf3f17acc135279cf0283dc53c63a",
}
APPROVED_BROWSER_HELPER = {
    "bytes": 63114,
    "sha256": "7295a7bf7c7c6520dc2c81a9a231ae801119aaf9ba8beda4be4201cfb9279ada",
}
APPROVED_GUARD_HELPER = {
    "bytes": 684,
    "sha256": "2be6c0538205c2151fc06314e059fa443ca15a19f100fc985b4a025a0a51af60",
}
MANIFEST_FIELDS = ("schema kind candidate tree qaTree preflightManifestSha256 "
                   "profile platform browser caseIds server driver helper guardHelper "
                   "assets report video")


def manifest(data, candidate, tree, qa_tree, preflight_manifest_sha256):
    common.shape(data, MANIFEST_FIELDS, "Guarded Details manifest")
    common.require(type(data["schema"]) is int and data["schema"] == 1 and data["kind"] == KIND,
                   "Unsupported guarded Details manifest")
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
                   "Expected release Linux Chromium scope")
    common.require(data["caseIds"] == [CASE_ID], "Unsupported Details case plan")
    common.shape(data["assets"], " ".join(common.ASSETS), "asset pins")
    for name in common.ASSETS:
        common.pin(data["assets"][name], common.ASSET_LIMIT, name)
    for name, limit in (("server", common.BINARY_LIMIT), ("driver", common.SOURCE_LIMIT),
                        ("helper", common.SOURCE_LIMIT), ("guardHelper", common.SOURCE_LIMIT),
                        ("report", common.REPORT_LIMIT), ("video", common.VIDEO_LIMIT)):
        common.pin(data[name], limit, name)
    common.require(data["driver"] == APPROVED_DRIVER, "Driver is not the exact approved guarded Details source")
    common.require(data["helper"] == APPROVED_BROWSER_HELPER, "Browser helper is not the exact approved source")
    common.require(data["guardHelper"] == APPROVED_GUARD_HELPER, "POST guard helper is not the exact approved source")


def verify(reviewed_manifest, manifest_sha256, candidate, tree, qa_tree, *,
           preflight_manifest, preflight_manifest_sha256, product_root, qa_root,
           packet, server, dist):
    """Verify exact local bytes and report structure, not execution."""
    common.require(sys.platform.startswith("linux"), "This offline verifier requires Linux")
    common.hash_value(manifest_sha256, 64, "independently reviewed receipt manifest")
    # Absolute explicit local paths; neither manifest may choose filenames.
    reviewed_manifest = kit.explicit_path(reviewed_manifest)
    packet = kit.explicit_path(packet)
    qa_root = kit.explicit_path(qa_root)
    value, raw = common.read_local(reviewed_manifest, common.MANIFEST_LIMIT,
                                   "guarded Details receipt manifest", keep=True)
    common.require(value == manifest_sha256, "Receipt manifest differs from independently reviewed digest")
    reviewed = common.decode(raw)
    manifest(reviewed, candidate, tree, qa_tree, preflight_manifest_sha256)

    # Repeat the independent complete byte/tree preflight on the same explicit
    # roots and artifacts. This is not evidence of when a prior run occurred.
    try:
        checked = kit.verify(preflight_manifest, preflight_manifest_sha256, tree, qa_tree,
                             product_root=product_root, qa_root=qa_root,
                             server=server, fixture=None, dist=dist)
    except (OSError, RecursionError):
        raise ValueError("Cannot check the explicit browser kit") from None
    common.require(checked["productTree"] == tree and checked["qaTree"] == qa_tree
                   and checked["driver"] == DRIVER_PATH and checked["fixturePinned"] is False,
                   "Preflight does not bind the exact guarded Details journey")

    # The validated manifest still must describe the exact actual report,
    # server, fixed source files, five assets and nonempty video. Keep the
    # original report's strict positive-case semantics and schema untouched.
    report = common.artifact(reviewed["report"], packet / "cases.json",
                             common.REPORT_LIMIT, "report", keep=True)
    original.inspect(common.decode(report), reviewed)
    for name, path, limit in (
            ("server", server, common.BINARY_LIMIT),
            ("driver", qa_root / DRIVER_PATH, common.SOURCE_LIMIT),
            ("helper", qa_root / HELPER_PATH, common.SOURCE_LIMIT),
            ("guardHelper", qa_root / GUARD_PATH, common.SOURCE_LIMIT),
            ("video", packet / "journey.webm", common.VIDEO_LIMIT)):
        common.artifact(reviewed[name], path, limit, name)
    for name in common.ASSETS:
        common.artifact(reviewed["assets"][name], Path(dist) / name, common.ASSET_LIMIT, name)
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
    for name in ("product-root", "qa-root", "packet", "server", "dist"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    try:
        result = verify(args.manifest, args.manifest_sha256, args.candidate, args.tree, args.qa_tree,
                        preflight_manifest=args.preflight_manifest,
                        preflight_manifest_sha256=args.preflight_manifest_sha256,
                        product_root=args.product_root, qa_root=args.qa_root,
                        packet=args.packet, server=args.server, dist=args.dist)
    except (ValueError, OSError, RecursionError):
        parser.exit(1, "Integrity rejected: invalid guarded Details manifest or byte/receipt mismatch\n")
    print("Integrity matched:", result["candidate"], result["tree"], result["qaTree"],
          "1 reviewed guarded Details case ID.")
    print("Byte/tree/receipt check only; not execution, source-build provenance, "
          "AX/visual verification, media playback or product acceptance.")


if __name__ == "__main__":
    main()
