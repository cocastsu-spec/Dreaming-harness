"""Renderer boundary, not a Windows/WebView2 test.

Serve the built WASM via intercepted origins; never synthesize an authorized
workspace. A native-shaped origin changes recovery UI, not authorization.
The unmodified loopback service is exercised separately in this same run.
"""
import json
from pathlib import Path
import tempfile
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


NATIVE = "https://dreaming.localhost"
WORKSPACE = "/api/v1/workspace"


def observe_listener(page):
    # The paired browser has a long-lived SSE connection and cannot be
    # considered network-idle. Inspect registration before app startup.
    page.add_init_script("""(() => {
      window.desktopListeners = 0;
      const on = window.addEventListener;
      window.addEventListener = function(...args) {
        if (args[0] === "dreaming:chat-changed") window.desktopListeners++;
        return on.apply(this, args);
      };
    })()""")


def ignored_hint(page):
    # A desktop event cannot read chat before a workspace is admitted.
    # Hold two frames to observe async fetches.
    calls = []

    def request(req):
        if urlsplit(req.url).path == "/api/v1/chat":
            calls.append(req.method)

    page.on("request", request)
    try:
        page.evaluate("""() => new Promise(resolve => {
          window.dispatchEvent(new Event("dreaming:chat-changed"));
          requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
        })""")
        if calls:
            raise AssertionError("A desktop hint must not wake this surface")
    finally:
        page.remove_listener("request", request)


def denied_origin(browser, dist, origin):
    page = browser.new_page()
    observe_listener(page)
    page.set_default_timeout(4000)
    requests, errors = [], []
    page.on("pageerror", lambda e: errors.append(e.name))
    page.add_init_script("""(() => {
      window.sawPair = false;
      new MutationObserver(records => {
        for (const record of records) for (const el of record.addedNodes) {
          if (el.nodeType === 1 && (el.matches('#token') || el.querySelector('#token')))
            window.sawPair = true;
        }
      }).observe(document, {childList: true, subtree: true});
    })()""")

    def intercept(route):
        req = route.request
        path = urlsplit(req.url).path
        if req.url != origin + path:
            errors.append("unexpected destination")
            return route.abort()
        if path == WORKSPACE:
            requests.append((req.method, req.headers.get("x-dreaming-view")))
            status = [401, 403, 503][min(len(requests), 3) - 1]
            return route.fulfill(status=status, json={"error": "unavailable"})
        if path in ("/", "/app.css", "/boot.js", "/dreaming_web.js", "/dreaming_web_bg.wasm"):
            return route.fulfill(path=dist / (path.lstrip("/") or "index.html"))
        if path == "/brand.png":
            return route.fulfill(status=204)
        errors.append("unexpected resource or API")
        route.abort()

    page.route("**/*", intercept)
    try:
        page.goto(origin, wait_until="domcontentloaded")
        if origin == NATIVE:
            # Neither denial retries automatically. A persistent 503 permits
            # two delayed read-only probes, then returns to explicit recovery.
            for index in (1, 2, 5):
                if index > 1:
                    # Wait for a completed readback, not merely an outbound request.
                    page.evaluate("window.prev = performance.getEntriesByName('dreaming:readback-dom')[0]")
                    page.get_by_role("button", name="Try again").click()
                    page.wait_for_function("performance.getEntriesByName('dreaming:readback-dom')[0] !== window.prev")
                expect(page.locator(".connection [role=alert]")).to_contain_text("local workspace")
                expect(page.locator("#token, #workspace")).to_have_count(0)
                assert not page.evaluate("window.sawPair")
                assert "pairing" not in page.locator("body").inner_text().lower()
                assert requests == [("GET", "workspace")] * index
        else:
            expect(page.locator("#token")).to_be_visible()
            assert requests == [("GET", None)]
        assert page.evaluate("window.desktopListeners") == int(origin == NATIVE)
        ignored_hint(page)
        assert not errors, errors
    finally:
        page.close()


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-desktop-") as tmp, sync_playwright() as pw:
        root = Path(tmp)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                     chromium_sandbox=True, env=isolated(root),
                                     args=["--disable-background-networking"])
        try:
            for origin in (NATIVE, NATIVE + ":8443", "http://dreaming.localhost", "https://other.localhost"):
                denied_origin(browser, args.dist, origin)
            with service(args, root) as (origin, code):
                anonymous = browser.new_context()
                reader = anonymous.request
                url = origin + WORKSPACE
                headers = {"x-dreaming-view": "workspace"}
                assert reader.get(url, headers=headers).status == 401
                page = browser.new_page()
                observe_listener(page)
                sent = []
                page.on("request", lambda r: sent.append("x-dreaming-view" in r.headers))
                connect(page, origin, code)
                expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
                assert sent and not any(sent)
                assert page.evaluate("window.desktopListeners") == 0
                # A paired browser can read its own workspace, but the
                # desktop origin is not an alias or an exception to its guard.
                paired = page.context.request
                assert paired.get(url).status == 200
                assert paired.get(url, headers={**headers, "Origin": NATIVE}).status == 403
                assert paired.get(url).status == 200
                assert reader.get(url, headers=headers).status == 401
            result = dict(candidate=args.revision, browser=browser.version,
                          server=digest(args.server), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                          scope="Chromium renderer only; not WebView2",
                          intercepted=["401/403: no retry; 503: exactly two GET retries, no pairing", "3 alternate origins require pairing"],
                          real=["loopback manual pairing + events", "header alone never grants loopback access",
                                "desktop origin rejected even with an authorized loopback session"])
            (args.out / "cases.json").write_text(json.dumps(result, indent=2) + "\n")
            print("PASS", result)
        finally:
            browser.close()


if __name__ == "__main__":
    main()
