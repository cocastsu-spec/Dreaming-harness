"""Reopen private scripted history in a real paired release browser for review.

Build cargo test -p dreaming-server --features desktop --test embedded_chat
--release --no-run. Set DREAMING_HISTORY_FIXTURE to that test executable,
then run as for core_journey.py. Set DREAMING_DIFF_CASE=navigate for a long
transcript and the jump / return journey, pending for a held send,
outcomes for reported results, wide for a 43-path keyboard search,
focus for narrow transcript review, cause for a failed command or many for
multiple failures. No direct store writes or mocked HTTP.
"""
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import tempfile

from playwright.sync_api import expect, sync_playwright

from browser import digest, isolated, options, service
from core_journey import record, require, visible


def exercise(page, origin, case):
    posts = []
    page.on("request", lambda req: posts.append(True) if req.method != "GET" else None)
    page.goto(origin, wait_until="domcontentloaded")
    row = page.locator("#chat-list .row")
    expect(row).to_have_count(1)
    row.click()
    feed = page.locator("#chat-history")
    diff = feed.locator('[data-kind="diff"]')
    top = diff.locator(":scope > summary")
    visible(top)
    expect(top).to_contain_text("Reported diff")
    expect(page.locator(".chat-access")).to_contain_text("only in the desktop app")
    expect(page.locator("#chat-mode")).to_have_count(0)
    expect(page.locator(".chat-composer button.primary")).to_be_disabled()
    url = origin.rstrip("/") + "/api/v1/chat"
    state = page.context.request.get(url).json()
    require(state["workspaceWriteAvailable"] is False, "Grant survived restart")
    thread, = state["threads"]
    require(thread["mode"] == "workspace-write", "Wrong transcript")
    patch, = [m["text"][5:] for m in thread["messages"]
              if m["role"] == "tool" and m["text"].startswith("Diff\n")]
    page.wait_for_timeout(600)
    top.click()
    sections = diff.locator(".diff-file")
    names = sections.locator("summary bdi")
    expect(names).to_have_text(["src/lib.rs", "tests/empty input.rs", "docs/legacy.md"])
    expect(diff.locator("details[open]")).to_have_count(0)
    expect(sections.locator(".diff-stat")).to_have_text(["+1 −1", "+4 −0", "+0 −1"])
    require("".join(diff.locator("code").all_text_contents()) == patch, "Patch content altered")
    expect(diff.locator("mark,a,button")).to_have_count(0)
    page.wait_for_timeout(850)
    visible(names.last)
    case("diff-paths", "Reopen a desktop edit transcript in the paired browser and expand Reported diff",
         "Three paths, patch byte-for-byte, no browser editing grant, no HTML interpretation",
         paths=names.all_text_contents(), editGrant=state["workspaceWriteAvailable"])

    page.keyboard.press("Tab")
    expect(sections.first.locator("summary")).to_be_focused()
    page.keyboard.press("Tab")
    middle = sections.nth(1)
    expect(middle.locator("summary")).to_be_focused()
    page.keyboard.press("Enter")
    expect(diff.locator("details[open]")).to_have_count(1)
    code = middle.locator("code")
    visible(code)
    expect(code).to_contain_text("<mark>empty β</mark>")
    expect(code).not_to_contain_text("docs/legacy.md")
    page.keyboard.press("Tab")
    expect(code).to_be_focused()
    page.wait_for_timeout(1050)
    expect(code).to_be_in_viewport(ratio=0.98)
    case("diff-keyboard", "Tab to the second path, press Enter, Tab to the source",
         "Only the requested file opens. Literal markup remains code. Source is focusable.",
         section=names.nth(1).inner_text(), opened=diff.locator("details[open]").count())

    page.keyboard.press("Shift+Tab")
    page.keyboard.press("Space")
    expect(diff.locator("details[open]")).to_have_count(0)
    page.set_viewport_size({"width": 390, "height": 740})
    last = sections.last
    last.locator("summary").click()
    page.wait_for_timeout(850)
    expect(last.locator("code")).to_be_in_viewport(ratio=0.98)
    expect(last.locator("code")).to_contain_text("-Subtract one")
    expect(last.locator("code .remove")).to_have_text("-Subtract one even for an empty input.")
    require(diff.evaluate("d => d.scrollWidth <= d.clientWidth"), "Horizontal overflow outside code")
    require(not posts and page.context.request.get(url).json()["threads"] == [thread],
            "Review performed an action or changed this transcript")
    case("diff-delete", "Collapse the added file, then click the deletion at 390 × 740",
         "Deleted source remains visible, no horizontal page overflow, no request to modify anything",
         writes=len(posts), width=page.viewport_size["width"])


