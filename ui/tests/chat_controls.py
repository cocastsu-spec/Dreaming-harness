"""Exercise the real Rust host and WASM with an isolated stdio protocol fixture.

Only delay a request, never synthesize an HTTP response or native result.
Neither a provider qualification nor Windows/WebView2 evidence.
"""
import json
import os
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def terminal_draft(page, prompt, status, title, occupied):
    message = page.locator("#message")
    edited = "\n  fn beta() {\n    project(λ);\n  }" if prompt == "disconnect" else "\n\n  # β\n  more code\n"
    held = []
    url = "**/api/v1/chat/send"
    page.route(url, lambda route: held.append(route))
    message.fill(prompt)
    with page.expect_request(url):
        page.keyboard.press("Control+Enter")
    expect(page.locator("#chat-pending")).to_have_text("Sending…")
    message.fill(edited)
    message.evaluate('e => e.setSelectionRange(2, 9, "backward")')
    held[0].continue_()
    page.unroute(url)
    if prompt == "interrupt":
        expect(page.locator(".chat-state .status")).to_have_text("running")
        expect(message).to_be_focused()
        assert message.input_value() == edited, "Draft text changed during update or recovery"
        page.locator('[data-action="chat.interrupt"]').click()
    expect(page.locator(".chat-state .status")).to_have_text(status)
    assert message.input_value() == edited, "Draft text changed during update or recovery"
    if prompt != "interrupt":
        expect(message).to_be_focused()
    assert message.evaluate('e => e.selectionStart === 2 && e.selectionEnd === 9 && e.selectionDirection === "backward"')
    expect(page.locator("#chat-draft-note")).to_contain_text("Unsent")
    expect(page.locator(".chat-composer [aria-label='Send message']")).to_have_count(0)
    page.keyboard.press("Alt+c")
    expect(message).to_have_value(occupied)
    page.locator("#chat-list .row").filter(has_text=title).click()
    assert message.input_value() == edited, "Draft text changed during update or recovery"
    expect(message).to_be_focused()
    assert message.evaluate('e => e.selectionStart === 2 && e.selectionEnd === 9 && e.selectionDirection === "backward"')
    recover = page.locator('[data-action="chat.recover"]')
    if occupied:
        expect(recover).to_be_disabled()
        page.keyboard.press("Alt+c")
        expect(message).to_have_value(occupied)
    else:
        count = page.locator("#chat-list .row").count()
        recover.click()
        expect(message).to_be_focused()
        assert message.input_value() == edited, "Draft text changed during update or recovery"
        expect(page.locator("#chat-list .row")).to_have_count(count)
        expect(page.locator("#chat-pending")).to_be_empty()


def failed_request(page):
    message = page.locator("#message")
    page.locator("#chat-model").fill("fixture")
    page.locator("#chat-effort").select_option("high")
    message.fill("disconnect")
    page.keyboard.press("Control+Enter")
    expect(page.locator(".chat-state .status")).to_have_text("failed")
    expect(page.locator(".chat-state")).to_contain_text("fixture")
    expect(message).to_have_count(0)
    recover = page.locator('[data-action="chat.reuse"]')
    expect(recover).to_be_enabled()
    requests = []
    page.on("request", lambda req: requests.append(True) if req.method == "POST" else None)
    count = page.locator("#chat-list .row").count()
    row = page.locator('#chat-list [title="disconnect"]')
    page.keyboard.press("Alt+c")
    page.locator("#chat-provider").select_option("claude")
    message.fill("Do not overwrite my draft")
    row.click()
    expect(recover).to_be_disabled()
    expect(page.locator(".request-recovery")).to_contain_text("already has a draft")
    page.keyboard.press("Alt+c")
    expect(message).to_have_value("Do not overwrite my draft")
    message.fill("")
    row.click()
    page.set_viewport_size({"width": 320, "height": 568})
    expect(recover).to_be_in_viewport(ratio=1)
    expect(recover).to_have_text("Draft with Codex")
    recover.focus()
    page.keyboard.press("Enter")
    expect(message).to_be_focused()
    expect(message).to_have_value("disconnect")
    expect(page.locator("#chat-provider")).to_have_value("codex")
    expect(page.locator("#chat-model")).to_have_value("")
    expect(page.locator("#chat-effort")).to_have_value("")
    expect(page.locator("#chat-history")).to_be_empty()
    expect(page.locator("#chat-list .row")).to_have_count(count)
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    assert not requests, "Copying a request must not start a turn or a lookup"
    page.set_viewport_size({"width": 1280, "height": 800})


