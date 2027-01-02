r"""Verify one independently reviewed Details focus receipt, offline (Linux).

Only for the exact source-approved details_focus_ownership.py driver. This
is a post-capture byte/structure integrity check, not a driver, source-build
attestation, media decoder, visual/AX/OS oracle, or runtime acceptance.

Reviewer-held JSON manifest fields: schema=1, kind=dreaming-details-focus-receipt,
candidate/tree (full independently expected product Git IDs), profile=release,
platform/browser (exact reviewed strings), caseIds=[details-settings-html-modal-ownership],
server/driver/helper/report/video (each {bytes, sha256}), and assets (exact
five UI names from browser_receipt, each {bytes, sha256}). Review source,
build, actual execution and recordings separately before fixing these pins.

Example (stable private copies, independent reviewed digest and source IDs):
  python3 -B tools/qualification/details_focus_receipt.py "$REVIEWED_MANIFEST" \
    --manifest-sha256 "$REVIEWED_DIGEST" --candidate "$PRODUCT_COMMIT" \
    --tree "$PRODUCT_TREE" --packet "$OUTPUT" --server "$SERVER" \
    --dist "$DIST" --drivers "$REVIEWED_DRIVER_DIR"

The fixed names are cases.json, journey.webm, details_focus_ownership.py
and browser.py. Never regenerate pins to accept an unreviewed receipt.
No binary, driver, browser, Git command or media player is executed.
"""
import argparse
from pathlib import Path
import sys

import browser_receipt as common

KIND = "dreaming-details-focus-receipt"
CASE_ID = "details-settings-html-modal-ownership"
DRIVER_NAME = "details_focus_ownership.py"
APPROVED_DRIVER = {
    "bytes": 11312,
    "sha256": "2a42b19047c26f373fd0cef6e6fc0dbdade803bacd286a5bd5a8130625d1d375",
}
MODE = "Local paired Chromium, HTML-native modality and AX only; no OS/WebView2/AT/provider"
EXPECTED = "Native HTML Settings remains topmost through resize; closing exposes and focuses Details"
TIMEBASE = "approx. monotonic seconds before new_page; not latency"
MANIFEST_FIELDS = ("schema kind candidate tree profile platform browser caseIds "
                   "server driver helper assets report video")
REPORT_FIELDS = ("candidate profile platform server driver assets mode observations "
                 "stage complete browser case video pageErrors")
FACTS = ("settingsKeptFocus settingsStayedExposed detailsUnderlyingAXUnexposed "
         "detailsReturnedFocus redockedFocusRetained unchangedPanel preferencesUnchanged")


def manifest(data, candidate, tree):
    common.shape(data, MANIFEST_FIELDS, "Details manifest")
    common.require(type(data["schema"]) is int and data["schema"] == 1 and data["kind"] == KIND,
                   "Unsupported Details receipt manifest")
    common.hash_value(candidate, 40, "expected candidate")
    common.hash_value(tree, 40, "expected tree")
    common.require(data["candidate"] == candidate and data["tree"] == tree,
                   "Candidate or tree differs from independently expected source")
    common.require(data["profile"] == "release" and common.nonempty(data["platform"])
                   and data["platform"].startswith("Linux-") and common.nonempty(data["browser"]),
                   "Expected release Linux Chromium scope")
    common.require(data["caseIds"] == [CASE_ID], "Unsupported Details case plan")
    common.shape(data["assets"], " ".join(common.ASSETS), "asset pins")
    for name in common.ASSETS:
        common.pin(data["assets"][name], common.ASSET_LIMIT, name)
    for name, limit in (("server", common.BINARY_LIMIT), ("driver", common.SOURCE_LIMIT),
                        ("helper", common.SOURCE_LIMIT), ("report", common.REPORT_LIMIT),
                        ("video", common.VIDEO_LIMIT)):
        common.pin(data[name], limit, name)
    common.require(data["driver"] == APPROVED_DRIVER, "Driver is not the exact approved Details source")


def ax(node, label):
    """Check the exact source's absent/present observation forms."""
    common.require(isinstance(node, dict) and type(node.get("present")) is bool
                   and type(node.get("exposed")) is bool, "Invalid AX observation: " + label)
    if not node["present"]:
        common.shape(node, "present exposed", label)
        common.require(node["exposed"] is False, "Absent AX observation claimed exposed: " + label)
    else:
        common.shape(node, "present exposed role named modal", label)
        common.require((node["role"] is None or isinstance(node["role"], str))
                       and type(node["named"]) is bool
                       and (node["modal"] is None or type(node["modal"]) is bool),
                       "Invalid present AX observation: " + label)


def exposed(node, role, label):
    ax(node, label)
    common.require(node["present"] is True and node["exposed"] is True
                   and node.get("role") == role and node.get("named") is True,
                   "Expected exposed named AX observation: " + label)


