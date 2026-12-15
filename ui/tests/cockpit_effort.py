"""One paired owner, a changing router catalog, and the Rust CLI protocol fixture.

Use the release assets, DREAMING_COCKPIT_FIXTURE and core_journey.py options.
No paid calls, remote router, real accounts or desktop grants.
"""
from datetime import datetime, timezone
from http.server import ThreadingHTTPServer
import json
from pathlib import Path
import tempfile
import threading
import time

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from core_journey import record, require
from paired_relay import Router, provider


class ChangingRouter(Router):
    efforts = ["medium"]


def stamp(seconds):
    return datetime.fromtimestamp(seconds, tz=timezone.utc).strftime("%Y-%m-%d %H:%M:%S UTC")


def exercise(page, origin, case, project):
    sends = []

    def sent(request):
        if request.url.endswith("/chat/send"):
            sends.append(request.post_data_json)

    page.on("request", sent)
    page.goto(origin, wait_until="domcontentloaded")
    page.locator("#nav-cockpit").click()
    refresh = page.locator('[data-action="cockpit.refresh"]')
    panel = page.locator("#detail-content")
    with page.expect_response("**/cockpit/refresh", timeout=25000) as first:
        refresh.click()
    router = first.value.json()
    expect(page.locator("#router-result")).to_have_text("Refreshed")
    expect(panel).to_contain_text("Next refresh · " + stamp(router["refreshAt"]))
    for section, key, divisor in [("quota", "updatedAt", 1), ("usage", "updatedAtMs", 1000)]:
        block = panel.locator(".router-section").nth(1 if section == "quota" else 2)
        expect(block).to_contain_text("Updated · " + stamp(router[section]["data"][key] / divisor))
        expect(block).to_contain_text("Observed · " + stamp(router[section]["observedAt"]))
    case("router-time", "Read a fresh quota (seconds) and usage report (milliseconds)",
         "Each displayed UTC date matches the corresponding upstream unit and observation")

    page.locator('[data-action="cockpit.chat"]').click()
    model = page.locator("#chat-model")
    effort = page.locator("#chat-effort")
    field = page.locator("#message")
    send = page.locator("[aria-label='Send message']")
    model.select_option(Router.model)
    effort.select_option("medium")
    draft = "Keep my β draft"
    field.fill(draft)
    expect(send).to_be_enabled()
    expect(effort).to_have_value("medium")
    ChangingRouter.efforts = ["high"]
    # The real router coalesces refreshes within five seconds.
    page.wait_for_timeout(5250)
    with page.expect_response("**/cockpit/refresh", timeout=25000) as second:
        refresh.click()
    require(second.value.json()["instanceId"] == router["instanceId"], "Test route changed")
    expect(effort.locator("option[value=high]")).to_have_count(1)
    expect(field).to_have_value(draft)
    expect(model).to_have_value(Router.model)
    expect(send).to_be_disabled()
    expect(effort).to_have_value("medium")
    expect(effort.locator("option:checked")).to_be_disabled()
    expect(effort.locator("option:checked")).to_have_text("medium · Unavailable")
    expect(page.locator("#effort-withdrawn")).to_contain_text("Default effort")
    field.press("Control+Enter")
    page.wait_for_timeout(650)
    require(not sends, "Removed effort still sent")
    case("router-withdrawn", "Withdraw only the chosen effort on the only available model",
         "The withdrawn selection stays visible, Ctrl+Enter is inert and the draft remains")

    # select_option dispatches a change even when the option hasn't changed.
    # Use a real key to exercise the native select's unchanged-value edge.
    effort.press("Home")
    expect(effort).to_have_value("")
    expect(page.locator("#effort-withdrawn")).to_have_count(0)
    expect(send).to_be_enabled()
    expect(field).to_have_value(draft)
    expect(page.locator("#chat-provider")).to_have_value("cockpit")
    page.wait_for_timeout(450)
    require(not sends, "Changing effort submitted the draft")
    case("router-explicit-default", "Press Home on the withdrawn effort",
         "Explicit Default re-enables Send on the same model and router without submitting")

    effort.press("End")
    expect(effort).to_have_value("high")
    field.press("Control+Enter")
    marker = project / "turn-started"
    for _ in range(150):
        if marker.is_file():
            break
        page.wait_for_timeout(50)
    require(marker.is_file(), "Controlled route did not acknowledge high")
    (project / "finish-turn").touch()
    expect(page.locator(".chat-state .status")).to_have_text("completed", timeout=10000)
    request, = sends
    require(request["model"] == Router.model and request["effort"] == "high"
            and request["routerInstanceId"] == router["instanceId"]
            and request["prompt"] == draft, "Silent route or draft change")
    pin = page.request.get(origin + "/api/v1/chat").json()["threads"][0]["cockpitPin"]
    details = page.locator("#chat-controls details.identities")
    details.locator("summary").click()
    expect(details).to_contain_text("Pinned · " + stamp(pin["observedAt"]))
    page.wait_for_timeout(600)
    case("router-reselected", "Choose high and explicitly send once",
         "Preserved route, pinned UTC time and exact selected effort reach the controlled CLI",
         effort="high", submissions=len(sends))


def main():
    args = options()
    fixture = provider("cockpit")
    report = dict(candidate=args.revision, server=digest(args.server), profile=args.profile,
                  wasm=digest(args.dist / "dreaming_web_bg.wasm"), fixture=digest(fixture),
                  driver=digest(Path(__file__)), scope="paired Chromium, synthetic router and CLI",
                  cases=[], complete=False)
    with tempfile.TemporaryDirectory(prefix="dreaming-effort-") as d, sync_playwright() as pw:
        root = Path(d)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        report["browser"] = browser.version
        with service(args, root) as (origin, token):
            page = browser.new_page()
            connect(page, origin, token)
            project = page.request.get(origin + "/api/v1/workspace").json()["projectId"]
            page.close()
        upstream = ThreadingHTTPServer(("127.0.0.1", 0), ChangingRouter)
        threading.Thread(target=upstream.serve_forever, daemon=True).start()
        grant = dict(projectId=project, origin="http://127.0.0.1:" + str(upstream.server_port),
                     serviceId="test-service", credentialRef="DREAMING_COCKPIT_KEY_TEST",
                     expiresAt=int(time.time()) + 180, ttlSeconds=60, codex=True)
        try:
            with service(args, root, process_fixture=fixture, cockpit=grant) as (origin, token):
                record(args, browser, origin, token, root, report,
                       lambda p, url, case: exercise(p, url, case, root / "Dreaming demo β"))
            report["complete"] = True
        finally:
            upstream.shutdown()
            upstream.server_close()
            browser.close()
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
