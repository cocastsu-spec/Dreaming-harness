"""Real paired server and renderer; isolated CLI + router only, no user account."""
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

    def do_GET(self):
        if Gate.denied:
            self.send_error(401)
            return
        super().do_GET()


DRAFT = "\n  Giữ bản nháp β\n  fn next() {}"
OTHER = "Different draft for Claude"
SEED = "Check the original scope"


def check(page, origin, case, directory, test):
    writes = []
    page.on("request", lambda request: writes.append(request.url.rsplit("/", 1)[-1])
            if request.method == "POST" else None)
    page.goto(origin, wait_until="domcontentloaded")
    page.locator("#nav-cockpit").click()
    panel = page.locator("#detail-content")

    def refresh():
        with page.expect_response("**/cockpit/refresh") as incoming:
            panel.locator('[data-action="cockpit.refresh"]').click()
        return incoming.value.json()

    original = refresh()
    require(original["execution"] == "native_codex", "No initial route")
    panel.locator('[data-action="cockpit.chat"]').click()
    provider_field = page.locator("#chat-provider")
    model = page.locator("#chat-model")
    effort = page.locator("#chat-effort")
    message = page.locator("#message")
    send = page.get_by_role("button", name="Send message", exact=True)
    copy = page.locator("#copy-draft")
    model.select_option(Router.model)
    effort.select_option("high")
    message.fill(SEED)
    message.press("Control+Enter")
    started = directory / "Dreaming demo β" / "turn-started"
    for _ in range(160):
        if started.exists():
            break
        page.wait_for_timeout(40)
    require(started.exists(), "First synthetic thread did not start")
    started.with_name("finish-turn").touch()
    expect(page.locator(".chat-state .status")).to_have_text("completed")
    expect(page.locator(".chat-state")).to_contain_text(Router.model)
    expect(send).to_be_enabled()
    expect(copy).to_have_count(0)
    message.fill(DRAFT)
    message.evaluate("e=>e.setSelectionRange(2,9,'backward')")
    source = page.locator("#chat-list .row").first
    if test == "ambiguous":
        page.keyboard.press("Alt+c")
        provider_field.select_option("codex")
        message.fill("Hold recipient")
        # Simulate a dropped change event. The visible provider no longer
        # matches the draft, so the renderer must refuse to propose a turn.
        provider_field.evaluate("el=>el.value='claude'")
        message.press("Control+Enter")
        expect(provider_field).to_have_value("")
        expect(page.locator("small.warning[role=alert]")).to_contain_text("Choose the provider again")
        expect(send).to_be_disabled()
        message.fill("")
        source.click()
        expect(message).to_have_value(DRAFT)
    if test == "occupied":
        page.keyboard.press("Alt+c")
        provider_field.select_option("claude")
        model.fill("manual")
        effort.select_option("low")
        message.fill(OTHER)
        source.click()
        expect(message).to_have_value(DRAFT)

    if test == "effort":
        Gate.efforts = ["medium"]
    else:
        Gate.model = "replacement"
    page.wait_for_timeout(5300)
    current = refresh()
    require(current.get("instanceId") == original["instanceId"] and
            current.get("execution") == "native_codex", "Expected the same eligible router")
    expect(send).to_be_disabled()
    expect(message).to_have_value(DRAFT)
    expect(model).to_have_count(0)
    message.press("Control+Enter")
    page.wait_for_timeout(180)
    require(writes == ["refresh", "send", "refresh"], "Pinned turn reused an unavailable setting")
    if test == "ambiguous":
        expect(copy).to_be_disabled()
        expect(page.locator("#draft-recipient")).to_contain_text("Choose a provider in New chat")
        page.keyboard.press("Alt+c")
        expect(message).to_have_value("")
        expect(provider_field).to_have_value("")
        provider_field.select_option("codex")
        source.click()
        expect(message).to_have_value(DRAFT)
        expect(copy).to_be_enabled()
        require(writes == ["refresh", "send", "refresh"], "Copy resolved a dropped destination")
        case("withdrawn-ambiguous", "Revisit a follow-up after clearing an unresolved New recipient",
             "Copy blocked until the user explicitly confirms a provider; no automatic requests")
        return
    if test == "occupied":
        expect(copy).to_be_disabled()
        expect(page.locator("#draft-recipient")).to_contain_text("already has a draft")
        page.keyboard.press("Alt+c")
        expect(message).to_have_value(OTHER)
        expect(provider_field).to_have_value("claude")
        expect(model).to_have_value("manual")
        expect(effort).to_have_value("low")
        source.click()
        expect(message).to_have_value(DRAFT)
        require(writes == ["refresh", "send", "refresh"], "Existing draft was sent")
        case("withdrawn-occupied", "Try copying while New chat has a separate Claude draft",
             "Copy unavailable; both drafts and the other draft's destination survive")
        return

    expect(copy).to_be_enabled()
    if test == "revoked":
        Gate.denied = True
        page.wait_for_timeout(5300)
        denied = refresh()
        require(denied["status"] == "authorization_required", "Expected an upstream denial")
        expect(copy).to_have_count(0)
        expect(send).to_be_disabled()
        message.press("Control+Enter")
        page.wait_for_timeout(300)
        expect(message).to_have_value(DRAFT)
        require(writes == ["refresh", "send", "refresh", "refresh"], "Stale route action")
        case("withdrawn-revoked", "Revoke the same route before copying a follow-up",
             "No new destination offered, no implicit command; the follow-up stays readable")
        return

    if test == "effort":
        page.set_viewport_size({"width": 340, "height": 650})
        page.get_by_role("button", name="Close details", exact=True).click()
        expect(page.get_by_role("button", name="Toggle details", exact=True)).to_have_attribute("aria-expanded", "false")
        require(page.evaluate("document.documentElement.scrollWidth <= innerWidth"), "Page too wide")
    copy.focus()
    expect(copy).to_be_in_viewport(ratio=.95)
    expect(copy).to_be_focused()
    copy.press("Enter")
    expect(model).to_be_focused()
    expect(model).to_have_value("")
    expect(effort).to_have_value("")
    expect(provider_field).to_have_value("cockpit")
    expect(send).to_be_disabled()
    expect(message).to_have_value(DRAFT)
    require(message.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]")
            == [2, 9, "backward"], "Lost code selection")
    expect(page.locator("#chat-history .objective")).to_have_count(0)
    message.press("Control+Enter")
    page.wait_for_timeout(250)
    require(writes == ["refresh", "send", "refresh"], "Unselected draft submitted")
    if test == "effort":
        case("withdrawn-effort", "Remove only the pinned effort and copy the unsent text at 340px",
             "Same Cockpit with blank model and effort, preserved selection; no history, no submission")
        return

    model.select_option(Gate.model)
    expect(send).to_be_enabled()
    source.click()
    expect(message).to_have_value(DRAFT)
    expect(page.locator(".chat-state")).to_contain_text(Router.model)
    expect(page.locator(".chat-state")).to_contain_text("high")
    expect(send).to_be_disabled()
    expect(copy).to_be_disabled()
    page.keyboard.press("Alt+c")
    expect(message).to_have_value(DRAFT)
    expect(model).to_have_value(Gate.model)
    expect(effort).to_have_value("")
    expect(send).to_be_enabled()
    require(writes == ["refresh", "send", "refresh"], "Drafting launched a turn")
    case("withdrawn-followup", "Copy a follow-up, choose a currently listed model, revisit both drafts",
         "The original pin stays immutable and the replacement draft is independent")

    # Inspect only the synthetic proposal. No second execution or inference.
    proposals = []

    def capture(route):
        body = route.request.post_data_json
        proposals.append(body)
        route.abort()

    page.route("**/api/v1/chat/send", capture)
    send.click()
    for _ in range(80):
        if proposals:
            break
        page.wait_for_timeout(25)
    require(len(proposals) == 1, "Expected one explicit proposal")
    proposal = proposals[0]
    require(set(proposal) == {"projectId", "requestId", "provider", "routerInstanceId", "model", "prompt"},
            "Fresh request contains inherited settings or permissions")
    require(proposal["routerInstanceId"] == original["instanceId"] and proposal["provider"] == "codex"
            and proposal["model"] == Gate.model and proposal["prompt"] == DRAFT, "Wrong recipient or content")
    page.wait_for_timeout(450)
    require(writes == ["refresh", "send", "refresh", "send"] and len(proposals) == 1, "Implicit replay")
    case("withdrawn-wire", "Click Send after choosing a model and intercept before delivery",
         "One new request on the same instance, only draft text and current model; no resume, effort or grants",
         submittedKeys=sorted(proposal.keys()))


def main():
    args = options()
    test = os.getenv("DREAMING_FOLLOWUP_CASE", "model")
    require(test in ("model", "effort", "occupied", "revoked", "ambiguous"), "Unknown withdrawal case")
    fixture = provider("cockpit")
    report = dict(candidate=args.revision, profile=args.profile, fixture=digest(fixture),
                  server=digest(args.server), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                  driver=digest(Path(__file__)), scope="paired Chromium, synthetic router and CLI",
                  cases=[], complete=False)
    with tempfile.TemporaryDirectory(prefix="dreaming-withdrawn-") as d, sync_playwright() as pw:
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
                     expiresAt=int(time.time()) + 180, ttlSeconds=60, codex=True)
        try:
            with service(args, root, process_fixture=fixture, cockpit=grant) as (origin, token):
                record(args, browser, origin, token, root, report,
                       lambda p, url, case: check(p, url, case, root, test))
            report["complete"] = True
        finally:
            upstream.shutdown()
            upstream.server_close()
            browser.close()
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
