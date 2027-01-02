"""Current-chat raw reuse and controlled late Archive delivery on actual Embedded.

Linux release Chromium/WASM only. The deliberately isolated fixture, not a live
network or native scheduler race, retains one real browser-originated Archive
POST before delivery. The real browser deadline must abort that wait; only then
is the exact captured adapter request forwarded once to actual Embedded.
No browser response is synthesized for the aborted request. A genuine UI
navigation reads the persisted Archive afterward. No Send/provider is allowed.

Requires an externally pinned release bridge/Chromium/assets manifest:
{"profile":"release","sourceTree":"40-lowercase-hex",
 "bridgeSha256":"64-hex","chromiumSha256":"64-hex","ffprobeSha256":"64-hex",
 "assets":{"/":"64-hex","/app.css":"...","/boot.js":"...",
           "/dreaming_web.js":"...","/dreaming_web_bg.wasm":"...","/brand.png":"..."}}
Exact byte checks do not independently establish release-build provenance.
Run on the matching full candidate with --profile release, --source-tree,
--artifact-pins, --bridge, --chromium, --ffprobe, --dist and fresh --out
directory; --compact separately exercises the narrow/forced-color view.
Mandatory real recorded video and qualified ffprobe decoded-frame proof.
"""
import argparse
import hashlib
import json
import os
import platform
import re
import subprocess
import time
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from fork_draft import ALLOW, ASSETS, FORK, ORIGINAL, ORIGIN, SELECTED, command

ARCHIVE = "/api/v1/chat/archive"
CHAT = "/api/v1/chat"
SOURCE = "source-fork-fixture"
TURN = "old-turn"
OTHER_DRAFT = "Unrelated New chat draft β 🦀"
MARK = "dreaming:chat-readback"
PINNED_SOURCES = {
    "crates/dreaming-web/src/browser/chatting/archive.rs": "0ee30266a88a3b210804f0b5f3f1fd42af670c99f3df2203988105525436e1ac",
    "crates/dreaming-web/src/browser/chatting/fork_draft.rs": "bb1c4170375306c9c0dc1dfa21ae51c50c5139a30422ca292dec4bc887263dc5",
    "crates/dreaming-web/src/browser/chatting/pin.rs": "893378a02333a53106c065a992ead714d9a8bc2f1be719bbac7671e209e3b2ae",
    "crates/dreaming-web/src/browser/chatting/title.rs": "115de5ce2dfc67836c888bb2ad120a07b7e93db97b5d72621d12e5893c41e832",
    "crates/dreaming-web/src/chat/fork_draft.rs": "cb90cdc410b1af3a2cd54d59a0bae5f0d57aa2695821dd2cae38344c01cbde1c",
    "crates/server/examples/fork_draft_preview.rs": "988ba07b9d493c72c8701f1212efc541cd7ba27e553d660a74b767aaee337937",
    "ui/tests/fork_draft.py": "e79ae33adaf19f8f000ba740dac24a1eeffa79065a6fd70810f4cec42a16d65b"
}
POSTS = [
    (FORK, "choices"), (FORK, "preview"), (FORK, "confirm"),
    (FORK, "choices"), (FORK, "preview"),
    (ARCHIVE, None),
    (FORK, "choices"), (FORK, "preview"),
    (FORK, "choices"), (FORK, "preview"),
]


class Blocked(Exception):
    """A real required timing/transport/readback precondition was not observed."""


def check(condition, code):
    if not condition:
        raise AssertionError(code)


def require(condition, code):
    if not condition:
        raise Blocked(code)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def digest_file(path):
    result = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(chunk)
    return result.hexdigest()