def navigate(page, origin, case):
    writes = []
    page.on("request", lambda req: writes.append(True) if req.method != "GET" else None)
    page.goto(origin, wait_until="domcontentloaded")
    row = page.locator("#chat-list .row")
    row.click()
    history = page.locator("#chat-history")
    jump = page.locator("#chat-patch")
    diff = history.locator('[data-kind="diff"]')
    anchor = history.locator('[data-kind="command"]').nth(17)
    feed = page.locator("#feed")

    def position():
        return feed.evaluate("e => e.scrollTop")

    expect(history.locator('[data-kind="command"]')).to_have_count(37)
    anchor.locator("summary").click()
    expect(anchor.locator("code")).to_contain_text("Check fixture section 17")
    visible(anchor.locator("code"))
    page.wait_for_timeout(700)
    before = position()
    require(before > 0, "Not reading partway through a long transcript")
    expect(diff).not_to_be_in_viewport()
    expect(jump).to_have_text("Latest diff")
    jump.focus()
    page.keyboard.press("Enter")
    top = diff.locator(":scope > summary")
    expect(top).to_be_focused()
    page.keyboard.press("Tab")
    page.keyboard.press("Enter")
    source = diff.locator(".diff-file").first.locator("code")
    expect(source).to_contain_text("count.saturating_sub(1)")
    expect(source).to_be_in_viewport(ratio=0.98)
    expect(jump).to_contain_text("Back")
    page.wait_for_timeout(900)
    require(position() > before, "Patch did not become the reading target")
    case("diff-jump", "Open an earlier command and use Latest diff, Tab, Enter",
         "Latest reported file accessible without finding it by scrolling",
         initialOffset=before, patchOffset=position())

    page.keyboard.press("Escape")
    expect(jump).to_be_focused()
    expect(jump).to_have_text("Latest diff")
    page.wait_for_timeout(800)
    require(abs(position() - before) <= 1, "Incorrect scroll position on Escape")
    visible(anchor.locator("code"))
    expect(diff).not_to_have_attribute("open", "")
    case("diff-return", "Press Escape within the target",
         "Earlier expanded command is back at its prior position; focus on Latest diff",
         initialOffset=before, restoredOffset=position())

    jump.click()
    visible(source)
    jump.click()
    expect(jump).to_have_text("Latest diff")
    visible(anchor.locator("code"))
    require(abs(position() - before) <= 1, "Incorrect scroll position on pointer return")
    jump.click()
    page.keyboard.press("Alt+c")
    expect(jump).to_have_count(0)
    row.click()
    expect(jump).to_have_text("Latest diff")
    expect(diff).not_to_have_attribute("open", "")
    page.wait_for_timeout(700)
    require(not writes, "Local review caused a write")
    case("diff-return-scope", "Click Back, jump again, switch to New chat and reopen the old thread",
         "Pointer also restores the command; no pending jump crosses chat navigation",
         writes=len(writes))


def pending(page, origin, case):
    """A separate New chat request waits; playback must not resend it."""
    held = []
    page.goto(origin, wait_until="domcontentloaded")
    row = page.locator("#chat-list .row")
    expect(row).to_have_count(1)
    page.keyboard.press("Alt+c")
    page.locator("#chat-model").fill("fixture")
    page.locator("#message").fill("Keep this separate draft")
    url = "**/api/v1/chat/send"
    page.route(url, lambda route: held.append(route))
    with page.expect_request(url):
        page.keyboard.press("Control+Enter")
    try:
        expect(page.locator("#chat-pending")).to_have_text("Sending…")
        row.click()
        expect(page.locator("#chat-pending")).to_have_text("Waiting for confirmation…")
        jump = page.locator("#chat-patch")
        diff = page.locator('#chat-history [data-kind="diff"]')
        expect(jump).to_be_enabled()
        jump.click()
        expect(diff.locator(":scope > summary")).to_be_focused(timeout=1500)
        expect(jump).to_contain_text("Back")
        page.wait_for_timeout(850)
        page.keyboard.press("Escape")
        expect(jump).to_be_focused()
        expect(jump).to_have_text("Latest diff")
        expect(page.locator(".chat-composer button.primary")).to_be_disabled()
        require(len(held) == 1, "Local navigation repeated a send")
    finally:
        for request in held:
            request.abort()
    expect(page.locator("#chat-error")).to_contain_text("No confirmation")
    page.keyboard.press("Alt+c")
    expect(page.locator("#message")).to_have_value("Keep this separate draft")
    page.wait_for_timeout(600)
    expect(row).to_have_count(1)
    require(len(held) == 1, "Dropped request replayed")
    case("diff-pending", "Hold a different new chat send, reopen the old thread and jump back",
         "Local patch review works while the send is held; no second send, no lost draft",
         heldAndAborted=len(held))


