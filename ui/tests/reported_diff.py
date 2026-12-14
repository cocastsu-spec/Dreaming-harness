"""Reopen private scripted history in a real paired release browser for review.

Build cargo test -p dreaming-server --features desktop --test embedded_chat
--release --no-run. Set DREAMING_HISTORY_FIXTURE to that test executable,
then run as for core_journey.py. No direct store writes or mocked HTTP.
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


def main():
    args = options()
    require(re.fullmatch("[0-9a-f]{40}", args.revision), "Use a full revision")
    fixture = Path(os.environ["DREAMING_HISTORY_FIXTURE"]).resolve(strict=True)
    require(fixture.stem.startswith("embedded_chat-"), "Use cargo's embedded_chat test executable")
    report = dict(candidate=args.revision, profile=args.profile, platform=platform.platform(),
                  requirement="CORE_A reported diff review (paired browser only)",
                  setup="Fresh private desktop host, grant, scripted turn, drop + reopen, paired browser",
                  mode="Rust Embedded + WASM + stdio fixture; no model, no native window, no project edits",
                  server=digest(args.server), fixture=digest(fixture), driver=digest(Path(__file__)),
                  assets={name: digest(args.dist / name) for name in
                          ["index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm"]},
                  cases=[], complete=False)
    with tempfile.TemporaryDirectory(prefix="dreaming-review-") as folder, sync_playwright() as pw:
        owner = Path(folder).resolve()
        result = subprocess.run([fixture, "--review-diff"], cwd=owner, env=isolated(owner),
                                check=True, capture_output=True, timeout=25)
        root = Path(json.loads(result.stdout.splitlines()[-1])["review"]).resolve(strict=True)
        require(root.parent == owner, "Unexpected temporary fixture location")
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        report["browser"] = browser.version
        try:
            with service(args, root) as (origin, token):
                record(args, browser, origin, token, root, report, exercise)
            report["complete"] = True
        finally:
            browser.close()
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
