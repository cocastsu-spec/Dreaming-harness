"""Lose a real send receipt while a different thread's 300ms timer is armed."""
import json
import tempfile
from pathlib import Path
from time import monotonic

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from core_p20 import send, verify
from p20_provider import install_fixture


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-post-") as tmp, sync_playwright() as pw:
        root = Path(tmp)
        fixture = install_fixture(root)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        context = browser.new_context(viewport={"width": 1440, "height": 900})
        page = context.new_page()
        errors, paused, posts = [], [], []
        page.on("pageerror", lambda _: errors.append(True))
        with service(args, root, process_fixture=fixture) as (origin, code):
            connect(page, origin, code)
            url = origin.rstrip("/") + "/api/v1/chat"
            page.keyboard.press("Alt+c")
            page.locator("#chat-model").fill("fixture")
            send(page, "background")
            expect(page.locator("#chat-history .answer p").last).to_contain_text("[b01]")
            page.keyboard.press("Alt+c")
            page.locator("#chat-model").fill("fixture")
            cdp = context.new_cdp_session(page)
            cdp.on("Fetch.requestPaused", lambda event: paused.append(event["requestId"]))
            cdp.send("Fetch.enable", {"patterns": [{"urlPattern": url + "/send", "requestStage": "Response"}]})
            page.on("request", lambda r: posts.append(True) if r.url == url + "/send" else None)
            send(page, "beta")
            deadline = monotonic() + 4
            while not paused:
                verify(monotonic() < deadline, "No send response")
                page.wait_for_timeout(10)
            cdp.send("Fetch.failRequest", {"requestId": paused[0], "errorReason": "Aborted"})
            cdp.send("Fetch.disable")
            error = page.locator("#chat-error")
            expect(error).to_contain_text("No confirmation")
            page.wait_for_timeout(675)
            expect(error).to_contain_text("No confirmation")
            expect(page.locator("#message")).to_have_value("beta")
            rows = context.request.get(url).json()["threads"]
            verify(sorted(t["title"] for t in rows) == ["background", "beta"], "Expected admitted turns")
            error.get_by_role("button", name="Refresh chats").click()
            expect(page.locator("#chat-list .row")).to_have_count(2)
            expect(error).to_be_empty()
            verify(len(posts) == 1 and not errors, "A command replayed or renderer failed")
            report = {"candidate": args.revision, "profile": args.profile, "browser": browser.version,
                      "serverSha256": digest(args.server), "wasmSha256": digest(args.dist / "dreaming_web_bg.wasm"),
                      "fixtureSha256": digest(fixture), "nativeModel": False, "sendRequests": len(posts),
                      "passed": ["pending activity preserved ambiguous send", "draft retained",
                                 "explicit read recovered without replay"]}
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n")
        browser.close()


if __name__ == "__main__":
    main()
