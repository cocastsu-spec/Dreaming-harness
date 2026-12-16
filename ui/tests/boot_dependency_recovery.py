"""Exercise the release shell during a controlled generated-module failure.

Run through browser.py options against a disposable project. No credentials,
private provider, automatic Retry or timing claim. Faults are only applied
to actual loopback assets inside dedicated Chromium contexts.
"""
import json
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


ALERT = "Could not start Dreaming. Reload to try again."


def exercise(browser, origin, code, case):
    ctx = browser.new_context(reduced_motion="reduce")
    page = ctx.new_page()
    nav, api, faults = [], [], []

    def request(req):
        path = urlsplit(req.url).path
        if req.is_navigation_request():
            nav.append(path)
        if path.startswith("/api/"):
            api.append((req.method, path))

    def fault(route):
        faults.append(urlsplit(route.request.url).path)
        if case == "transport":
            route.abort("failed")
        elif case == "http-status":
            route.fulfill(status=503, body=b"out of service", content_type="text/plain")
        else:
            route.fulfill(status=200, body=b"invalid isolated wasm", content_type="application/wasm")

    target = "**/dreaming_web_bg.wasm" if case == "wasm-invalid" else "**/dreaming_web.js"
    page.on("request", request)
    try:
        page.route(target, fault)
        page.goto(origin, wait_until="domcontentloaded")
        expect(page.get_by_role("alert")).to_have_text(ALERT)
        retry = page.get_by_role("button", name="Reload Dreaming", exact=True)
        expect(retry).to_be_visible()
        expect(page.locator("#objective, #token, #workspace")).to_have_count(0)
        expected_fault = "/dreaming_web_bg.wasm" if case == "wasm-invalid" else "/dreaming_web.js"
        assert faults and set(faults) == {expected_fault} and api == [] and nav == ["/"]
        page.unroute(target, fault)
        retry.evaluate("el => el.click()")
        # Synthetic dispatch cannot make an untrusted navigation.
        expect(page.get_by_role("alert")).to_have_text(ALERT)
        assert api == [] and nav == ["/"]
        with page.expect_response("**/api/v1/workspace") as denied:
            retry.press("Enter")
        assert denied.value.status == 401
        expect(page.locator("#token")).to_be_focused()
        expect(page.locator("#objective")).to_have_count(0)
        expect(retry).to_have_count(0)
        assert nav == ["/", "/"] and all(method == "GET" for method, _ in api)

        # Do not copy token/cookies into logs or any recorded surface.
        page.locator("#token").fill(code)
        page.get_by_role("button", name="Connect", exact=True).click()
        expect(page.locator("#objective")).to_be_editable()
        assert nav == ["/", "/"] and ("POST", "/api/v1/commands") not in api
        return {"case": case, "alert": True, "trustedReloadCount": 1,
                "unauthorizedBeforePair": denied.value.status, "editableAfterPair": True,
                "commands": 0}
    finally:
        ctx.close()


def main():
    args = options()
    report = {"candidate": args.revision,
              "build": {"server": digest(args.server), "wasm": digest(args.dist / "dreaming_web_bg.wasm"),
                        "boot": digest(args.dist / "boot.js")},
              "cases": []}
    with tempfile.TemporaryDirectory(prefix="boot-fault-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                    chromium_sandbox=True, env=isolated(root),
                                    args=["--disable-background-networking"])
        try:
            report["browser"] = browser.version
            for case in ("transport", "http-status", "wasm-invalid"):
                fixture = root / case
                fixture.mkdir()
                with service(args, fixture) as (origin, code):
                    report["cases"].append(exercise(browser, origin, code, case))
        finally:
            browser.close()
    assert len(report["cases"]) == 3
    (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n")
    print("PASS", len(report["cases"]), "release module and Wasm recovery paths")


if __name__ == "__main__":
    main()
