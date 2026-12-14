"""Record a real paired browser against a real Rust host + controlled stdio.

Keep the raw capture and case index private. Pairing occurs on an entirely
separate, unrecorded page. No authorized model, Windows or paint claims.
"""
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import tempfile
import time

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def visible(locator):
    expect(locator).to_be_visible()
    expect(locator).to_be_in_viewport()


def journey(page, origin, case):
    status = page.locator(".chat-state .status")
    message = page.locator("#message")
    answers = page.locator(".answer p")
    rows = page.locator("#chat-list .row")

    def send(text):
        message.fill(text)
        page.wait_for_timeout(550)  # reading time, not a performance measurement
        page.keyboard.press("Control+Enter")

    def fresh(provider):
        page.keyboard.press("Alt+c")
        expect(message).to_have_value("")
        page.locator("#chat-provider").select_option(provider)
        page.locator("#chat-model").fill("fixture")

    def transcript():
        response = page.context.request.get(origin + "/api/v1/chat")
        require(response.status == 200, "Expected authenticated transcript")
        return response.json()["threads"]

    def observe(name, action, oracle, state, count):
        page.wait_for_timeout(950)
        # Holding the end state and checking the actual viewport prevents a
        # hidden answer or a transient state from qualifying via DOM text.
        if state is not None:
            visible(status)
            expect(status).to_have_text(state)
        else:
            visible(page.locator("#token"))
            expect(page.locator("#chat-history, #chat-list")).to_have_count(0)
        expect(page.locator(".approval")).to_have_count(0)
        expect(answers).to_have_count(count)
        if count:
            expect(answers).to_have_text(["OK 字"] * count)
            for n in range(count):
                visible(answers.nth(n))
        if state == "failed":
            warning = page.locator("#chat-history .warning").last
            expect(warning).to_contain_text("disconnect")
            visible(warning)
        if state == "completed":
            visible(message)
        case(name, action, oracle)

    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    fresh("codex")
    page.locator("#chat-effort").select_option("low")
    send("allow")
    expect(page.locator(".approval")).to_be_visible()
    expect(answers).to_have_count(0)
    page.wait_for_timeout(900)
    visible(page.locator(".approval"))
    visible(page.locator('[data-action="chat.allow"]'))
    expect(answers).to_have_count(0)
    page.locator('[data-action="chat.allow"]').click()
    expect(status).to_have_text("completed")
    expect(answers).to_have_text("OK 字")
    observe("chat-approve", "Send directly and approve one pending command",
         "No early answer; approved fixture received accept, then only the matching turn rendered", "completed", 1)

    send("deny")
    expect(page.locator(".approval")).to_be_visible()
    page.wait_for_timeout(900)
    visible(page.locator(".approval"))
    visible(page.locator('[data-action="chat.decline"]'))
    expect(answers).to_have_text(["OK 字"])
    page.locator('[data-action="chat.decline"]').click()
    expect(answers).to_have_count(2)
    expect(status).to_have_text("completed")
    expect(page.locator(".approval")).to_have_count(0)
    observe("chat-decline", "Continue, decline the second command",
         "Fixture received decline, no stale approval; still two distinct answers", "completed", 2)

    message.fill("Private thread draft β")
    page.wait_for_timeout(550)
    fresh("claude")
    send("initial")
    expect(status).to_have_text("completed")
    send("continue")
    expect(answers).to_have_count(2)
    expect(status).to_have_text("completed")
    require([t["provider"] for t in transcript()] == ["claude", "codex"], "Crossed threads")
    observe("chat-continue", "Switch providers and continue the Claude fixture",
         "No Codex draft carried over; two answers, one Claude thread beside Codex", "completed", 2)

    rows.filter(has_text="allow").click()
    expect(message).to_have_value("Private thread draft β")
    page.wait_for_timeout(700)
    send("interrupt")
    stop = page.locator('[data-action="chat.interrupt"]')
    expect(stop).to_be_enabled()
    page.wait_for_timeout(650)
    visible(stop)
    stop.click()
    expect(status).to_have_text("interrupted")
    expect(message).to_have_count(0)
    require(transcript()[0]["status"] == "interrupted", "Stop not persisted")
    observe("chat-interrupt", "Return to saved draft; stop an active Codex turn",
         "Correct draft; stop acknowledged in UI and host, composer unavailable", "interrupted", 2)

    fresh("codex")
    send("disconnect")
    expect(status).to_have_text("failed")
    expect(answers).to_have_count(0)
    expect(message).to_have_count(0)
    observe("chat-loss", "Disconnect the stdio fixture during send",
         "Failure surfaced, no fabricated answer, no continuation", "failed", 0)

    page.reload()
    expect(rows).to_have_count(3)
    rows.filter(has_text="initial").click()
    expect(answers).to_have_count(2)
    require([t["status"] for t in transcript()] == ["failed", "interrupted", "completed"],
            "Delivery was retried or lost")
    observe("chat-reopen", "Reload and revisit an unaffected thread",
         "Three separate states persisted, two original Claude answers, no replay", "completed", 2)

    page.context.clear_cookies()
    page.locator('header [data-action="refresh"]').click()
    expect(page.locator("#token")).to_be_visible()
    expect(page.locator("#chat-history")).to_have_count(0)
    require(page.context.request.get(origin + "/api/v1/chat").status == 401, "Anonymous chat read")
    observe("chat-revoked", "Revoke pairing in the browser, then refresh",
         "Private chat disappeared and unpaired read returned HTTP 401", None, 0)