def artifacts(args):
    require(platform.system() == "Linux" and args.profile == "release",
            "linux-release-profile-required")
    repo = Path(__file__).resolve().parents[2]
    for name, expected in PINNED_SOURCES.items():
        require((repo / name).is_file() and digest_file(repo / name) == expected,
                "exact-product-v3-and-fixture-source-required")
    require(re.fullmatch(r"[0-9a-f]{40}", args.source_tree) is not None,
            "source-tree-id-required")
    pins = json.loads(args.artifact_pins.read_text())
    require(set(pins) == {"profile", "sourceTree", "bridgeSha256", "chromiumSha256",
                           "ffprobeSha256", "assets"}
            and pins["profile"] == "release" and pins["sourceTree"] == args.source_tree,
            "external-release-pin-manifest-required")
    for path, key in ((args.bridge, "bridgeSha256"), (args.chromium, "chromiumSha256"),
                      (args.ffprobe, "ffprobeSha256")):
        require(path.is_file() and os.access(path, os.X_OK)
                and digest_file(path) == pins[key], "executable-artifact-pin-mismatch")
    assets = {url: ((args.dist / name).read_bytes(), mime)
              for url, (name, mime) in ASSETS.items()}
    assets["/brand.png"] = ((repo / "assets/dreaming-slp/icon-192x192.png").read_bytes(), "image/png")
    require(pins["assets"] == {url: sha(data) for url, (data, _) in assets.items()},
            "exact-ui-artifact-pins-required")
    return assets, pins


def exact(obj, path, method):
    req = getattr(obj, "request", obj)
    return req.url == ORIGIN + path and req.method == method


def mark(page):
    return page.evaluate("(name) => performance.getEntriesByName(name).at(-1)?.startTime ?? -1", MARK)


def wait_mark(page, before):
    page.wait_for_function(
        "([name,before]) => (performance.getEntriesByName(name).at(-1)?.startTime ?? -1) > before",
        arg=[MARK, before], timeout=9000)


def ordinary(snapshot, archived=False):
    check(isinstance(snapshot.get("projectId"), str) and bool(snapshot["projectId"]),
          "project-readback-required")
    rows = [row for row in snapshot["threads"] if row["id"] == SOURCE]
    check(len(rows) == 1, "exact-source-row-required")
    row = rows[0]
    check(row["title"] == ORIGINAL and row["provider"] == "codex"
          and row["turnId"] == TURN and row["status"] == "completed"
          and row["archiveRevision"] == (3 if archived else 2)
          and row["archived"] is archived and row["mode"] == "read-only"
          and row["titleRevision"] == row["pinRevision"] == 0
          and row["pinned"] is False and row["stopping"] is False,
          "source-readback-fields-mismatch")
    check(len(snapshot["threads"]) == 3, "unexpected-thread-creation")
    return row


def adapter_frame(req):
    # Same bounded adapter header allowlist as the existing real fixture.
    # Never output these headers or the raw request body in the report.
    return {"op": "request", "method": req.method,
            "path": urlsplit(req.url).path,
            "headers": {k: v for k, v in req.all_headers().items() if k in ALLOW},
            "body": req.post_data or ""}


def capture_hash(frame):
    return sha(json.dumps(frame, sort_keys=True, ensure_ascii=False,
                          separators=(",", ":")).encode())


def record(report, case, **evidence):
    report["cases"].append({"id": case, "result": "PASS", **evidence})


