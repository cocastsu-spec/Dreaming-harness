"""Bounded lifetime of an existing observation, never permission to send.

Run with the same paired-owner arguments as cockpit_effort.py. Cockpit and
the CLI are synthetic. The expiry, store, HTTP, renderer and inputs are real.
"""
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path
import tempfile
import threading
import time

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from core_journey import record, require
from paired_relay import Router, provider


class Gate(Router):
    denied = False
    efforts = ["medium"]

    def do_GET(self):
        if Gate.denied:
            self.send_error(401)
            return
        super().do_GET()


DRAFT = "Giữ bản nháp mới β"
REFRESH = '[data-action="cockpit.refresh"]'
NEW = '[data-action="cockpit.chat"]'


def recipient(page, origin, case, panel, expiry, test):
    """Stress a real expiry in a change listener. No command leaves the browser."""
    page.keyboard.press("Alt+c")
    provider = page.locator("#chat-provider")
    message = page.locator("#message")
    expect(provider).to_have_value("codex")
    message.fill(DRAFT)
    captured = []

    def intercept(route):
        body = route.request.post_data_json
        captured.append((body.get("provider"), body.get("effort"), "routerInstanceId" in body))
        route.abort()

    page.route("**/api/v1/chat/send", intercept)
    if test == "mismatch":
        # Deliberately diverge the displayed choice from the committed one.
        provider.evaluate("el=>el.value='claude'")
        message.press("Control+Enter")
        expect(provider).to_have_value("")
        expect(page.locator("#chat-controls [role=alert]")).to_contain_text("Choose the provider again")
        expect(message).to_have_value(DRAFT)
        message.press("Control+Enter")
        expect(page.locator("[aria-label='Send message']")).to_be_disabled()
        require(not captured, "Ambiguous destination was submitted")
        provider.select_option("claude")
        expect(page.locator("[aria-label='Send message']")).to_be_enabled()
        require(not captured, "Reselecting submitted the draft")
        case("router-destination-mismatch", "Simulate a dropped change event before Ctrl+Enter",
             "An explicitly confirmed provider is required; no auto-send")
        return

    delayed = []

    def wait(route):
        response = route.fetch()
        time.sleep(max(0, expiry - time.time() + .8))
        delayed.append(time.time())
        route.fulfill(response=response)

    page.route("**/app.css", wait, times=1)
    control = page.locator("#chat-effort") if test == "effort" else provider
    # Hold an unmodified static response, not a clock or an authority API.
    control.evaluate("""el=>el.addEventListener('change',()=>{
        const r=new XMLHttpRequest();
        r.open('GET','/app.css',false);
        r.send();
    }, {capture:true,once:true})""")
    choice = {"actor": "claude", "effort": "high", "routed": "cockpit"}[test]
    control.select_option(choice)
    require(delayed and delayed[0] >= expiry, "Did not span real expiry")
    current = page.request.get(origin + "/api/v1/workspace").json()["router"]
    require(current["status"] == "authorization_required", "Grant still admitted")
    expect(panel.locator(NEW)).to_have_count(0)
    expect(message).to_have_value(DRAFT)
    expect(control).to_have_value(choice)
    if test == "routed":
        expect(page.locator("[aria-label='Send message']")).to_be_disabled()
        message.press("Control+Enter")
        page.wait_for_timeout(300)
        require(not captured, "A withdrawn selection fell back to direct")
        case("router-selection-crossing", "Select a route during its last eligible event",
             "The expired choice is marked unavailable; neither provider received a request")
        return
    message.press("Control+Enter")
    for _ in range(80):
        if captured:
            break
        page.wait_for_timeout(25)
    expected = ("codex", "high", False) if test == "effort" else ("claude", None, False)
    require(captured == [expected], "Outgoing recipient differs from the displayed choice")
    case("router-direct-" + test, "Complete a direct selection across an unrelated expiry",
         "The intercepted, unsent request matches the displayed direct choice",
         captured=captured)


