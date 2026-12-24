r"""Offline integrity check for exact Team02 L6-080 repository-context receipt.

Only the source-approved worktree_repository_context.py driver is supported.
Its flat cases.json lacks case ID, completion, platform, media size and process
exit. Do not invent those fields. The reviewer separately supplies the expected
L6-080 plan and Linux run identity, captured exit status after the process
closed, source/build review, and an independently held manifest SHA-256.

Private reviewed manifest schema: schema=1, kind=dreaming-worktree-context-receipt,
candidate/tree (full independently expected product Git IDs), profile=release,
platform/browser (reviewed Linux and browser strings), caseIds=["L6-080"],
repositoryContextSource (exact author source pin), server/driver/kit/report/video/
exit (each {bytes, sha256}), assets (exact five UI names; same pin objects),
helpers (browser.py, worktree_cleanup_preview.py, worktrees_manager.py; same pins).

The reviewer-held "process-exit.txt" contains exactly "0" followed by LF,
captured independently after the qualified invocation exited. It is NOT a
field from the driver or an attestation. The kit is the exact local reviewed
DREAMING_WORKTREE_CONTEXT_KIT input, with revision/profile/repositoryContextSource/
sha256 matching the manifest. All paths are explicit and fixed-name files.

  python3 -B tools/qualification/worktree_context_receipt.py "$REVIEWED_MANIFEST" \
    --manifest-sha256 "$REVIEWED_DIGEST" --candidate "$PRODUCT_COMMIT" \
    --tree "$PRODUCT_TREE" --packet "$OUTPUT" --server "$SERVER" \
    --dist "$DIST" --drivers "$REVIEWED_DRIVER_DIR" --kit "$REVIEWED_KIT"

Do not replace pins to accept unreviewed evidence. This checks bytes and recorded
claims only. It cannot establish actual execution, source-build provenance,
playable video, visual correctness, HTML metacharacter escaping, or Windows.
"""
import argparse
from pathlib import Path
import sys

import browser_receipt as common

KIND = "dreaming-worktree-context-receipt"
CASE_ID = "L6-080"
DRIVER_NAME = "worktree_repository_context.py"
APPROVED_DRIVER = {
    "bytes": 5856,
    "sha256": "652e9f020725984d676e09ee9b753c1c5a3c8995382e394a102a41bd6ada9b54",
}
CONTEXT_SOURCE = "520135759ce7fbfb041c6b69827c72f95923df6f"
HELPERS = ("browser.py", "worktree_cleanup_preview.py", "worktrees_manager.py")
SCOPE = "Paired Linux Chromium; ordinary Unicode repository label, no peer or authority cases."
MANIFEST_FIELDS = ("schema kind candidate tree profile platform browser caseIds "
                   "repositoryContextSource server driver kit report video exit assets helpers")
REPORT_FIELDS = ("candidate repositoryContextSource profile browser sha256 rows "
                 "inventoryReads worktreeWrites videoSha256 scope")
KIT_FIELDS = "revision profile repositoryContextSource sha256"
EXIT_LIMIT = 32


def pins(data):
    return {"server": data["server"]["sha256"],
            **{name: data["assets"][name]["sha256"] for name in common.ASSETS}}


def manifest(data, candidate, tree):
    common.shape(data, MANIFEST_FIELDS, "worktree context manifest")
    common.require(type(data["schema"]) is int and data["schema"] == 1 and data["kind"] == KIND,
                   "Unsupported worktree context receipt manifest")
    common.hash_value(candidate, 40, "expected candidate")
    common.hash_value(tree, 40, "expected tree")
    common.require(data["candidate"] == candidate and data["tree"] == tree,
                   "Candidate or tree differs from independently expected source")
    common.require(data["profile"] == "release" and common.nonempty(data["platform"])
                   and data["platform"].startswith("Linux-") and common.nonempty(data["browser"]),
                   "Expected independently reviewed release Linux Chromium scope")
    common.require(data["caseIds"] == [CASE_ID] and data["repositoryContextSource"] == CONTEXT_SOURCE,
                   "Unexpected planned case or repository context source")
    common.shape(data["assets"], " ".join(common.ASSETS), "asset pins")
    common.shape(data["helpers"], " ".join(HELPERS), "helper pins")
    for name in common.ASSETS:
        common.pin(data["assets"][name], common.ASSET_LIMIT, name)
    for name in HELPERS:
        common.pin(data["helpers"][name], common.SOURCE_LIMIT, name)
    for name, limit in (("server", common.BINARY_LIMIT), ("driver", common.SOURCE_LIMIT),
                        ("kit", common.MANIFEST_LIMIT), ("report", common.REPORT_LIMIT),
                        ("video", common.VIDEO_LIMIT), ("exit", EXIT_LIMIT)):
        common.pin(data[name], limit, name)
    common.require(data["driver"] == APPROVED_DRIVER, "Driver is not the exact approved worktree source")