def many(page, origin, case):
    posts = []
    page.on("request", lambda request: posts.append(True) if request.method != "GET" else None)
    page.goto(origin, wait_until="domcontentloaded")
    page.locator("#chat-list .row").click()
    feed = page.locator("#feed")
    history = page.locator("#chat-history")
    report = page.locator("#command-report")
    expect(report).to_contain_text("54 succeeded")
    expect(report).to_contain_text("4 failed")
    expect(history.locator('[data-kind="result"]')).to_have_count(58)
    expect(history.locator('[data-kind="command"]')).to_have_count(58)
    failed = history.locator('[data-kind="result"]').filter(has=page.locator("summary", has_text="· failed ·"))
    expect(failed).to_have_count(4)
    positions = failed.evaluate_all("rs=>rs.map(r=>r.offsetTop)")
    require(all(b - a > 800 for a, b in zip(positions, positions[1:])), "Failures are not separated")
    expect(history.locator('[data-kind="result"] code', has_text="#999 · failed")).to_have_count(1)
    message = page.locator("#message")
    draft = "Bản nháp β\ncheck failure #1"
    message.fill(draft)
    message.evaluate("e=>e.setSelectionRange(1,8,'backward')")
    jump = page.locator("#chat-failure")
    previous = page.get_by_role("button", name="Previous failure", exact=True)
    following = page.get_by_role("button", name="Next failure", exact=True)
    position = page.locator("#failure-nav [role=status]")
    page.set_viewport_size({"width": 340, "height": 650})
    page.wait_for_timeout(330)
    feed.focus()
    initial = feed.evaluate("f=>f.scrollTop")
    jump.focus()
    page.keyboard.press("Enter")

    def verify_failure(number):
        row = failed.nth(number - 1)
        receipt = [1, 11, 29, 47][number - 1]
        expect(row.locator("summary")).to_be_focused()
        expect(row.locator("summary")).to_contain_text(f"#{receipt} · failed")
        expect(row.locator("#failure-origin")).to_contain_text(f"Reported command #{receipt}")
        expect(row.locator("#failure-origin samp")).to_have_text(
            "cargo test -- '<mark>β</mark>'" if number == 1 else f"Check fixture section {receipt-2}")
        expect(row.locator("#failure-origin mark")).to_have_count(0)
        expect(position).to_have_text(f"Failure {number} of 4")
        expect(previous).to_be_in_viewport(ratio=.98)
        expect(following).to_be_in_viewport(ratio=.98)
        expect(row.locator("code")).to_be_in_viewport(ratio=.98)
        expect(message).to_have_value(draft)
        page.wait_for_timeout(360)

    verify_failure(4)
    expect(following).to_be_disabled()
    for index in (3, 2, 1):
        page.keyboard.press("Tab")
        expect(previous).to_be_focused()
        page.keyboard.press("Enter")
        verify_failure(index)
    expect(previous).to_be_disabled()
    require(not posts, "Review resubmitted a tool")
    case("older-failures", "Review all four failures among 58 receipts by keyboard",
         "Exactly #47, #29, #11, #1; no lookalike output, no wrap or command", rowPositions=positions)
    following.click()
    verify_failure(2)
    page.keyboard.press("Escape")
    expect(jump).to_be_focused()
    expect(page.locator("#failure-nav,#failure-origin")).to_have_count(0)
    expect(history.locator("[data-kind=result][open]")).to_have_count(0)
    require(abs(feed.evaluate("f=>f.scrollTop")-initial) <= 1, "Did not restore the reading position")
    expect(message).to_have_value(draft)
    require(message.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]")
            == [1, 8, "backward"], "Lost draft selection")
    jump.click()
    verify_failure(4)
    page.keyboard.press("Escape")
    require(not posts, "Review caused a write")
    case("failure-return", "Advance to the next failure; Escape, reopen and Escape",
         "The original reader and draft return; reviewing again starts from the latest failure")



def many_zoom(page, origin, case):
    writes = []
    page.on("request", lambda request: writes.append(True) if request.method != "GET" else None)
    page.goto(origin, wait_until="domcontentloaded")
    page.locator("#chat-list .row").click()
    feed = page.locator("#feed")
    jump = page.locator("#chat-failure")
    failures = page.locator('#chat-history [data-kind="result"]').filter(
        has=page.locator("summary", has_text="· failed ·"))
    expect(failures).to_have_count(4)
    previous = page.get_by_role("button", name="Previous failure", exact=True)
    following = page.get_by_role("button", name="Next failure", exact=True)
    message = page.locator("#message")
    draft = "Bản nháp β: xem lỗi"
    message.fill(draft)
    message.evaluate("e=>e.setSelectionRange(1,8,'backward')")

    def row_position(index, receipt):
        summary = failures.nth(index).locator(":scope > summary")
        expect(summary).to_be_focused()
        expect(summary).to_contain_text(f"#{receipt} · failed")
        expect(page.locator("#failure-nav [role=status]")).to_have_text(f"Failure {index + 1} of 4")
        apparent = summary.evaluate("""e=>{
            const r=e.getBoundingClientRect(), f=document.getElementById('feed').getBoundingClientRect();
            return {top:r.top-f.top, bottom:r.bottom-f.bottom};
        }""")
        require(-1 <= apparent["top"] <= 24 and apparent["bottom"] <= 0,
                f"Failure #{receipt} not at the visible top of the feed: {apparent}")
        return apparent["top"]

    for zoom in ("1", "1.5", "0.8"):
        page.evaluate("z=>document.documentElement.style.zoom=z", zoom)
        feed.evaluate("e=>e.scrollTop=300")
        origin_top = feed.evaluate("e=>e.scrollTop")
        jump.click()
        latest_top = row_position(3, 47)
        page.keyboard.press("Tab")
        expect(previous).to_be_focused()
        page.keyboard.press("Enter")
        older_top = row_position(2, 29)
        expect(following).to_be_in_viewport(ratio=.98)
        following.click()
        next_top = row_position(3, 47)
        page.keyboard.press("Escape")
        expect(jump).to_be_focused()
        expect(page.locator("#failure-nav,#failure-origin")).to_have_count(0)
        require(abs(feed.evaluate("e=>e.scrollTop") - origin_top) <= 1, "Changed return scroll")
        expect(message).to_have_value(draft)
        require(message.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]")
                == [1, 8, "backward"], "Lost draft selection")
        require(not writes, "Review sent a write")
        case(f"failure-css-zoom-{zoom}", f"Jump, Previous, Next and Escape at CSS zoom {zoom}",
             "Exact failure summaries stay visible; Escape restores reader, focus and draft",
             summaryTop=[latest_top, older_top, next_top], cssZoom=zoom)