def inspect(report, reviewed):
    common.shape(report, REPORT_FIELDS, "Details report")
    common.require(report["complete"] is True and report["stage"] == "complete"
                   and report["pageErrors"] == [], "Incomplete or erroneous Details recording")
    for key in ("candidate", "profile", "platform", "browser"):
        common.require(report[key] == reviewed[key], "Receipt scope mismatch: " + key)
    common.require(report["mode"] == MODE, "Unsupported Details recording mode")
    for name in ("server", "driver"):
        common.require(report[name] == reviewed[name]["sha256"], "Receipt artifact mismatch: " + name)
    common.require(report["assets"] == {name: reviewed["assets"][name]["sha256"]
                                        for name in common.ASSETS},
                   "Receipt asset inventory or digest mismatch")

    video = report["video"]
    common.shape(video, "file sha256 size timebase", "video")
    common.require(type(video["size"]) is int and 0 < video["size"] <= common.VIDEO_LIMIT
                   and video["size"] == reviewed["video"]["bytes"]
                   and video["file"] == "journey.webm"
                   and video["sha256"] == reviewed["video"]["sha256"]
                   and video["timebase"] == TIMEBASE, "Receipt video mismatch")

    case = report["case"]
    common.shape(case, "id expected actual startSeconds endSeconds verdict", "case")
    common.require(case["id"] == CASE_ID and case["verdict"] == "PASS"
                   and case["expected"] == EXPECTED, "Unexpected Details case, verdict or oracle")
    actual = case["actual"]
    common.shape(actual, FACTS + " posts", "case observation")
    common.require(all(actual[name] is True for name in FACTS.split())
                   and type(actual["posts"]) is int and actual["posts"] == 0,
                   "Incomplete or contradictory Details case facts")
    start, end = case["startSeconds"], case["endSeconds"]
    common.require(common.seconds(start) and common.seconds(end) and start < end,
                   "Invalid recording time range")

    observations = report["observations"]
    common.shape(observations, "docked settingsDocked settingsOverlay exposedAfterSettings redocked",
                 "Details observations")
    exposed(observations["docked"], "complementary", "docked")
    for key in ("settingsDocked", "settingsOverlay"):
        pair = observations[key]
        common.shape(pair, "settings details", key)
        exposed(pair["settings"], "dialog", key + " Settings")
        ax(pair["details"], key + " underlying Details")
        common.require(pair["details"]["exposed"] is False, "Underlying Details claimed exposed: " + key)
    after = observations["exposedAfterSettings"]
    exposed(after, "dialog", "after Settings")
    common.require(after["modal"] is True, "After-Settings AX modal missing")
    redocked = observations["redocked"]
    exposed(redocked, "complementary", "redocked")
    common.require(redocked["modal"] is not True, "Redocked AX still modal")


def verify(reviewed_manifest, manifest_sha256, candidate, tree, *, packet, server, dist, drivers):
    """Verify separately reviewed pins, explicit local bytes and exact report structure."""
    common.require(sys.platform.startswith("linux"), "This offline verifier requires Linux")
    common.hash_value(manifest_sha256, 64, "independently reviewed manifest")
    value, raw = common.read_local(reviewed_manifest, common.MANIFEST_LIMIT, "manifest", keep=True)
    common.require(value == manifest_sha256, "Manifest differs from independently reviewed digest")
    reviewed = common.decode(raw)
    manifest(reviewed, candidate, tree)

    packet, dist, drivers = map(Path, (packet, dist, drivers))
    raw = common.artifact(reviewed["report"], packet / "cases.json", common.REPORT_LIMIT,
                          "report", keep=True)
    inspect(common.decode(raw), reviewed)
    for name, path, limit in (
            ("server", server, common.BINARY_LIMIT),
            ("driver", drivers / DRIVER_NAME, common.SOURCE_LIMIT),
            ("helper", drivers / "browser.py", common.SOURCE_LIMIT),
            ("video", packet / "journey.webm", common.VIDEO_LIMIT)):
        common.artifact(reviewed[name], path, limit, name)
    for name in common.ASSETS:
        common.artifact(reviewed["assets"][name], dist / name, common.ASSET_LIMIT, name)
    return {"candidate": candidate, "tree": tree, "caseIds": [CASE_ID]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--manifest-sha256", required=True, help="Separately held, reviewed digest")
    parser.add_argument("--candidate", required=True, help="Independently expected full product commit")
    parser.add_argument("--tree", required=True, help="Independently expected full product tree")
    for name in ("packet", "server", "dist", "drivers"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    try:
        result = verify(args.manifest, args.manifest_sha256, args.candidate, args.tree,
                        packet=args.packet, server=args.server, dist=args.dist, drivers=args.drivers)
    except ValueError as err:
        parser.exit(1, "Integrity rejected: " + str(err) + "\n")
    print("Integrity matched:", result["candidate"], result["tree"], "1 reviewed Details case ID.")
    print("Byte/receipt check only; not execution, source-build provenance, AX/visual verification,"
          " media playback or product acceptance.")


if __name__ == "__main__":
    main()
