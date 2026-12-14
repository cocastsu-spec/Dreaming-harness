"""Two real tabs, private Rust service + WASM, synthetic process fixture.

One readback is paused at its real response boundary. No synthetic HTTP replies,
live profiles or credentials. A stale, previously empty tab must catch up even
when the complete turn happens during that readback.
"""
import json
import tempfile
from pathlib import Path
from time import monotonic

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from p20_provider import install_fixture


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-hints-") as tmp, sync_playwright() as pw:
        root = Path(tmp)
        fixture = install_fixture(root)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        context = browser.new_context(viewport={"width": 1440, "height": 900})
        owner, watcher = context.new_page(), context.new_page()
        errors = []
        for page in [owner, watcher]:
            page.on("pageerror", lambda _: errors.append(True))
        with service(args, root, process_fixture=fixture) as (origin, code):
            connect(owner, origin, code)
            watcher.goto(origin, wait_until="domcontentloaded")
            expect(watcher.locator('#updates')).to_have_attribute("data-channel", "connected")
            # A third same-origin subscriber checks the literal wire contract.
            watcher.evaluate("""() => new Promise((resolve, reject) => {
              window.hints = [];
              const stream = new EventSource("/api/v1/events");
              stream.onerror = () => reject(Error("Feed unavailable"));
              stream.onmessage = e => {
                hints.push([e.data, e.lastEventId]);
                resolve();
              };
              window.testFeed = stream;
            })""")
            watcher.evaluate("""() => new Promise((resolve, reject) => {
                const deadline = performance.now() + 5000;
                function wait() {
                    if (performance.getEntriesByName("dreaming:chat-readback").length > 0) resolve();
                    else if (performance.now() >= deadline) reject(Error("No first readback"));
                    else requestAnimationFrame(wait);
                }
                wait();
            })""")
            cdp = context.new_cdp_session(watcher)
            paused = []
            cdp.on("Fetch.requestPaused", lambda e: paused.append(e["requestId"]))
            cdp.send("Fetch.enable", {"patterns": [
                {"urlPattern": origin.rstrip("/") + "/api/v1/chat", "requestStage": "Response"}
            ]})
            watcher.keyboard.press("Alt+c")
            deadline = monotonic() + 5
            while not paused:
                if monotonic() >= deadline:
                    raise AssertionError("No real readback paused")
                watcher.wait_for_timeout(10)
            draft = watcher.locator("#message")
            draft.fill("Keep this different draft β")
            owner.keyboard.press("Alt+c")
            owner.locator("#chat-model").fill("fixture")
            owner.locator("#message").fill("alpha")
            owner.keyboard.press("Control+Enter")
            expect(owner.locator("#chat-controls .status")).to_have_attribute("data-state", "completed")
            watcher.evaluate("""() => new Promise((resolve, reject) => {
                const deadline = performance.now() + 3000;
                function wait() {
                    if (window.hints.length >= 2) resolve();
                    else if (performance.now() >= deadline) reject(Error("Missing chat invalidation"));
                    else requestAnimationFrame(wait);
                }
                wait();
            })""")
            if len(paused) != 1:
                raise AssertionError("Concurrent invalidation reads escaped coalescing")
            # Disable interception. Chromium releases the real, stale response.
            cdp.send("Fetch.disable")
            target = watcher.locator('#chat-list button[title="alpha"]')
            expect(target.locator("i")).to_have_attribute("data-state", "completed")
            expect(draft).to_have_value("Keep this different draft β")
            expect(draft).to_be_focused()
            hints = watcher.evaluate("() => { testFeed.close(); return hints; }")
            if hints[0] != ["0", "0"] or any(row != ["chat", "0"] for row in hints[1:]):
                raise AssertionError("Only literal hints may follow the unchanged workspace revision")
            target.click()
            expect(watcher.locator("#chat-history .answer p").last).to_contain_text("alpha")
            # Start a second turn in the same thread. Revocation must still win
            # over subsequent invalidations and any in-flight readbacks.
            owner.locator("#message").fill("foreground")
            owner.keyboard.press("Control+Enter")
            expect(watcher.locator("#chat-controls .status")).to_have_attribute("data-state", "running")
            context.clear_cookies()
            expect(watcher.locator("#token")).to_be_visible()
            expect(watcher.locator("#chat-history")).to_have_count(0)
            expect(watcher.locator("#chat-list")).to_have_count(0)
            if errors:
                raise AssertionError("Unexpected page errors")
            report = {"candidate": args.revision, "profile": args.profile, "browser": browser.version,
                      "serverSha256": digest(args.server), "wasmSha256": digest(args.dist / "dreaming_web_bg.wasm"),
                      "fixtureSha256": digest(fixture), "nativeModel": False, "chatHints": len(hints) - 1,
                      "passed": ["idle tab raced completed turn", "coalesced delayed GET", "draft and focus",
                                 "literal hints, workspace cursor unchanged", "external continuation", "cookie revoked"]}
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n")
        browser.close()


if __name__ == "__main__":
    main()