def outcomes(page, origin, case):
    writes = []
    page.on("request", lambda req: writes.append(True) if req.method != "GET" else None)
    page.goto(origin, wait_until="domcontentloaded")
    page.locator("#chat-list .row").click()
    status = page.locator(".chat-state .status")
    expect(status).to_have_attribute("data-state", "completed")
    expect(status).to_have_text("Turn completed")
    summary = page.locator("#command-report")
    visible(summary)
    expect(summary).to_contain_text("36 succeeded")
    expect(summary).to_contain_text("1 failed")
    actions = page.locator("#chat-history [data-kind=result]")
    expect(actions).to_have_count(37)
    failed = actions.first
    expect(failed).not_to_be_in_viewport()
    page.wait_for_timeout(700)
    case("command-outcomes", "Read a settled turn with 37 reported command results",
         "Turn completion is separate from the failed command and subsequent successes",
         commandReport=summary.inner_text())

    jump = page.locator("#chat-failure")
    before = page.locator("#feed").evaluate("feed => feed.scrollTop")
    jump.focus()
    page.keyboard.press("Enter")
    expect(failed.locator("summary")).to_be_focused()
    expect(failed.locator("code")).to_be_in_viewport(ratio=0.98)
    expect(failed.locator("code")).to_contain_text("#1 · failed · exit 1 · 32 ms")
    expect(failed.locator("code")).to_contain_text("fixture error")
    page.wait_for_timeout(850)
    page.keyboard.press("Escape")
    expect(jump).to_be_focused()
    require(abs(page.locator("#feed").evaluate("feed => feed.scrollTop") - before) <= 1,
            "Did not return to the previous source position")
    case("command-show-failure", "Open the reported failure and return with Escape",
         "Matching exit code, duration and output are visible; keyboard returns to the reader",
         command=failed.locator("summary").inner_text())

    patch = page.locator("#chat-patch")
    jump.click()
    patch.click()
    expect(jump).not_to_contain_text("Back")
    expect(patch).to_contain_text("Back")
    visible(page.locator(".diff-file").first)
    page.wait_for_timeout(650)
    jump.click()
    expect(patch).to_have_text("Latest diff")
    expect(jump).to_contain_text("Back")
    visible(failed.locator("code"))
    jump.click()
    expect(failed).not_to_be_in_viewport()
    page.keyboard.press("Alt+c")
    expect(summary).to_have_count(0)
    require(not writes, "Review attempted to rerun a command")
    case("command-switch-target", "Move between diff and failed command, then start a new draft",
         "Only one return target; no repeated command and no outcome carried to a new chat",
         writes=len(writes))


