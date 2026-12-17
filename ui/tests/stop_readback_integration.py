"""A live Rust host/Chromium checks Stop readback together with W1 chat names.

Synthetic local stdio provider only. In the first journey the initial POST
never reaches the host. In the second, the host's authentic reply is observed
and then withheld from the browser. Neither journey restarts the backend.
"""
import json
import os
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from stop_reconnect import CHECKING, DRAFT, READ, SELECTION, STOP, start, until, witness


BRANCH_THREAD = "Independent settled chat"
LATE_TITLE = "Confirmed independent name β"
ACTIVE = "stop-confirmed"


def draft_input(page):
    draft = page.locator("#message")
    draft.fill(DRAFT)
    draft.evaluate("(e, values) => e.setSelectionRange(...values)", SELECTION)
    return draft


def fixed_draft(draft):
    expect(draft).to_have_value(DRAFT)
    assert draft.evaluate("e => [e.selectionStart,e.selectionEnd,e.selectionDirection]") == SELECTION


def monitor(page, origin):
    posts = []
    page.on("request", lambda r: posts.append(urlsplit(r.url).path)
            if r.method == "POST" and r.url.startswith(origin + "/") else None)
    return posts


def late_title(page, origin):
    start(page, "claude", BRANCH_THREAD)
    status = page.locator(".chat-state .status")
    expect(status).to_have_text("completed")
    start(page, "codex", ACTIVE)
    expect(status).to_have_text("running")
    expect(page.locator(".answer p").last).to_have_text("Before Stop")
    target, *_ = witness(page, origin, ACTIVE)
    draft = draft_input(page)
    stop = page.get_by_role("button", name="Stop turn", exact=True)
    refresh = page.get_by_role("button", name="Refresh chats", exact=True)
    feedback = page.locator("#chat-pending")
    title = page.locator("#mission-title")
    feed = page.locator("#feed").element_handle()
    held, dropped = [], []
    posts = monitor(page, origin)

    def drop(route):
        assert route.request.post_data_json == target
        dropped.append(True)
        route.abort()  # Confirm the host received no mutation below.

    def hold(route):
        # Do not count independent polling before we intercept Stop.
        if dropped:
            held.append(route)
        else:
            route.continue_()

    page.route(origin + STOP, drop, times=1)
    page.route(origin + READ, hold)
    stop.click()
    expect(page.locator("#chat-error")).to_contain_text("Stop not confirmed")
    expect(stop).to_be_disabled()
    until(page, lambda: len(held) == 1, "No automatic read to hold")
    refresh.click()
    expect(feedback).to_have_text(CHECKING)
    assert posts == [STOP] and dropped == [True] and len(held) == 1
    assert witness(page, origin, ACTIVE) == (target, "running", False, 0)

    peer = page.context.new_page()
    try:
        peer.goto(origin, wait_until="domcontentloaded")
        peer.locator("#chat-list button").filter(has_text=BRANCH_THREAD).click()
        peer.get_by_role("button", name="Rename chat", exact=True).click()
        peer.get_by_role("textbox", name="Chat name").fill(LATE_TITLE)
        peer.get_by_role("button", name="Save name", exact=True).click()
        expect(peer.locator("#mission-title")).to_have_text(LATE_TITLE)
        assert len(held) == 1
        assert posts == [STOP]
    finally:
        peer.close()

    page.bring_to_front()
    draft.focus()
    expect(draft).to_be_focused()
    held[0].continue_()
    until(page, lambda: len(held) == 2, "No single follow-up scoped read")
    expect(stop).to_be_disabled()
    expect(title).to_have_text(ACTIVE)
    expect(page.locator("#chat-list button").filter(has_text=LATE_TITLE)).to_be_visible()
    fixed_draft(draft)
    assert feed.evaluate("e => e.isConnected && e === document.getElementById('feed')")
    held[1].continue_()
    page.unroute(origin + READ, hold)
    expect(stop).to_be_enabled()
    expect(draft).to_be_focused()
    expect(status).to_have_text("running")
    expect(title).to_have_text(ACTIVE)
    fixed_draft(draft)
    assert posts == [STOP]
    assert witness(page, origin, ACTIVE) == (target, "running", False, 0)

    # One separate user action, never a queued command. It also stops the
    # disposable local fixture before ending the journey.
    stop.click()
    expect(status).to_have_text("interrupted")
    assert posts == [STOP, STOP]
    assert witness(page, origin, ACTIVE) == (target, "interrupted", False, 1)
    fixed_draft(draft)
    return dict(id="late-title-while-stop-read-armed", status="PASS",
                oneManualGetAfterHeld=True, staleViewDidNotReplaceActive=True,
                peerTitleVisible=True, draftPreserved=True, stopPostedBeforeDeliberateClick=1,
                hostStopReceiptsBeforeDeliberateClick=0, noSend=True)


