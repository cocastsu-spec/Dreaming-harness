"""Validate reuse in a real paired client. No mocked HTTP or live provider."""
import json
import tempfile
from base64 import b64decode
from pathlib import Path
from time import monotonic

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from core_p20 import send, verify
from p20_provider import install_fixture


def interrupted_reads(page, context, endpoint, first, last):
    """Drop one compact GET, then hold a genuine pre-command GET past a send."""
    cdp = context.new_cdp_session(page)
    waiting = []
    cdp.on("Fetch.requestPaused", lambda e: waiting.append(e["requestId"]))

    def intercept():
        waiting.clear()
        cdp.send("Fetch.enable", {"patterns": [{"urlPattern": endpoint, "requestStage": "Response"}]})

    def paused():
        deadline = monotonic() + 4
        while not waiting:
            verify(monotonic() < deadline, "Expected a chat response to pause")
            page.wait_for_timeout(10)
        req = waiting.pop(0)
        packet = cdp.send("Fetch.getResponseBody", {"requestId": req})
        raw = packet["body"]
        doc = json.loads(b64decode(raw) if packet["base64Encoded"] else raw)
        return req, doc

    answers = page.locator("#chat-history .answer p")
    status = page.locator("#chat-controls .status")
    send(page, "background")
    expect(status).to_have_attribute("data-state", "running")
    expect(answers.last).to_contain_text("[b02]")
    intercept()
    req, data = paused()
    verify(data["messagePrefix"]["reused"], "Did not intercept a compact reply")
    # Hold past the fallback timer while more activity is queued. Losing a
    # response at this point must not leave the thread stuck on running.
    page.wait_for_timeout(525)
    cdp.send("Fetch.failRequest", {"requestId": req, "errorReason": "Aborted"})
    _, recovered = paused()
    verify(not recovered["messagePrefix"]["reused"] and
           recovered["threads"][0]["messages"][0]["text"] == "alpha",
           "Interrupted GET did not trigger a full read")
    cdp.send("Fetch.disable")
    expect(status).to_have_attribute("data-state", "completed")
    expected = [first, last, "".join(f"[b{i:02}]" for i in range(48))]
    verify(answers.all_inner_texts() == expected, "Missing or duplicate text after a lost read")
    full = context.request.get(endpoint).json()["threads"][0]["messages"]
    verify([m["text"] for m in full if m["role"] == "assistant"] == expected,
           "UI and full host transcript disagree after a lost read")

    # Begin new chat while a real read of the old projection is delayed.
    # Command receipts are full and newer than this deliberately stale GET.
    intercept()
    page.keyboard.press("Alt+c")
    _, old = paused()
    verify(len(old["threads"]) == 1, "Expected only the old conversation")
    page.locator("#chat-model").fill("fixture")
    with page.expect_response(endpoint + "/send") as sent:
        send(page, "beta")
    verify(sent.value.ok, "New turn not admitted")
    selected = page.locator('#chat-list [aria-current="true"]')
    expect(selected).to_have_attribute("title", "beta")
    cdp.send("Fetch.disable")
    expect(status).to_have_attribute("data-state", "completed")
    expect(answers).to_have_count(1)
    verify(answers.last.inner_text().endswith("beta"), "Late read overwrote a newer conversation")
    page.locator('#chat-list button[title="alpha"]').click()
    expect(answers).to_have_count(3)
    verify(answers.all_inner_texts() == expected, "Reload changed the original ordered transcript")
    cdp.detach()


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-prefix-") as tmp, sync_playwright() as pw:
        root = Path(tmp)
        fixture = install_fixture(root)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        context = browser.new_context(viewport={"width": 1440, "height": 900})
        page = context.new_page()
        errors = []
        page.on("pageerror", lambda _: errors.append(True))
        with service(args, root, process_fixture=fixture) as (origin, code):
            connect(page, origin, code)
            endpoint = origin.rstrip("/") + "/api/v1/chat"
            header = "x-dreaming-chat-prefix"
            # Observe requests made by the real WASM application only. Never
            # return a credential, message, or validator in the test report.
            responses = []
            page.on("response", lambda r: responses.append(r) if r.url == endpoint else None)
            page.keyboard.press("Alt+c")
            page.locator("#chat-model").fill("fixture")
            send(page, "alpha")
            status = page.locator("#chat-controls .status")
            expect(status).to_have_attribute("data-state", "completed")
            answers = page.locator("#chat-history .answer p")
            first = answers.first.inner_text()
            verify(len(first) == 49152 and first.endswith("alpha"), "Seed transcript mismatch")
            full = context.request.get(endpoint, headers={header: "v1"}).json()
            prefix = full.pop("messagePrefix")
            verify(not prefix["reused"] and prefix["counts"] == [3], "Missing full prefix")
            verify(context.request.get(endpoint).json() == full, "Legacy client lost messages")
            reuse = {header: prefix["id"]}
            abbreviated = context.request.get(endpoint, headers=reuse)
            verify(abbreviated.headers["cache-control"] == "no-store", "Private response cached")
            delta = abbreviated.json()
            verify(delta["messagePrefix"]["reused"] and delta["threads"][0]["messages"] == [],
                   "Matching prefix did not suppress settled rows")
            responses.clear()
            send(page, "foreground")
            expect(status).to_have_attribute("data-state", "running")
            expect(status).to_have_attribute("data-state", "completed")
            expect(answers).to_have_count(2)
            last = "".join(f"[f{i:02}]" for i in range(20))
            verify(answers.first.inner_text() == first and answers.last.inner_text() == last,
                   "Original or streamed answer was lost, repeated, or reordered")
            sizes = []
            completed = []
            cursor = None
            for response in list(responses):
                doc = response.json()
                if doc["messagePrefix"]["reused"] and doc["threads"][0]["status"] == "running":
                    cursor = doc["messagePrefix"]["id"]
                    verify(response.request.headers[header] in (cursor, "v2:0:" + cursor), "Wrong base")
                    tail = doc["threads"][0]["messages"]
                    if tail:
                        verify(len(tail) == 1 and tail[0]["role"] == "assistant" and
                               last.startswith(tail[0]["text"]), "Not a complete replacement tail")
                        sizes.append(len(response.body()))
                if doc["threads"][0]["status"] == "completed" and doc["messagePrefix"].get("advance"):
                    advance = doc["messagePrefix"]["advance"]
                    verify(advance["slot"] == 0 and response.request.headers[header] == "v2:0:" + advance["from"],
                           "Terminal transition not requested by the renderer")
                    verify(doc["messagePrefix"]["counts"] == [5] and doc["messagePrefix"]["reused"] and
                           [m["text"] for m in doc["threads"][0]["messages"]] == [last],
                           "Expected only the whole final answer, not old transcript rows")
                    completed.append(len(response.body()))
            verify(sizes and max(sizes) < len(first), "No compact live reads by the WASM client")
            verify(completed and max(completed) < len(first), "Terminal read resent the settled transcript")
            # The old key only suppresses the previously accepted rows when
            # the reader explicitly advertises a running assistant tail.
            plain_response = context.request.get(endpoint, headers={header: cursor})
            plain = plain_response.json()
            verify(not plain["messagePrefix"]["reused"] and plain["threads"][0]["messages"][-1]["text"] == last,
                   "An old client received a transition it cannot restore")
            promoted_response = context.request.get(endpoint, headers={header: "v2:0:" + cursor})
            promoted = promoted_response.json()
            plain_bytes, promoted_bytes = len(plain_response.body()), len(promoted_response.body())
            verify(promoted_bytes * 5 < plain_bytes and max(completed) * 5 < plain_bytes,
                   "Final delta did not remove at least 80% of the old terminal response")
            verify(promoted["messagePrefix"]["advance"]["from"] == cursor and
                   promoted["messagePrefix"]["id"] == plain["messagePrefix"]["id"], "Wrong terminal cursor")
            verify(promoted["threads"][0]["messages"] == plain["threads"][0]["messages"][-1:],
                   "Final assistant reply differs from the ordinary read")
            promoted["threads"][0]["messages"] = plain["threads"][0]["messages"][:-1] + promoted["threads"][0]["messages"]
            promoted.pop("messagePrefix")
            verify(promoted == context.request.get(endpoint).json(),
                   "Restoring final answer did not match the entire authenticated read")
            upgraded = context.request.get(endpoint, headers={header: plain["messagePrefix"]["id"]}).json()
            verify(upgraded["messagePrefix"]["reused"] and upgraded["threads"][0]["messages"] == [],
                   "Terminal cursor did not cover the complete answer")
            fresh = context.request.get(endpoint, headers=reuse).json()
            verify(not fresh["messagePrefix"]["reused"] and
                   fresh["threads"][0]["messages"][-1]["text"] == last, "Old turn was reused")
            interrupted_reads(page, context, endpoint, first, last)
            context.clear_cookies()
            verify(context.request.get(endpoint, headers=reuse).status == 401, "Validator authorized")
            unauth = context.request.get(endpoint, headers={header: "v2:0:" + cursor})
            verify(unauth.status == 401 and b'"threads"' not in unauth.body() and b'"messagePrefix"' not in unauth.body(),
                   "Completion cursor disclosed a private view after pairing loss")
            verify(not errors, "Unexpected page errors")
            report = {"candidate": args.revision, "profile": args.profile, "browser": browser.version,
                      "serverSha256": digest(args.server), "wasmSha256": digest(args.dist / "dreaming_web_bg.wasm"),
                      "fixtureSha256": digest(fixture), "nativeModel": False, "compactLiveReads": len(sizes),
                      "largestCompactBytes": max(sizes), "largestTerminalBytes": max(completed),
                      "sameCompletedTurnBytes": {"v1": plain_bytes, "v2": promoted_bytes},
                      "passed": ["legacy read", "settled prefix reuse", "full ordered answers",
                                 "WASM requested compact tails", "terminal answer delta",
                                 "old client full and new cursor complete", "stale turn sent in full",
                                 "aborted compact response", "late GET after newer turn", "cookie revoked"]}
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n")
        browser.close()


if __name__ == "__main__":
    main()