def failed_command(page, origin, case):
    """Do not use the nearest start, the nearest result, or command-like output."""
    page.goto(origin, wait_until="domcontentloaded")
    row = page.locator("#chat-list .row")
    expect(row).to_have_count(1)
    row.click()
    feed = page.locator("#feed")
    jump = page.locator("#chat-failure")
    source = page.locator("#failure-origin")
    result = page.locator("#chat-history [data-kind=result]").nth(1)
    expect(result.locator("summary")).to_contain_text("#1 · failed")
    expect(page.locator("#command-report")).to_contain_text("37 succeeded")
    expect(source).to_have_count(0)
    page.set_viewport_size({"width": 340, "height": 650})
    page.wait_for_timeout(350)
    writes = []
    page.on("request", lambda r: writes.append(r.method) if r.method != "GET" else None)
    top = feed.evaluate("f => f.scrollTop")
    jump.focus()
    page.keyboard.press("Enter")
    expect(result.locator("summary")).to_be_focused()
    expect(source.locator("strong")).to_have_text("Reported command #1")
    expect(source.locator("samp")).to_have_text("cargo test -- '<mark>β</mark>'")
    expect(source.locator("mark,button,a")).to_have_count(0)
    expect(source).to_be_in_viewport(ratio=0.98)
    expect(result.locator("code")).to_contain_text("fixture error")
    expect(result.locator("code")).to_be_in_viewport(ratio=0.98)
    page.wait_for_timeout(750)
    page.keyboard.press("Tab")
    expect(source.locator("samp")).to_be_focused()
    page.keyboard.press("Escape")
    expect(source).to_have_count(0)
    expect(jump).to_be_focused()
    require(abs(feed.evaluate("f => f.scrollTop") - top) <= 1, "Reader position lost")
    require(not writes, "Reading a command submitted a request")
    case("command-interleaved", "Open #1's failure after #2 starts, prints a lookalike header and finishes",
         "Only #1's command as inert text, exit and output visible at 340px; Esc restores the reader",
         writes=len(writes), width=340)
    page.set_viewport_size({"width": 1370, "height": 900})
    page.keyboard.press("Alt+c")
    page.locator("#chat-model").fill("fixture")
    page.locator("#message").fill("Independent draft β")
    held = []
    url = "**/api/v1/chat/send"
    page.route(url, lambda r: held.append(r))
    with page.expect_request(url):
        page.keyboard.press("Control+Enter")
    try:
        row.click()
        expect(page.locator("#chat-pending")).to_have_text("Waiting for confirmation…")
        jump.click()
        expect(source.locator("samp")).to_have_text("cargo test -- '<mark>β</mark>'")
        page.wait_for_timeout(550)
        page.locator("#chat-patch").click()
        expect(source).to_have_count(0)
        jump.click()
        expect(source).to_have_count(1)
        page.keyboard.press("Alt+c")
        expect(source).to_have_count(0)
        expect(page.locator("#message")).to_have_value("Independent draft β")
    finally:
        for request in held:
            request.abort()
    expect(page.locator("#chat-error")).to_contain_text("No confirmation")
    expect(page.locator("#message")).to_have_value("Independent draft β")
    page.wait_for_timeout(550)
    require(len(held) == 1 and writes == ["POST"], "Command repeated or additional request made")
    case("command-origin-pending", "Hold a separate send; open a failure, a patch, and return to the draft",
         "The temporary reference retires on both transitions, no retry, original draft unchanged",
         heldAndAborted=len(held))