def run(args, child, assets, report):
    errors, posts, fork_records, chat_reads, requests = [], [], [], [], []
    held = {}
    archive_browser_replies = []
    archive_failures = []
    chat_responses = []
    delivered = []
    viewport = {"width": 320 if args.compact else 1160, "height": 640 if args.compact else 860}
    with sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path=str(args.chromium), headless=True,
            chromium_sandbox=True, args=["--disable-background-networking"])
        context = None
        page = None
        try:
            context = browser.new_context(service_workers="block", viewport=viewport,
                forced_colors="active" if args.compact else "none", reduced_motion="reduce",
                record_video_dir=str(args.out / "video-raw"), record_video_size=viewport)
            page = context.new_page()
            video = page.video
            require(video is not None, "video-capture-unavailable")
            page.set_default_timeout(9000)
            page.on("pageerror", lambda e: errors.append("browser-page-error"))
            page.on("request", lambda req: requests.append((req.method, urlsplit(req.url).path)))
            def responded(response):
                if exact(response, ARCHIVE, "POST"):
                    archive_browser_replies.append(response.status)
                elif exact(response, CHAT, "GET"):
                    # Actual browser response, with its corresponding latest
                    # real Rust adapter result and abort chronology. Never
                    # log headers or response bodies.
                    chat_responses.append((response, len(chat_reads), bool(archive_failures)))

            page.on("response", responded)

            def failed(req):
                if exact(req, ARCHIVE, "POST"):
                    archive_failures.append(req)
                else:
                    errors.append("unexpected-request-failure")

            page.on("requestfailed", failed)

            def fulfill(route, reply):
                route.fulfill(status=reply["status"], body=reply["body"],
                    content_type=reply["type"] or "application/json",
                    headers={"cache-control": "no-store"})

            def forward(route):
                req = route.request
                path = urlsplit(req.url).path
                try:
                    check(req.url == ORIGIN + path, "unexpected-origin-or-query")
                    check(len(requests) <= 96, "request-cap-exceeded")
                    if path in assets and req.method == "GET":
                        body, mime = assets[path]
                        route.fulfill(status=200, body=body, content_type=mime)
                        return
                    check((req.method, path) in {
                        ("GET", CHAT), ("GET", "/api/v1/workspace"),
                        ("GET", "/api/v1/local-appearance"),
                        ("POST", FORK), ("POST", ARCHIVE),
                    }, "unexpected-api-request")
                    frame = adapter_frame(req)
                    check(not any(frame["headers"].get(name) for name in
                                  ("cookie", "authorization", "proxy-authorization")),
                          "unexpected-browser-credential")
                    if path == ARCHIVE:
                        posts.append((ARCHIVE, None))
                        check(not held and not delivered and bool(chat_reads), "duplicate-archive-post")
                        body = json.loads(frame["body"])
                        project = chat_reads[-1]["projectId"]
                        expected = {"projectId": project, "threadId": SOURCE, "turnId": TURN,
                                    "titleRevision": 0, "pinRevision": 0,
                                    "archiveRevision": 2, "archived": True}
                        check(body == expected, "captured-archive-scope-mismatch")
                        check(frame["headers"].get("x-dreaming-view") == "workspace",
                              "missing-original-adapter-marker")
                        held.update(route=route, request=req, frame=frame,
                            frame_hash=capture_hash(frame), started=time.monotonic(),
                            expected=expected)
                        return  # held BEFORE any actual Rust delivery
                    reply = command(child, frame)
                    if path == CHAT:
                        check(reply["status"] == 200, "real-chat-readback-failed")
                        chat_reads.append(json.loads(reply["body"]))
                    if path == FORK:
                        query = json.loads(frame["body"])
                        check(query.get("phase") in ("choices", "preview", "confirm"),
                              "unexpected-fork-phase")
                        posts.append((FORK, query["phase"]))
                        check(reply["status"] == 200, "real-fork-read-failed")
                        fork_records.append((query, json.loads(reply["body"])))
                    fulfill(route, reply)
                except Exception:
                    errors.append("route-contract-failed")
                    try:
                        route.abort()
                    except Exception:
                        pass

            page.route("**/*", forward)
            page.goto(ORIGIN, wait_until="domcontentloaded")
            observed_viewport = page.evaluate("()=>({width:innerWidth,height:innerHeight})")
            require(page.viewport_size == viewport and observed_viewport == viewport,
                    "actual-recording-viewport-mismatch")
            report["nativeViewportObserved"] = observed_viewport
            page.wait_for_function("(name) => performance.getEntriesByName(name).length > 0",
                                   arg=MARK, timeout=9000)
            check(bool(chat_reads), "initial-real-chat-readback-required")
            project = chat_reads[-1]["projectId"]
            ordinary(chat_reads[-1])
            opener = page.get_by_role("button", name="Draft from this message", exact=True)
            dialog = page.get_by_role("dialog", name="Draft from this message", exact=True)
            current = dialog.get_by_role("button", name="Reuse message in this chat", exact=True)
            new_offer = dialog.get_by_role("button", name="Open unsent draft", exact=True)
            message = page.locator("#message")
            # The archived disclosure is itself mounted beneath #chat-list.
            # This locator must represent only the ordinary active rail row.
            selected = page.locator(
                "#chat-list button[data-action='chat.open'][data-id='source-fork-fixture']:not([data-archived])")

            def rail():
                if not page.locator("#project-nav").is_visible():
                    page.get_by_role("button", name="Toggle project list", exact=True).click()
                expect(page.locator("#project-nav")).to_be_visible()

            def navigate(button):
                before = mark(page)
                before_reads = len(chat_reads)
                with page.expect_response(lambda r: exact(r, CHAT, "GET"), timeout=9000) as reply:
                    button.click()
                check(reply.value.status == 200, "navigation-real-readback-failed")
                wait_mark(page, before)
                check(len(chat_reads) > before_reads, "navigation-missing-actual-readback")
                return reply.value.json()

            def select_source():
                rail()
                expect(selected).to_have_count(1)
                snap = navigate(selected)
                ordinary(snap)
                expect(selected).to_have_attribute("aria-current", "true")
                expect(opener).to_be_visible()
                expect(message).to_be_visible()

            def new_chat():
                rail()
                return navigate(page.locator("#project-nav").get_by_role(
                    "button", name="New chat", exact=True))

            def verify_anchor(source):
                check(isinstance(source["readEpoch"], str)
                      and re.fullmatch(r"sha256:[0-9a-f]{64}", source["readEpoch"]) is not None
                      and source["projectId"] == project and source["threadId"] == SOURCE
                      and source["turnId"] == TURN and source["archiveRevision"] == 2,
                      "fork-source-scope-mismatch")

            def preview():
                first = len(fork_records)
                with page.expect_response(lambda r: exact(r, FORK, "POST"), timeout=9000) as listed:
                    opener.click()
                check(listed.value.status == 200, "choices-status")
                expect(dialog).to_be_visible()
                picker = dialog.get_by_label("Choose a recent user message")
                expect(picker).to_be_visible()
                picker.select_option("5")
                with page.expect_response(lambda r: exact(r, FORK, "POST"), timeout=9000) as shown:
                    dialog.get_by_role("button", name="Review earlier dialogue", exact=True).click()
                check(shown.value.status == 200, "preview-status")
                expect(dialog.get_by_role("heading", name="Message to edit")).to_be_visible()
                expect(dialog).to_contain_text(SELECTED)
                check(len(fork_records) == first + 2, "unexpected-fork-read-count")
                (q, listing), (p, receipt) = fork_records[first:]
                check(set(q) == {"phase", "anchor"} and q["phase"] == "choices"
                      and listing["anchor"] == q["anchor"], "exact-listing-anchor-mismatch")
                verify_anchor(q["anchor"])
                check(sum(choice["messageIndex"] == 5 for choice in listing["choices"]) == 1,
                      "selected-literal-row-unavailable")
                check(set(p) == {"phase", "source"} and p["phase"] == "preview",
                      "unexpected-preview-wire")
                source = p["source"]
                verify_anchor(source)
                check({k:source[k] for k in q["anchor"]} == q["anchor"]
                      and source["messageIndex"] == 5 and source["text"] == SELECTED
                      and receipt["material"]["source"] == source
                      and re.fullmatch(r"sha256:[0-9a-f]{64}", receipt["previewDigest"]) is not None,
                      "exact-raw-preview-mismatch")
                return receipt

            def cancel():
                dialog.get_by_role("button", name="Cancel", exact=True).click()
                expect(dialog).to_have_count(0)

            def exact_posts(count):
                check(posts == POSTS[:count] and not errors
                      and not any(method == "POST" and path.endswith("/send")
                                  for method, path in requests),
                      "unexpected-post-or-browser-route-error")

            def inspect_old():
                check(command(child, {"op":"inspect"}) == {
                    "threads": 3, "persistedReadback": False,
                    "unchangedSourceAndProject": True, "databaseBytesUnchanged": True,
                    "providerWitness": None}, "pre-delivery-fixture-state-changed")

            # Positive real same-chat adoption, isolated New slot populated.
            new_chat()
            expect(message).to_have_value("")
            message.fill(OTHER_DRAFT)
            select_source()
            expect(message).to_have_value("")
            original_field = message.element_handle()
            expect(page.locator("#chat-controls .status")).to_have_text("completed")
            receipt = preview()
            expect(current).to_be_visible()
            expect(new_offer).to_have_count(0)
            expect(message).to_have_value("")
            before = len(fork_records)
            with page.expect_response(lambda r: exact(r, FORK, "POST"), timeout=9000) as confirmed:
                current.click()
            check(confirmed.value.status == 200, "confirm-status")
            expect(dialog).to_have_count(0)
            expect(message).to_have_value(SELECTED)
            expect(selected).to_have_attribute("aria-current", "true")
            check(original_field.evaluate("el => el.isConnected && el === document.getElementById('message')"),
                  "same-chat-composer-replaced")
            original_field.dispose()
            check(len(fork_records) == before + 1, "unexpected-confirm-count")
            q, confirmed_receipt = fork_records[-1]
            check(q == {"phase":"confirm", "source":receipt["material"]["source"],
                        "previewDigest":receipt["previewDigest"]} and confirmed_receipt == receipt,
                  "exact-confirm-receipt-mismatch")
            new_chat()
            expect(message).to_have_value(OTHER_DRAFT)
            message.fill("")
            select_source()
            expect(message).to_have_value(SELECTED)
            message.fill("")
            inspect_old()
            exact_posts(3)
            record(report, "current-raw-reuse-keeps-independent-new-draft",
                   realForkReads=3, rawReceiptEqual=True, sameComposer=True, sends=0)

            # Precondition: both offers visible with both slots empty on the
            # exact same connected current chat before the archive gesture.
            preview()
            expect(current).to_be_visible()
            expect(new_offer).to_be_visible()
            cancel()
            expect(message).to_have_value("")
            inspect_old()

            exact_posts(5)
            archive_button = page.get_by_role("button", name="Archive chat", exact=True)
            expect(archive_button).to_be_visible()
            with page.expect_request(lambda req: exact(req, ARCHIVE, "POST"), timeout=9000):
                archive_button.click()
            for _ in range(40):
                if held:
                    break
                page.wait_for_timeout(50)
            require(bool(held), "archive-original-route-not-captured")
            expect(archive_button).to_have_attribute("aria-disabled", "true")
            expect(page.locator("#thread-archive-status")).to_have_text("Archiving chat…")
            expect(selected).to_have_attribute("aria-current", "true")
            expect(message).to_have_value("")
            preview()
            expect(current).to_have_count(0)
            expect(new_offer).to_be_visible()
            cancel()
            check(not delivered and not archive_browser_replies, "archive-delivered-too-early")
            require(not archive_failures, "sending-case-not-observed-before-deadline")
            expect(archive_button).to_have_attribute("aria-disabled", "true")
            expect(message).to_have_value("")
            inspect_old()
            exact_posts(8)

            # Capture a NEW baseline at the end of Sending, NOT before
            # clicking Archive. A background GET between those points cannot
            # qualify as the transport-loss recovery readback.
            expect(page.locator("#chat-pending")).to_be_empty()
            expect(page.locator("#chat-error")).to_be_empty()
            expect(page.locator("#busy")).to_be_empty()
            sending_mark = mark(page)
            sending_reads = len(chat_reads)
            sending_responses = len(chat_responses)
            require(bool(sending_reads) and sending_mark >= 0
                    and not archive_failures and not delivered and not archive_browser_replies
                    and archive_button.get_attribute("aria-disabled") == "true",
                    "end-sending-held-baseline-unavailable")
            require(mark(page) == sending_mark and len(chat_reads) == sending_reads
                    and len(chat_responses) == sending_responses
                    and not archive_failures and not delivered and not archive_browser_replies,
                    "end-sending-baseline-changed")
            sending_row = ordinary(chat_reads[-1])
            check(chat_reads[-1]["projectId"] == project, "sending-baseline-project-changed")
            record(report, "held-archive-sending-fences-current-reuse",
                   realForkReads=2, originalPostHeld=True, currentAbsent=True, newOffer=True,
                   freshEndSendingBaseline=True)

            # Never induce an abort. The actual product timer must end the
            # browser wait and accept a real OLD host readback. If intercepted
            # requests cannot surface that event in this Chromium transport,
            # this is BLOCKED, not a synthetic success or a native race claim.
            try:
                expect(page.locator("#thread-archive-status")).to_have_text(
                    "Archive change not confirmed. Checking the chat list.", timeout=16000)
                expect(archive_button).not_to_have_attribute("aria-disabled", "true", timeout=9000)
                wait_mark(page, sending_mark)
                expect(page.locator("#chat-pending")).to_be_empty()
                expect(page.locator("#chat-error")).to_be_empty()
                expect(page.locator("#busy")).to_be_empty()
            except Exception as exc:
                raise Blocked("real-timeout-and-equal-readback-not-observed") from exc
            require(len(archive_failures) == 1 and archive_failures[0] == held["request"]
                    and "ABORT" in (archive_failures[0].failure or "").upper(),
                    "actual-original-request-abort-not-observed")
            require(time.monotonic() - held["started"] >= 9.5,
                    "abort-before-real-production-deadline")
            # A browser response from a GET begun before timeout may arrive
            # during Sending; require fresh actual response evidence AFTER
            # the observed abort and newer than the end-Sending baseline.
            later = [(response, ordinal) for response, ordinal, after_abort
                     in chat_responses[sending_responses:]
                     if after_abort and ordinal > sending_reads and response.status == 200]
            require(bool(later) and later[-1][1] == len(chat_reads)
                    and len(chat_reads) > sending_reads and mark(page) > sending_mark,
                    "fresh-post-abort-actual-chat-response-required")
            actual_equal = later[-1][0].json()
            require(actual_equal == chat_reads[-1] and actual_equal["projectId"] == project
                    and ordinary(actual_equal) == sending_row,
                    "real-equal-post-timeout-readback-required")
            expect(archive_button).not_to_have_attribute("aria-disabled", "true")
            expect(page.locator("#chat-pending")).to_be_empty()
            expect(page.locator("#chat-error")).to_be_empty()
            expect(page.locator("#busy")).to_be_empty()
            check(not delivered and not archive_browser_replies, "timeout-post-delivered")
            inspect_old()
            expect(message).to_have_value("")
            preview()
            expect(current).to_have_count(0)
            expect(new_offer).to_be_visible()
            cancel()
            expect(message).to_have_value("")
            expect(selected).to_have_attribute("aria-current", "true")
            exact_posts(len(POSTS))
            record(report, "timeout-equal-readback-does-not-unfence-current-reuse",
                   actualBrowserAbort=True, acceptedOldArchiveRevision=2,
                   freshPostAbortActualReadback=True, exactOldSourceRow=True,
                   freshAcceptedMark=True, existingArchiveControlReenabled=True, realForkReads=2,
                   currentAbsent=True, newOffer=True)

            # Deliver exactly ONCE the original captured adapter frame, now
            # that the browser has actually aborted waiting. Do not create
            # a second browser POST or fulfill/forge a response to the abort.
            require(capture_hash(held["frame"]) == held["frame_hash"]
                    and held["request"] == archive_failures[0] and not delivered,
                    "original-adapter-frame-not-retained")
            reply = command(child, held["frame"])
            delivered.append(reply["status"])
            check(delivered == [200], "actual-late-archive-rejected")
            archived_receipt = json.loads(reply["body"])
            check(archived_receipt == {**held["expected"], "archiveRevision": 3},
                  "actual-late-archive-seven-field-receipt-mismatch")
            check(not archive_browser_replies, "unexpected-browser-archive-ack")
            # A genuine navigation requests a new real authorized chat read,
            # then the actual archived disclosure reopens the persisted row.
            snap = new_chat()
            check(snap["projectId"] == project, "late-archive-readback-project-changed")
            ordinary(snap, archived=True)
            expect(message).to_have_value("")
            rail()
            expect(selected).to_have_count(0)
            group = page.locator("#chat-archive-toggle")
            expect(group).to_be_visible()
            if group.get_attribute("aria-expanded") != "true":
                group.click()
            expect(group).to_have_attribute("aria-expanded", "true")
            archived = page.locator(
                "#chat-archived-list button[data-action='chat.open'][data-archived][data-id='source-fork-fixture']")
            expect(selected).to_have_count(0)
            expect(archived).to_have_count(1)
            expect(archived).to_be_visible()
            snap = navigate(archived)
            ordinary(snap, archived=True)
            check(snap["projectId"] == project, "archived-selection-project-changed")
            expect(selected).to_have_count(0)
            expect(archived).to_have_count(1)
            expect(archived).to_have_attribute("aria-current", "true")
            expect(page.get_by_role("button", name="Restore chat", exact=True)).to_be_visible()
            expect(opener).to_have_count(0)
            expect(page.get_by_role("button", name="Send message", exact=True)).to_have_count(0)
            expect(page.locator("#chat-draft-note")).to_contain_text("Restore before sending")
            expect(message).to_have_count(0)
            durable = command(child, {"op": "inspect_archived"})
            check(durable == {
                "threads":3, "archiveRevision":3, "archived":True, "persistedReadback":True,
                "originalThreadsAndProjectUnchangedExceptArchive":True, "databaseBytesChanged":True,
                "providerWitness":None, "controlledProviderEntry":False,
            }, "durable-archive-isolation-or-provider-oracle-failed")
            page.wait_for_timeout(150)
            check(posts == POSTS and len(archive_failures) == 1 and delivered == [200]
                  and not archive_browser_replies and not errors,
                  "unexpected-request-or-browser-error")
            exact_posts(len(POSTS))
            observed_final = page.evaluate("()=>({width:innerWidth,height:innerHeight})")
            require(page.viewport_size == viewport and observed_final == viewport,
                    "final-actual-recording-viewport-mismatch")
            record(report, "late-original-archive-delivery-persists-without-reuse-or-send",
                   exactOriginalFrameDeliveredOnce=True, realHostStatus=200,
                   browserArchiveResponse=False, realAcceptedArchiveRevision=3,
                   persistedReadback=True, controlledProviderEntry=False, sends=0)
            report["requestCounts"] = {"browserPost":len(posts), "forkPost":len(fork_records),
                "archiveBrowserPost":sum(p == ARCHIVE for p, _ in posts),
                "actualArchiveDelivery":len(delivered), "browserArchiveResponses":len(archive_browser_replies),
                "sendPost":sum(path.endswith("/send") for _, path in requests)}
        finally:
            # If the product abort was not observed, discard the held route
            # only for cleanup; never use that induced failure as evidence.
            if held and not archive_failures:
                try:
                    held["route"].abort()
                except Exception:
                    pass
            try:
                if context is not None:
                    context.close()
                if page is not None and page.video is not None:
                    clip = args.out / "current-reuse-pending.webm"
                    page.video.save_as(str(clip))
                    require(clip.is_file() and clip.stat().st_size > 0, "empty-recorded-video")
                    probe = subprocess.run([str(args.ffprobe.resolve(strict=True)), "-v", "error",
                        "-select_streams", "v:0", "-count_frames",
                        "-show_entries", "stream=width,height,nb_read_frames",
                        "-of", "json", str(clip.resolve(strict=True))],
                        cwd=args.out, env={"PATH":"/usr/bin:/bin", "LANG":"C.UTF-8"},
                        capture_output=True, check=True, timeout=30, text=True)
                    streams = json.loads(probe.stdout).get("streams")
                    require(isinstance(streams, list) and len(streams) == 1,
                            "actual-video-stream-not-confirmed")
                    stream = streams[0]
                    dims = {key: stream.get(key) for key in ("width", "height")}
                    frames = stream.get("nb_read_frames")
                    require(dims == viewport and str(frames).isdecimal() and int(frames) > 0,
                            "actual-decoded-video-viewport-or-frames-not-confirmed")
                    report["video"] = {"file":clip.name,"bytes":clip.stat().st_size,
                        "sha256":digest_file(clip),"actualPixelDimensions":dims,
                        "decodedFrameCount":int(frames),"recordVideoSize":viewport,
                        "syntheticFixtureOnly":True}
            finally:
                browser.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", required=True, choices=["release"])
    parser.add_argument("--source-tree", required=True)
    parser.add_argument("--artifact-pins", type=Path, required=True)
    parser.add_argument("--bridge", type=Path, required=True)
    parser.add_argument("--chromium", type=Path, required=True)
    parser.add_argument("--ffprobe", type=Path, required=True)
    parser.add_argument("--dist", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--compact", action="store_true")
    args = parser.parse_args()
    args.out.mkdir(mode=0o700, parents=True, exist_ok=False)
    report = {"status":"NOT_RUN", "scope":"Linux controlled Embedded transport-delayed fixture; not native scheduler/live network/Windows",
              "profile":"release (externally qualified pinned kit prerequisite; hashes verified here, not independent build attestation)",
              "sourceTree":args.source_tree, "compact":args.compact, "cases":[]}
    child = None
    failure = None
    try:
        assets, pins = artifacts(args)
        report["artifactPins"] = pins
        report["sourceLeafPins"] = PINNED_SOURCES
        with (args.out / "fixture-stderr.log").open("xb") as stderr:
            child = subprocess.Popen([str(args.bridge.resolve(strict=True)), "--current-reuse-pending"],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr,
                env={"PATH":"/usr/bin:/bin", "LANG":"C.UTF-8"})
            try:
                run(args, child, assets, report)
            finally:
                child.stdin.close()
                try:
                    check(child.wait(timeout=12) == 0, "fixture-exit-not-clean")
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()
                    raise
                finally:
                    child.stdout.close()
        check(len(report["cases"]) == 4 and report.get("video", {}).get("decodedFrameCount", 0) > 0
              and report["video"]["actualPixelDimensions"] == report.get("nativeViewportObserved"),
              "incomplete-case-or-real-decoded-video-evidence")
        report["status"] = "PASS"
    except Blocked as exc:
        failure = exc
        report["status"] = "BLOCKED"
        report["reason"] = str(exc)
    except Exception as exc:
        failure = exc
        report["status"] = "FAIL"
        # Keep errors fixed/no request body/header or private response output.
        report["reason"] = type(exc).__name__
    finally:
        with (args.out / "report.json").open("x", encoding="utf-8") as output:
            json.dump(report, output, indent=2, ensure_ascii=False)
            output.write("\n")
    if failure is not None:
        raise SystemExit(2 if report["status"] == "BLOCKED" else 1)


if __name__ == "__main__":
    main()
