"""Reopen private scripted history in a real paired release browser for review.

Build cargo test -p dreaming-server --features desktop --test embedded_chat
--release --no-run. Set DREAMING_HISTORY_FIXTURE to that test executable,
then run as for core_journey.py. Set DREAMING_DIFF_CASE=navigate for a long
transcript and the jump / return journey, pending for a held send,
or outcomes to review reported results separately from turn completion. No direct store writes or mocked HTTP.
"""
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


def main():
    args = options()
    require(re.fullmatch("[0-9a-f]{40}", args.revision), "Use a full revision")
    scenario = os.environ.get("DREAMING_DIFF_CASE", "paths")
    runs = {"paths": exercise, "navigate": navigate, "pending": pending, "outcomes": outcomes}
    require(scenario in runs, "Unknown diff scenario")
    mode = "--review-long-diff" if scenario in ("navigate", "outcomes") else "--review-diff"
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
            with service(args, root, process_fixture=fixture if scenario == "pending" else None) as (origin, token):
                record(args, browser, origin, token, root, report, runs[scenario])
            report["complete"] = True
        finally:
            browser.close()
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