def wide(page, origin, case):
    # Search and four pointer shortcuts are also keyboard-accessible, before
    # the unchanged list of native summary controls.
    writes = []
    page.on("request", lambda req: writes.append(True) if req.method != "GET" else None)
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("#chat-list .row")).to_have_count(1)
    page.keyboard.press("Alt+c")
    draft = "Nháp β chưa gửi"
    page.locator("#message").fill(draft)
    page.locator("#chat-list .row").click()
    anchor = page.locator("#chat-history [data-kind=command]").nth(17)
    anchor.locator("summary").click()
    visible(anchor.locator("code"))
    expect(anchor).to_have_attribute("open", "")
    anchor_text = anchor.text_content()
    feed = page.locator("#feed")
    before = feed.evaluate("e => e.scrollTop")
    jump = page.locator("#chat-patch")
    jump.focus()
    page.keyboard.press("Enter")
    patch = page.locator("#chat-history [data-kind=diff]")
    expect(patch).to_have_count(1)
    expect(patch.locator(":scope > summary")).to_be_focused()
    files = patch.locator(".diff-file")
    expect(files).to_have_count(43)
    raw = "".join(files.locator("code").all_text_contents())
    require(hashlib.sha256(raw.encode()).hexdigest() ==
            "fbd4e7f3f4e253290738373679325748690d99cfab69d20fa7fdf0dc17dfe65e", "C4 fixture drift")
    expect(files.nth(3).locator("summary")).to_be_in_viewport(ratio=0.98)
    expect(files.last).not_to_be_in_viewport()
    page.wait_for_timeout(650)
    page.keyboard.press("Tab")
    find = patch.get_by_role("searchbox", name="Find a file in this diff")
    expect(find).to_be_focused(timeout=1400)
    previous = patch.get_by_role("button", name="Previous visible file")
    following = patch.get_by_role("button", name="Next visible file")
    expand = patch.get_by_role("button", name="Expand visible files")
    collapse = patch.get_by_role("button", name="Collapse visible files")
    page.keyboard.press("Tab")
    expect(previous).to_be_focused()
    page.keyboard.press("Tab")
    expect(following).to_be_focused()
    page.keyboard.press("Tab")
    expect(expand).to_be_focused()
    page.keyboard.press("Tab")
    expect(collapse).to_be_focused()
    for _ in range(4):
        page.keyboard.press("Tab")
    first = files.nth(3)
    expect(first.locator("summary")).to_be_focused()
    page.keyboard.press("Enter")
    expect(first.locator("code .add").last).to_have_text("+let a17 = 1;\n")
    visible(first.locator("code"))
    page.wait_for_timeout(550)
    page.keyboard.press("Enter")
    page.keyboard.press("Escape")
    expect(jump).to_be_focused()
    require(abs(feed.evaluate("e => e.scrollTop") - before) <= 1, "Reader moved")
    case("diff-wide-reader", "Latest diff, Tab through Find, Previous, Next, Expand, Collapse and four files, inspect unit00, fold and Escape",
         "Same C4 patch, file visible and focus returns to the exact command", files=43,
         bytes=len(raw.encode()), focusSteps=9)

    page.keyboard.press("Enter")
    page.keyboard.press("Tab")
    find.fill("UNIT3")
    expect(patch.locator("output")).to_have_text("10 of 43")
    expect(patch.locator(".diff-file:visible")).to_have_count(10)
    page.wait_for_timeout(500)
    page.keyboard.press("Shift+Enter")
    expect(files.last.locator("summary")).to_be_focused()
    expect(files.last.locator("code")).to_be_visible()
    expect(files.last.locator("code")).to_contain_text("src/unit39.rs")
    visible(files.last.locator("code"))
    expect(patch.locator(".diff-file[open]")).to_have_count(1)
    page.wait_for_timeout(700)
    page.keyboard.press("ArrowUp")
    expect(files.nth(41).locator("summary")).to_be_focused()
    page.keyboard.press("ArrowDown")
    expect(files.last.locator("summary")).to_be_focused()
    page.keyboard.press("Escape")
    expect(find).to_be_focused()
    expect(find).to_have_value("UNIT3")
    case("diff-wide-file", "Find UNIT3, Shift+Enter for last match, move between neighbors, Escape",
         "File 43 opens directly, only matching summaries participate and the query is preserved",
         match="src/unit39.rs", matches=10)

    following.click()
    expect(files.nth(33).locator("summary")).to_be_focused()
    expect(files.nth(33).locator("code")).to_contain_text("src/unit30.rs")
    expect(files.nth(33).locator("code")).to_be_visible()
    previous.focus()
    page.keyboard.press("Enter")
    expect(files.last.locator("summary")).to_be_focused()
    expect(files.last.locator("code")).to_be_visible()
    require(not writes, "Diff navigation sent a command")
    case("diff-wide-pointer", "Click Next after unit39, then activate Previous with Enter",
         "Focus and open the first visible match, then wrap back; no commands or file lookup",
         matches=10, first="src/unit30.rs", last="src/unit39.rs", writes=len(writes))

    find.fill("<mark>empty β</mark>")
    expect(patch.locator("output")).to_have_text("No matches")
    expect(patch.locator(".diff-file:visible")).to_have_count(0)
    expect(previous).to_be_disabled()
    expect(following).to_be_disabled()
    expect(expand).to_be_disabled()
    expect(collapse).to_be_disabled()
    page.keyboard.press("Enter")
    expect(find).to_be_focused()
    page.wait_for_timeout(500)
    page.keyboard.press("Escape")
    expect(find).to_have_value("")
    expect(patch.locator(".diff-file:visible")).to_have_count(43)
    expect(previous).to_be_enabled()
    expect(following).to_be_enabled()
    expect(expand).to_be_enabled()
    expect(collapse).to_be_enabled()
    expect(files.last.locator("code")).to_be_visible()
    require("".join(files.locator("code").all_text_contents()) == raw, "Source modified")
    expect(patch.locator("mark,a")).to_have_count(0)
    case("diff-wide-clear", "Search a line of patch source, clear the unmatched path with Escape",
         "Only names match; all files and their disclosure states return unchanged", files=43)

    # Use an ordinary disclosure to open a nonmatching file before bulk
    # operations. Filtering must hide the row without changing its open state.
    before_bulk = files.evaluate_all("rows => rows.map(r => [r.hidden, r.hasAttribute('open')])")
    outside = first
    expect(outside).not_to_have_attribute("open", "")
    expect(outside.locator("summary")).to_be_visible()
    outside.locator("summary").click()
    expect(outside).to_have_attribute("open", "")
    find.fill("UNIT3")
    expect(outside).to_be_hidden()
    expect(outside).to_have_attribute("open", "")
    expect(patch.locator(".diff-file:visible")).to_have_count(10)
    expect(patch.locator(".diff-file:visible summary bdi")).to_have_text(
        [f"src/unit{i}.rs" for i in range(30, 40)])
    expect(anchor).to_have_attribute("open", "")
    require(anchor.text_content() == anchor_text, "Command receipt changed")
    names = files.locator("summary bdi").all_text_contents()
    marker = patch.locator(".diff-file > summary[data-diff-current]")
    expect(marker).to_have_count(1)
    marker_text = marker.text_content()
    states = files.evaluate_all("rows => rows.map(r => [r.hidden, r.hasAttribute('open')])")

    def bulk_state(opened):
        count = 10 if opened else 0
        expect(patch.locator(".diff-file:not([hidden])[open]")).to_have_count(count)
        expected = [[hidden, was_open if hidden else opened] for hidden, was_open in states]
        require(files.evaluate_all("rows => rows.map(r => [r.hidden, r.hasAttribute('open')])")
                == expected, "Bulk disclosure changed filtered rows")
        expect(outside).to_be_hidden()
        expect(outside).to_have_attribute("open", "")
        expect(find).to_have_value("UNIT3")
        expect(patch.locator("output")).to_have_text("10 of 43")
        expect(marker).to_have_count(1)
        require(marker.text_content() == marker_text, "Navigation marker changed")
        require(files.locator("summary bdi").all_text_contents() == names, "File order changed")
        require("".join(files.locator("code").all_text_contents()) == raw, "Source modified")
        expect(anchor).to_have_attribute("open", "")
        require(anchor.text_content() == anchor_text, "Command receipt changed")
        require(not writes, "Bulk disclosure sent a command")

    expand.focus()
    page.keyboard.press("Enter")
    expect(expand).to_be_focused()
    bulk_state(True)
    collapse.click()
    expect(collapse).to_be_focused()
    bulk_state(False)
    expand.click()
    expect(expand).to_be_focused()
    bulk_state(True)
    collapse.focus()
    page.keyboard.press("Space")
    expect(collapse).to_be_focused()
    bulk_state(False)
    find.fill("<mark>empty β</mark>")
    expect(patch.locator("output")).to_have_text("No matches")
    expect(patch.locator(".diff-file:visible")).to_have_count(0)
    for button in (previous, following, expand, collapse):
        expect(button).to_be_disabled()
    expect(outside).to_have_attribute("open", "")
    page.keyboard.press("Escape")
    expect(find).to_have_value("")
    expect(patch.locator(".diff-file:visible")).to_have_count(43)
    for button in (previous, following, expand, collapse):
        expect(button).to_be_enabled()
    expect(outside.locator("code")).to_be_visible()
    require("".join(files.locator("code").all_text_contents()) == raw, "Source modified")
    expect(anchor).to_have_attribute("open", "")
    require(anchor.text_content() == anchor_text and not writes, "Review changed a receipt or sent a command")
    case("diff-wide-bulk", "Expand and collapse UNIT3 matches with Enter, click and Space, then clear",
         "Only ten visible rows change; hidden open file returns; marker, query, text and command receipt unchanged",
         matches=10, writes=len(writes))

    # Restore the pre-bulk disclosures via native summaries before the
    # existing narrow-screen journey. Do not change its setup or fixture.
    for i, (_, was_open) in enumerate(before_bulk):
        if (files.nth(i).get_attribute("open") is not None) != was_open:
            files.nth(i).locator("summary").click()
    require(files.evaluate_all("rows => rows.map(r => [r.hidden, r.hasAttribute('open')])")
            == before_bulk, "Prior disclosures not restored before narrow review")

    page.set_viewport_size({"width": 340, "height": 650})
    find.fill("empty input")
    page.keyboard.press("Enter")
    expect(files.nth(1).locator("summary")).to_be_focused()
    visible(files.nth(1).locator("code"))
    expect(files.nth(1).locator("code")).to_contain_text("<mark>empty β</mark>")
    require(patch.evaluate("d => d.scrollWidth <= d.clientWidth"), "Horizontal overflow")
    page.wait_for_timeout(850)
    page.keyboard.press("Escape")
    page.keyboard.press("Escape")
    page.keyboard.press("Escape")
    expect(jump).to_be_focused()
    page.keyboard.press("Alt+c")
    expect(page.locator("#message")).to_have_value(draft)
    expect(page.locator(".diff-find")).to_have_count(0)
    require(not writes, "A local review sent a command")
    case("diff-wide-narrow", "Search a path with spaces from 340px, open, back out, return to New chat",
         "File and literal source are legible. No stale filter, modified draft or commands.",
         width=340, writes=len(writes))