def check(page):
    message = page.locator("#message")
    page.keyboard.press("Alt+c")
    expect(message).to_be_focused()
    expect(page.locator("#chat-provider")).to_have_value("codex")
    expect(page.locator("#chat-mode [value=workspace-write]")).to_have_count(0)
    page.locator("#chat-model").fill("fixture")

    # Hold the request while the user types a second draft. A second shortcut
    # cannot send it prematurely or replay the previous command.
    url = "**/api/v1/chat/send"
    held = []
    page.route(url, lambda route: held.append(route))
    message.fill("allow")
    message.evaluate("(e) => { window.live = e; e.setSelectionRange(1,3); }")
    with page.expect_request(url):
        page.keyboard.press("Control+Enter")
    expect(page.locator("#chat-pending")).to_have_text("Sending…")
    expect(page.locator("#chat-error")).to_be_empty()
    assert message.evaluate("e => window.live === e && e.selectionStart === 1 && e.selectionEnd === 3")
    expect(message).to_be_focused()
    expect(page.locator(".chat-composer button.primary")).to_be_disabled()
    message.fill("Separate draft β")
    message.evaluate("e => e.setSelectionRange(1,5)")
    page.keyboard.press("Control+Enter")
    assert len(held) == 1
    held[0].continue_()
    page.unroute(url)
    expect(page.locator("#chat-pending")).to_be_empty()
    expect(page.locator("#chat-list .row")).to_have_count(1)
    expect(message).to_have_value("Separate draft β")
    expect(message).to_be_focused()
    assert message.evaluate("e => e.selectionStart === 1 && e.selectionEnd === 5")

    # A completed turn must not collapse the tool details already being read.
    page.locator("#chat-list .row").click()
    approval = page.locator(".approval")
    expect(approval).to_be_visible()
    expect(approval.locator(".approval-command")).to_have_text("test")
    expect(approval.locator("p").first).to_contain_text("Working folder:")
    assert "turnId" not in approval.inner_text()
    approval.locator("summary").click()
    assert "turnId" in approval.inner_text()
    approval.locator("summary").click()
    tool = page.locator("#chat-history details.tool").first
    tool.locator("summary").focus()
    page.keyboard.press("Enter")
    assert tool.evaluate("e => { window.reading = e; return e.open; }")
    page.locator('[data-action="chat.allow"]').click()
    expect(page.locator(".answer p")).to_have_text("OK 字")
    expect(page.locator(".chat-state .status")).to_have_text("completed")
    assert tool.evaluate("e => e === window.reading && e.open")
    expect(page.locator(".decision summary")).to_have_text("Approved once")
    assert "wrong" not in page.locator("#chat-history").inner_text()

    # The draft remains scoped to New chat, not the turn that finished.
    expect(message).to_have_value("")
    message.fill("Private reply")
    page.keyboard.press("Alt+c")
    expect(message).to_have_value("Separate draft β")
    page.locator("#chat-list .row").click()
    expect(message).to_have_value("Private reply")
    terminal_draft(page, "disconnect", "failed", "allow", "Separate draft β")
    message.fill("deny")
    page.keyboard.press("Control+Enter")
    page.locator('[data-action="chat.decline"]').click()
    expect(page.locator(".chat-state .status")).to_have_text("completed")
    expect(page.locator(".decision summary")).to_have_text("Declined")
    # At the lower edge of a small feed, opening an operator receipt must
    # reveal its explanation without forcing the user to find it by hand.
    page.set_viewport_size({"width": 320, "height": 568})
    decision = page.locator(".decision")
    decision.evaluate("el => el.scrollIntoView({block: 'end'})")
    decision.locator("summary").click()
    expect(decision.locator("small")).to_be_in_viewport(ratio=1)
    assert decision.evaluate("""el => {
      const feed = document.querySelector('#feed').getBoundingClientRect();
      const row = el.getBoundingClientRect();
      return row.top >= feed.top - 1 && row.bottom <= feed.bottom + 1;
    }""")
    decision.locator("summary").click()
    page.set_viewport_size({"width": 1280, "height": 800})
    terminal_draft(page, "interrupt", "interrupted", "deny", "")
    failed_request(page)
    page.context.clear_cookies()
    page.keyboard.press("Alt+c")
    expect(page.locator("#token")).to_be_visible()
    expect(page.locator("#chat-list, #chat-history, #message")).to_have_count(0)


def main():
    args = options()
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-", "_").startswith("process_loopback_")
    with tempfile.TemporaryDirectory(prefix="chat-controls-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        page = browser.new_page()
        errors = []
        page.on("pageerror", lambda exc: errors.append(exc.name))
        with service(args, root, process_fixture=fixture) as (origin, token):
            connect(page, origin, token)
            check(page)
        assert not errors, errors
        report = {
            "candidate": args.revision, "profile": args.profile, "browser": browser.version,
            "serverSha256": digest(args.server), "wasmSha256": digest(args.dist / "dreaming_web_bg.wasm"),
            "processFixtureSha256": digest(fixture), "nativeModel": False, "windows": False,
            "passed": ["read-only browser", "shortcut focus", "pending is not an error",
                       "live textarea and selection", "duplicate blocked", "in-flight draft retained",
                       "expanded tool retained", "unrelated delta ignored", "thread draft isolation",
                       "authorization loss clears conversation",
                       "failed continuation retains unsent text and selection", "other draft never overwritten",
                       "interrupted continuation retains draft", "explicit recovery does not send",
                       "leading blank lines and multiline code survive rerender and recovery",
                       "exact command and scope, inspectable request", "approve and decline receipts",
                       "narrow decision reveal at feed boundary",
                       "failure recovery respects occupied New draft",
                       "explicit recovery preserves recipient without stale model, effort or send"],
        }
        (args.out / "cases.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
        browser.close()
        print("Chat control checks passed")


if __name__ == "__main__":
    main()