def record(args, browser, origin, token, root, report, run):
    auth = browser.new_page()
    connect(auth, origin, token)
    # Pass only the scoped cookie in memory; never serialize storage state.
    size = {"width": 1370, "height": 900}
    context = browser.new_context(viewport=size, record_video_dir=root, record_video_size=size,
                                  color_scheme="light")
    context.add_cookies(auth.context.cookies(origin + "/api/v1/chat"))
    auth.close()
    errors = []
    page = context.new_page()
    page.on("pageerror", lambda exc: errors.append(exc.name))
    page.set_default_timeout(8000)
    zero = time.monotonic()
    rows = report["cases"]

    def case(name, action, oracle, **observations):
        start = rows[-1]["endSeconds"] if rows else 0
        require(not errors, "Renderer exception")
        actual = dict(states=page.locator(".chat-state .status").all_text_contents(),
                      answers=page.locator(".answer p").all_text_contents(),
                      pending=page.locator(".approval").count(),
                      conversations=page.locator("#chat-list .row").count(),
                      composer=page.locator("#message").count(),
                      pairing=page.locator("#token").count(), **observations)
        rows.append(dict(id=name, steps=action, oracle=oracle, expected=oracle,
                         actual=actual, verdict="PASS",
                         startSeconds=start, endSeconds=round(time.monotonic() - zero, 2)))

    try:
        run(page, origin, case)
    finally:
        context.close()
        raw = args.out / "journey.webm"
        page.video.save_as(raw)
        report["video"] = dict(file=raw.name, sha256=digest(raw), viewport=size,
                               timebase="approx. monotonic seconds after new_page, not latency")
        report["pageErrors"] = errors


def main(run=journey, scope="6.7.5, 6.7.7", *, catalog_case=None):
    args = options()
    require(re.fullmatch("[0-9a-f]{40}", args.revision), "Use a full revision")
    if catalog_case is None:
        variable, target = "DREAMING_PROCESS_FIXTURE", "process_loopback"
    else:
        variable, target = "DREAMING_CATALOG_FIXTURE", "catalog_loopback"
    fixture = Path(os.environ[variable]).resolve(strict=True)
    require(fixture.stem.replace("-", "_").startswith(target + "_"),
            f"Use cargo's {target} test binary")
    report = dict(candidate=args.revision, profile=args.profile, platform=platform.platform(),
                  requirement=f"CORE_A {scope} (paired browser subset), 10–11",
                  setup="Temporary Unicode Git project, paired browser, no Mission",
                  mode="Rust + WASM + stdio fixture; no model, no Windows, no tool execution",
                  server=digest(args.server), fixture=digest(fixture),
                  assets={name: digest(args.dist / name) for name in
                          ["index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm"]},
                  cases=[], complete=False)
    if catalog_case is not None:
        report["catalogCase"] = catalog_case
    with tempfile.TemporaryDirectory(prefix="dreaming-check-") as folder, sync_playwright() as pw:
        root = Path(folder)
        project = root / "Dreaming demo β"
        (project / "src").mkdir(parents=True)
        (project / "src" / "lib.rs").write_text("pub fn sample() {}\n", encoding="utf-8")
        for cmd in [["init", "-q"], ["add", "src/lib.rs"], ["commit", "-q", "-m", "Start"]]:
            subprocess.run(["git", "-c", "user.email=test@example.invalid", "-c", "user.name=Test",
                            *cmd], cwd=project, env=isolated(root), check=True)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        report["browser"] = browser.version
        try:
            with service(args, root, process_fixture=fixture, catalog_case=catalog_case) as (origin, token):
                record(args, browser, origin, token, root, report, run)
            report["complete"] = True
        finally:
            browser.close()
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print("Paired-browser journey complete:", len(report["cases"]), "cases in", args.out)


if __name__ == "__main__":
    main()