def focus_review(page, origin, case):
    writes = []
    page.on("request", lambda req: writes.append(True) if req.method != "GET" else None)
    page.goto(origin, wait_until="domcontentloaded")
    row = page.locator("#chat-list .row")
    row.click()
    draft = "\nXem lại dòng cuối β trước khi gửi."
    message = page.locator("#message")
    message.fill(draft)
    message.evaluate("""el => {
        window.firstDraft = el;
        el.setSelectionRange(1, 12, 'backward');
    }""")

    def preserved():
        expect(message).to_have_value(draft)
        require(message.evaluate("""e => [e === window.firstDraft, e.selectionStart,
            e.selectionEnd, e.selectionDirection]""") == [True, 1, 12, "backward"], "Lost caret")

    page.set_viewport_size({"width": 340, "height": 650})
    feed = page.locator("#feed")
    jump = page.locator("#chat-patch")
    review = page.locator("#chat-review")
    anchor = page.locator("#chat-history [data-kind=command]").nth(17)
    anchor.locator("summary").click()
    visible(anchor.locator("code"))
    page.wait_for_timeout(400)
    before, height = feed.evaluate("f=>[f.scrollTop, f.clientHeight]")
    jump.focus()
    page.keyboard.press("Enter")
    page.keyboard.press("Tab")
    page.keyboard.press("Tab")
    page.keyboard.press("Enter")
    file = page.locator("#chat-history .diff-file").nth(1)
    line = file.locator("code .add").last
    expect(file.locator("code")).to_be_visible()
    expect(line).to_have_text("+}\n")
    page.wait_for_timeout(450)
    unexpanded = line.evaluate("l=>l.getBoundingClientRect().bottom")
    expect(review).to_have_accessible_name("Focus review", timeout=1400)
    review.focus()
    page.keyboard.press("Enter")
    expect(review).to_have_accessible_name("Show draft")
    expect(message).to_be_hidden()
    expect(page.get_by_role("button", name="Send message")).to_have_count(0)
    expect(page.locator(".chat-access")).to_contain_text("only in the desktop app")
    visible(page.locator(".chat-access"))
    visible(page.locator("#command-report .failure"))
    expect(line).to_be_in_viewport(ratio=0.98)
    expect(file.locator("code .add").first).to_be_in_viewport(ratio=0.98)
    preserved()
    new_height = feed.evaluate("f=>f.clientHeight")
    require(new_height > height, "No additional reading space")
    page.wait_for_timeout(850)
    case("review-space", "Jump to an added file at 340 × 650, then choose Focus review",
         "Last added line visible, failed command and access limits still visible, caret retained",
         heightBefore=height, heightAfter=new_height, priorLastLineBottom=unexpanded)

    page.keyboard.press("Control+k")
    expect(page.locator("#mission-search")).to_be_visible()
    page.keyboard.press("Escape")
    expect(page.locator("#mission-search")).to_have_count(0)
    expect(review).to_have_accessible_name("Show draft")
    file.locator("code").focus()
    page.keyboard.press("Escape")
    expect(jump).to_be_focused()
    expect(review).to_have_accessible_name("Focus review")
    expect(message).to_be_visible()
    preserved()
    require(abs(feed.evaluate("e=>e.scrollTop") - before) <= 1, "Lost command position")
    page.wait_for_timeout(500)
    case("review-return", "Escape the palette, then Escape the expanded patch",
         "Palette dismissed before review. Earlier reader position and draft selection restored",
         before=before, after=feed.evaluate("e=>e.scrollTop"))

    review.click()
    expect(message).to_be_hidden()
    review.click()
    expect(message).to_be_focused()
    preserved()
    review.click()
    page.keyboard.press("Alt+c")
    expect(review).to_have_count(0)
    expect(message).to_be_visible()
    expect(message).to_have_value("")
    page.set_viewport_size({"width": 1370, "height": 900})
    row.click()
    expect(review).to_have_accessible_name("Focus review")
    expect(message).to_have_value(draft)
    review.click()
    page.context.clear_cookies()
    page.locator('header [data-action="refresh"]').click()
    visible(page.locator("#token"))
    expect(page.locator("#chat-controls,#chat-history,#message")).to_have_count(0)
    require(not writes, "Review sent a command")
    page.wait_for_timeout(550)
    case("review-retire", "Restore the draft, switch chats and expire pairing during review",
         "Review state does not travel to another chat. Pairing loss retires the transcript", writes=0)