def delivered(page, origin):
    start(page, "codex", ACTIVE)
    status = page.locator(".chat-state .status")
    expect(status).to_have_text("running")
    expect(page.locator(".answer p").last).to_have_text("Before Stop")
    target, *_ = witness(page, origin, ACTIVE)
    draft = draft_input(page)
    stop = page.get_by_role("button", name="Stop turn", exact=True)
    refresh = page.get_by_role("button", name="Refresh chats", exact=True)
    feedback = page.locator("#chat-pending")
    accepted, held = [], []
    posts = monitor(page, origin)

    def deliver_without_reply(route):
        assert route.request.post_data_json == target
        response = route.fetch(timeout=4000, max_redirects=0)  # Forward the original authorized action exactly once.
        assert response.status == 200
        snapshot = response.json()
        rows = [t for t in snapshot["threads"] if t["id"] == target["threadId"]]
        assert snapshot["projectId"] == target["projectId"] and len(rows) == 1
        assert rows[0]["turnId"] == target["turnId"]
        assert sum(m["text"] == "Interrupt requested." for m in rows[0]["messages"]) == 1
        accepted.append(response.status)
        route.abort()  # No success response reaches the original WASM request.

    def hold(route):
        # This journey starts after the real server accepted the Stop.
        if accepted:
            held.append(route)
        else:
            route.continue_()

    page.route(origin + STOP, deliver_without_reply, times=1)
    page.route(origin + READ, hold)
    stop.click()
    expect(page.locator("#chat-error")).to_contain_text("Stop not confirmed")
    expect(stop).to_be_disabled()
    assert accepted == [200] and posts == [STOP]
    until(page, lambda: len(held) == 1, "No genuine read before confirmation")
    until(page, lambda: witness(page, origin, ACTIVE) == (target, "interrupted", False, 1),
          "Delivered Stop did not settle at the exact host")
    refresh.click()
    expect(feedback).to_have_text(CHECKING)
    expect(stop).to_be_disabled()
    fixed_draft(draft)
    held[0].continue_()
    page.unroute(origin + READ, hold)
    expect(status).to_have_text("interrupted")
    expect(stop).to_have_count(0)
    expect(feedback).to_be_empty()
    expect(page.locator("#chat-error")).to_be_empty()
    fixed_draft(draft)
    assert posts == [STOP]
    assert witness(page, origin, ACTIVE) == (target, "interrupted", False, 1)
    return dict(id="delivered-stop-reply-withheld", status="PASS", genuineHostHttp=200,
                oneStopPost=True, oneExactHostReceipt=True, terminalReadRequired=True,
                draftPreserved=True, noSend=True)


def main(args):
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-", "_").startswith("process_loopback_")
    report = dict(candidate=args.revision, profile=args.profile, server=digest(args.server),
                  css=digest(args.dist / "app.css"), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                  fixture=digest(fixture), cases=[])
    with tempfile.TemporaryDirectory(prefix="stop-readback-integration-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                     chromium_sandbox=True, env=isolated(root),
                                     args=["--disable-background-networking"])
        report["browser"] = browser.version
        try:
            for journey in (late_title, delivered):
                home = root / journey.__name__
                home.mkdir()
                with service(args, home, process_fixture=fixture) as (origin, token):
                    context = browser.new_context(viewport={"width": 1366, "height": 768})
                    try:
                        page = context.new_page()
                        page.set_default_timeout(6000)
                        errors = []
                        page.on("pageerror", lambda error: errors.append(error.name))
                        connect(page, origin, token)
                        report["cases"].append(journey(page, origin))
                        assert not errors
                    finally:
                        context.close()
        finally:
            browser.close()
            (args.out / "cases.json").write_text(json.dumps(report, indent=2), encoding="utf-8")


if __name__ == "__main__":
    main(options())