def inspect_kit(kit, reviewed):
    common.shape(kit, KIT_FIELDS, "reviewed worktree kit")
    common.require(kit["revision"] == reviewed["candidate"] and kit["profile"] == reviewed["profile"]
                   and kit["repositoryContextSource"] == CONTEXT_SOURCE
                   and kit["sha256"] == pins(reviewed), "Reviewed worktree kit mismatch")


def inspect(report, reviewed):
    common.shape(report, REPORT_FIELDS, "worktree context report")
    for key in ("candidate", "profile", "browser", "repositoryContextSource"):
        common.require(report[key] == reviewed[key], "Receipt scope mismatch: " + key)
    common.require(report["scope"] == SCOPE, "Unsupported repository context recording scope")
    common.require(report["sha256"] == pins(reviewed), "Receipt server or asset inventory mismatch")
    rows = report["rows"]
    common.require(isinstance(rows, list) and all(type(n) is int for n in rows)
                   and rows == [2, 1, 0, 2], "Wrong worktree filter row sequence")
    common.require(type(report["inventoryReads"]) is int and report["inventoryReads"] == 1
                   and type(report["worktreeWrites"]) is int and report["worktreeWrites"] == 0,
                   "Unexpected inventory read or worktree endpoint write count")
    common.require(report["videoSha256"] == reviewed["video"]["sha256"], "Receipt video digest mismatch")


def verify(reviewed_manifest, manifest_sha256, candidate, tree, *, packet, server, dist,
           drivers, kit):
    """Verify a separately reviewed post-capture record and explicit pinned files."""
    common.require(sys.platform.startswith("linux"), "This offline verifier requires Linux")
    common.hash_value(manifest_sha256, 64, "independently reviewed manifest")
    value, raw = common.read_local(reviewed_manifest, common.MANIFEST_LIMIT, "manifest", keep=True)
    common.require(value == manifest_sha256, "Manifest differs from independently reviewed digest")
    reviewed = common.decode(raw)
    manifest(reviewed, candidate, tree)

    packet, dist, drivers = map(Path, (packet, dist, drivers))
    # A flat report may have been written before browser.close() failed.
    # The independently observed post-exit record must also be present.
    raw = common.artifact(reviewed["exit"], packet / "process-exit.txt", EXIT_LIMIT,
                          "process exit", keep=True)
    common.require(raw == b"0\n", "Reviewed capture process did not have exact zero exit record")
    raw = common.artifact(reviewed["report"], packet / "cases.json", common.REPORT_LIMIT,
                          "report", keep=True)
    inspect(common.decode(raw), reviewed)
    raw = common.artifact(reviewed["kit"], kit, common.MANIFEST_LIMIT, "kit", keep=True)
    inspect_kit(common.decode(raw), reviewed)
    for name, path, limit in (
            ("server", server, common.BINARY_LIMIT),
            ("driver", drivers / DRIVER_NAME, common.SOURCE_LIMIT),
            ("video", packet / "journey.webm", common.VIDEO_LIMIT)):
        common.artifact(reviewed[name], path, limit, name)
    for name in common.ASSETS:
        common.artifact(reviewed["assets"][name], dist / name, common.ASSET_LIMIT, name)
    for name in HELPERS:
        common.artifact(reviewed["helpers"][name], drivers / name, common.SOURCE_LIMIT, name)
    return {"candidate": candidate, "tree": tree, "caseIds": [CASE_ID]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--manifest-sha256", required=True, help="Separately held, reviewed digest")
    parser.add_argument("--candidate", required=True, help="Independently expected full product commit")
    parser.add_argument("--tree", required=True, help="Independently expected full product tree")
    for name in ("packet", "server", "dist", "drivers", "kit"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    try:
        result = verify(args.manifest, args.manifest_sha256, args.candidate, args.tree,
                        packet=args.packet, server=args.server, dist=args.dist, drivers=args.drivers,
                        kit=args.kit)
    except ValueError as err:
        parser.exit(1, "Integrity rejected: " + str(err) + "\n")
    print("Integrity matched:", result["candidate"], result["tree"], "1 separately reviewed planned case ID.")
    print("Byte/receipt check only; not execution, source-build provenance, HTML escaping, visual,"
          " media playback or product acceptance.")


if __name__ == "__main__":
    main()