def exercise(page, origin, case, expiry, test):
    writes = []

    def count(request):
        if request.method == "POST":
            writes.append(request.url.rsplit("/", 1)[-1])

    page.on("request", count)
    page.goto(origin, wait_until="domcontentloaded")
    page.locator("#nav-cockpit").click()
    panel = page.locator("#detail-content")
    with page.expect_response("**/cockpit/refresh") as response:
        panel.locator(REFRESH).click()
    view = response.value.json()
    require(view.get("execution") == "native_codex" and view.get("status") == "available",
            "Test grant was not admitted")
    if test in ("actor", "effort", "routed", "mismatch"):
        return recipient(page, origin, case, panel, expiry, test)
    panel.locator(NEW).click()
    page.locator("#chat-model").select_option(Router.model)
    page.locator("#chat-effort").select_option("medium")
    message = page.locator("#message")
    message.fill(DRAFT)
    message.evaluate("e=>e.setSelectionRange(3,9,'backward')")
    send = page.locator("[aria-label='Send message']")
    expect(send).to_be_enabled()
    expect(panel).to_contain_text(Router.model)
    expect(panel).to_contain_text("58.33%")
    require(writes == ["refresh"], "Unexpected admission side effects")

    def unavailable():
        expect(send).to_be_disabled(timeout=1500)
        expect(panel.locator(NEW)).to_have_count(0)
        expect(panel).not_to_contain_text(Router.model)
        expect(panel).not_to_contain_text("58.33%")
        expect(page.locator("#chat-model")).to_be_disabled()
        expect(page.locator("#chat-effort")).to_be_disabled()
        expect(page.locator("#chat-provider")).to_have_value("cockpit")
        expect(message).to_have_value(DRAFT)

    if test == "detached":
        page.wait_for_timeout(5300)
        held = []

        def pause_denial(route):
            response = route.fetch()
            require(response.json()["status"] == "authorization_required", "Not a real denial")
            held.append((route, response))

        Gate.denied = True
        page.route("**/api/v1/cockpit/refresh", pause_denial, times=1)
        panel.locator(REFRESH).click()
        for _ in range(100):
            if held:
                break
            page.wait_for_timeout(25)
        require(len(held) == 1, "Denied refresh was not held")
        page.locator(".tabs [data-action=profiles]").click()
        expect(panel.locator(REFRESH)).to_have_count(0)
        expect(send).to_be_enabled()
        route, response = held[0]
        with page.expect_response("**/api/v1/cockpit/refresh"):
            route.fulfill(response=response)
        expect(send).to_be_disabled(timeout=1500)
        page.locator("#nav-cockpit").click()
        unavailable()
        case("router-panel-denial", "Receive a real denial while reviewing Profiles",
             "Closing a panel cannot keep withdrawn data in the composer or inspector", writes=list(writes))
    elif test == "denial":
        # Hold an actual earlier, authorized GET. A genuine subsequent 401
        # upstream must win even though the workspace revision is unchanged.
        page.wait_for_timeout(5300)
        held = []

        def pause(route):
            response = route.fetch()
            require(response.json()["router"]["execution"] == "native_codex", "Expected previous grant")
            held.append((route, response))

        page.route("**/api/v1/workspace", pause, times=1)
        page.get_by_role("button", name="Refresh workspace", exact=True).click()
        for _ in range(100):
            if held:
                break
            page.wait_for_timeout(25)
        require(len(held) == 1, "Previous workspace read not held")
        Gate.denied = True
        with page.expect_response("**/cockpit/refresh") as denied:
            panel.locator(REFRESH).click()
        require(denied.value.json()["status"] == "authorization_required", "Not a real denial")
        unavailable()
        case("router-explicit-denial", "Withdraw authorization while a prior read is delayed",
             "The newer denial clears catalog, quota and Send immediately", writes=list(writes))
        route, response = held[0]
        with page.expect_response("**/api/v1/workspace"):
            route.fulfill(response=response)
        page.wait_for_timeout(400)
        unavailable()
        case("router-delayed-read", "Release the prior authenticated response unchanged",
             "The older catalog cannot revive the denied route or expose quota", writes=list(writes))
    else:
        if test == "profile":
            page.locator(".tabs [data-action=profiles]").click()
            page.locator('[data-action="profile.create"]').click()
            expect(page.locator("#model option").filter(has_text=Router.model)).to_have_count(1)
            page.locator("#profile-prompt").fill("Không thay nội dung.")
            page.locator("#profile-catalog-toggle").click()
            page.locator("#profile-model-search").fill("medium")
            expect(page.locator(".profile-model-choice")).to_contain_text(Router.model)
        page.wait_for_timeout(max(0, (expiry - time.time()) * 1000 + 1050))
        # Out-of-band observation, not a renderer refresh.
        current = page.request.get(origin + "/api/v1/workspace").json()["router"]
        require(current["status"] == "authorization_required" and "catalog" not in current,
                "Test host still authorizes")
        if test == "profile":
            expect(page.locator("#model option").filter(has_text=Router.model)).to_have_count(0)
            expect(page.locator("#profile-catalog")).to_have_count(0)
            expect(page.locator("#profile-prompt")).to_have_value("Không thay nội dung.")
            page.keyboard.press("Escape")
            page.locator("#nav-cockpit").click()
        unavailable()
        if test == "expiry":
            require(message.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]")
                    == [3, 9, "backward"], "Lost caret")
        case("router-expiry-" + test, "Leave a routed draft open across grant expiry",
             "Catalog, quota and new routed actions retire without erasing drafts", writes=list(writes))

    message.press("Control+Enter")
    page.wait_for_timeout(350)
    require(not any(action not in ("refresh", "profile-options") for action in writes),
            "Unexpected command after expiry")
    expect(page.locator("#chat-list .row")).to_have_count(0)


def main():
    args = options()
    test = os.getenv("DREAMING_EXPIRY_CASE", "expiry")
    require(test in ("expiry", "denial", "profile", "detached", "actor", "effort", "routed", "mismatch"),
            "Unknown expiration case")
    fixture = provider("cockpit")
    report = dict(candidate=args.revision, server=digest(args.server), profile=args.profile,
                  wasm=digest(args.dist / "dreaming_web_bg.wasm"), fixture=digest(fixture),
                  driver=digest(Path(__file__)), scope="paired Chromium, synthetic router and CLI",
                  cases=[], complete=False)
    with tempfile.TemporaryDirectory(prefix="dreaming-expiry-") as d, sync_playwright() as pw:
        root = Path(d)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        report["browser"] = browser.version
        with service(args, root) as (origin, token):
            page = browser.new_page()
            connect(page, origin, token)
            project = page.request.get(origin + "/api/v1/workspace").json()["projectId"]
            page.close()
        upstream = ThreadingHTTPServer(("127.0.0.1", 0), Gate)
        threading.Thread(target=upstream.serve_forever, daemon=True).start()
        grant = dict(projectId=project, origin="http://127.0.0.1:" + str(upstream.server_port),
                     serviceId="test-service", credentialRef="DREAMING_COCKPIT_KEY_TEST",
                     expiresAt=int(time.time()) + (90 if test in ("denial", "detached", "mismatch") else 7), ttlSeconds=60, codex=True)
        try:
            with service(args, root, process_fixture=fixture, cockpit=grant) as (origin, token):
                record(args, browser, origin, token, root, report,
                       lambda p, url, case: exercise(p, url, case, grant["expiresAt"], test))
            report["complete"] = True
        finally:
            upstream.shutdown()
            upstream.server_close()
            browser.close()
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