def main():
    args = options()
    require(re.fullmatch("[0-9a-f]{40}", args.revision), "Use a full revision")
    scenario = os.environ.get("DREAMING_DIFF_CASE", "paths")
    runs = {"paths": exercise, "navigate": navigate, "pending": pending, "outcomes": outcomes, "wide": wide,
            "focus": focus_review, "cause": failed_command, "many": many, "many-zoom": many_zoom}
    require(scenario in runs, "Unknown diff scenario")
    mode = "--review-long-diff" if scenario in ("navigate", "outcomes", "focus") else "--review-diff"
    if scenario == "wide":
        mode = "--review-wide-diff"
    if scenario == "cause":
        mode = "--review-interleaved"
    if scenario in ("many", "many-zoom"):
        mode = "--review-many-failures"
    fixture = Path(os.environ["DREAMING_HISTORY_FIXTURE"]).resolve(strict=True)
    require(fixture.stem.startswith("embedded_chat-"), "Use cargo's embedded_chat test executable")
    report = dict(scenario=scenario, candidate=args.revision, profile=args.profile, platform=platform.platform(),
                  requirement="CORE_A reported diff review (paired browser only)",
                  setup="Fresh private desktop host, grant, scripted turn, drop + reopen, paired browser",
                  mode="Rust Embedded + WASM + stdio fixture; no model, no native window, no project edits",
                  server=digest(args.server), fixture=digest(fixture), driver=digest(Path(__file__)),
                  assets={name: digest(args.dist / name) for name in
                          ["index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm"]},
                  cases=[], complete=False)
    with tempfile.TemporaryDirectory(prefix="dreaming-review-") as folder, sync_playwright() as pw:
        owner = Path(folder).resolve()
        result = subprocess.run([fixture, mode], cwd=owner, env=isolated(owner),
                                check=True, capture_output=True, timeout=25)
        root = Path(json.loads(result.stdout.splitlines()[-1])["review"]).resolve(strict=True)
        require(root.parent == owner, "Unexpected temporary fixture location")
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        report["browser"] = browser.version
        try:
            with service(args, root, process_fixture=fixture if scenario in ("pending", "cause") else None) as (origin, token):
                record(args, browser, origin, token, root, report, runs[scenario])
            report["complete"] = True
        finally:
            browser.close()
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
