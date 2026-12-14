"""Film a real paired Rust/WASM browser session: one interrupted read, one lost send receipt.
No fabricated HTTP: drop only after a real host response. Never preserve pairing data.
"""
from base64 import b64decode
import json
from pathlib import Path
from time import monotonic
import tempfile
import platform

from playwright.sync_api import expect, sync_playwright

from browser import digest, isolated, options, service
from core_journey import record, require, visible
from p20_provider import install_fixture


def exercise(page, origin, case):
    endpoint = origin.rstrip("/") + "/api/v1/chat"
    provider = page.locator("#chat-provider")
    model = page.locator("#chat-model")
    status = page.locator("#chat-controls .status")
    answers = page.locator("#chat-history .answer p")
    message = page.locator("#message")
    rows = page.locator("#chat-list .row")
    context = page.context
    posts = []
    page.on("request", lambda req: posts.append(req.method)
            if req.url == endpoint + "/send" else None)
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()

    def fresh():
        page.keyboard.press("Alt+c")
        provider.select_option("codex")
        model.fill("fixture")

    def send(text, dwell):
        message.fill(text)
        page.wait_for_timeout(dwell)
        page.keyboard.press("Control+Enter")

    cdp = context.new_cdp_session(page)
    waiting = []
    cdp.on("Fetch.requestPaused", lambda r: waiting.append(r))

    def intercept(url):
        waiting.clear()
        cdp.send("Fetch.enable", {"patterns": [{"urlPattern": url, "requestStage": "Response"}]})

    def pause():
        deadline = monotonic() + 4
        while not waiting:
            require(monotonic() < deadline, "Expected a genuine response before interruption")
            page.wait_for_timeout(10)
        event = waiting.pop(0)
        require(event["responseStatusCode"] == 200, "Host did not accept the request")
        key = event["requestId"]
        body = cdp.send("Fetch.getResponseBody", {"requestId": key})
        doc = json.loads(b64decode(body["body"]) if body["base64Encoded"] else body["body"])
        return key, doc

    def drop(key):
        cdp.send("Fetch.failRequest", {"requestId": key, "errorReason": "Aborted"})

    fresh()
    send("foreground", 800)
    expect(answers.last).to_contain_text("[f02]")
    intercept(endpoint)
    key, original = pause()
    require(original["messagePrefix"]["reused"], "Expected an abbreviated read")
    page.wait_for_timeout(560)
    drop(key)
    _, retry = pause()
    require(not retry["messagePrefix"]["reused"], "Retry did not request full messages")
    cdp.send("Fetch.disable")
    expected = "".join(f"[f{i:02}]" for i in range(20))
    expect(status).to_have_attribute("data-state", "completed")
    page.wait_for_timeout(1250)
    visible(status)
    visible(answers.last)
    require(answers.all_inner_texts() == [expected] and posts == ["POST"], "Lost or repeated transcript")
    saved = context.request.get(endpoint).json()["threads"]
    require(len(saved) == 1 and [m["text"] for m in saved[0]["messages"]
        if m["role"] == "assistant"] == [expected], "Full host read and UI disagree")
    case("lost-chat-read", "Interrupt one compact response from an active conversation",
         "One full read restores the exact 20 markers in order; no repeated send",
         dropped="abbreviated GET", retry="full GET", sends=len(posts), orderedMarkers=20)

    fresh()
    send("background", 550)
    expect(answers.last).to_contain_text("[b01]")
    page.wait_for_timeout(240)
    fresh()
    intercept(endpoint + "/send")
    send("beta", 480)
    key, _ = pause()
    drop(key)
    cdp.send("Fetch.disable")
    warning = page.locator("#chat-error")
    expect(warning).to_contain_text("No confirmation")
    page.wait_for_timeout(1550)
    visible(warning)
    visible(message)
    expect(warning).to_contain_text("No confirmation")
    expect(message).to_have_value("beta")
    verify_rows = lambda: sorted(t["title"] for t in context.request.get(endpoint).json()["threads"])
    require(verify_rows() == ["background", "beta", "foreground"], "Host did not admit three turns")
    refresh = warning.get_by_role("button", name="Refresh chats")
    visible(refresh)
    refresh.click()
    expect(rows).to_have_count(3)
    expect(warning).to_be_empty()
    beta = rows.filter(has_text="beta")
    visible(beta)
    beta.click()
    expect(status).to_have_attribute("data-state", "completed")
    page.wait_for_timeout(1150)
    visible(status)
    visible(answers.last)
    expect(answers).to_have_count(1)
    require(answers.last.inner_text().endswith("beta") and posts == ["POST"] * 3
            and verify_rows() == ["background", "beta", "foreground"],
            "Duplicate or altered send after readback")
    case("lost-send-receipt", "Interrupt an accepted send receipt with background chat active; refresh chats",
         "Unconfirmed draft remains until refresh; one beta, no repeated send, exactly three conversations",
         dropped="admitted POST receipt", betaSends=1, totalSends=len(posts), admitted=3)
    cdp.detach()


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-loss-") as folder, sync_playwright() as pw:
        root = Path(folder)
        fixture = install_fixture(root)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        report = dict(candidate=args.revision, profile=args.profile, platform=platform.platform(),
                      mode="Paired Chromium, Rust + WASM + stdio fixture, real HTTP responses dropped. No model, no Windows.",
                      browser=browser.version, server=digest(args.server), fixture=digest(fixture),
                      assets={name: digest(args.dist / name) for name in
                              ["index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm"]},
                      cases=[], complete=False)
        try:
            with service(args, root, process_fixture=fixture) as (origin, token):
                record(args, browser, origin, token, root, report, exercise)
            report["complete"] = True
        finally:
            browser.close()
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n")
        print("Recovery cases", len(report["cases"]))


if __name__ == "__main__":
    main()
