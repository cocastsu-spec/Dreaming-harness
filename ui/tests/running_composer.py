"""Direct chat against the real paired release UI and inert stdio fixture."""
import json
import os
import tempfile
from pathlib import Path
from time import monotonic
from urllib.parse import urlparse

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def new_chat(page, provider, prompt):
    page.keyboard.press("Alt+c")
    page.locator("#chat-provider").select_option(provider)
    page.locator("#chat-model").fill("fixture")
    page.locator("#message").fill(prompt)


def exercise(page, context, origin, mark):
    message = page.locator("#message")
    status = page.locator(".chat-state .status")
    stop = page.get_by_role("button", name="Stop turn")
    feedback = page.locator("#chat-pending")
    error = page.locator("#chat-error")
    posts = []
    page.on("request", lambda r: posts.append(urlparse(r.url).path) if r.method == "POST" else None)
    endpoint = origin + "/api/v1/chat/interrupt"
    cases = {}

    new_chat(page, "claude", "First fixture chat β")
    page.locator("#chat-model").press("Enter")
    page.wait_for_timeout(350)
    cases["modelEnterDidNotSend"] = not posts
    mark("model-id-enter", "Enter in the model ID; observe whether a turn is sent.")
    if not posts:
        page.get_by_role("button", name="Send message").click()
    expect(status).to_have_text("completed")
    assert posts == ["/api/v1/chat/send"], posts
    cases["oneExplicitOrBaselineImplicitSend"] = len(posts) == 1

    new_chat(page, "codex", "stop-confirmed")
    key_guarded = message.evaluate("""el => {
       // The legacy handler actually sends on some of these fixtures.
       // Leave the exact baseline turn available for the real Stop exercise.
       if (!document.querySelector('button[data-action="chat.send"]')) return null;
       return [
          {ctrlKey: true, isComposing: true},
          {ctrlKey: true, keyCode: 229},
          {ctrlKey: true, shiftKey: true},
          {ctrlKey: true, altKey: true},
          {ctrlKey: true, repeat: true},
          {ctrlKey: true, metaKey: true},
          {ctrlKey: true, cancelBefore: true},
       ].every(({cancelBefore, ...init}) => {
          const event = new KeyboardEvent('keydown', {
              key: 'Enter', bubbles: true, cancelable: true, ...init
          });
          if (init.keyCode && event.keyCode !== init.keyCode) return false;
          if (cancelBefore) event.preventDefault();
          el.dispatchEvent(event);
          return document.activeElement === el && event.defaultPrevented === !!cancelBefore;
       });
    }""")
    assert len(posts) == 1, posts
    cases["guardedKeys"] = key_guarded
    message.press("Enter")
    assert "\n" in message.input_value()
    assert len(posts) == 1, posts
    cases["plainEnterEditsOnly"] = True
    message.fill("stop-confirmed")
    message.press("Control+Enter")
    expect(page.locator(".answer p").last).to_have_text("Before Stop")
    expect(status).to_have_text("running")
    cases["activeDraftEditable"] = message.count() == 1 and message.is_editable()
    draft = "Một bản nháp β\nkeep me"
    if cases["activeDraftEditable"]:
        expect(page.locator("#chat-draft-note")).to_contain_text("Not queued")
        message.fill(draft)
        message.evaluate("el => el.setSelectionRange(2, 9, 'backward')")
        message.press("Control+Enter")
    assert posts == ["/api/v1/chat/send"] * 2, posts
    mark("running-editor", "The active turn should permit an unsent, unqueued draft.")

    cdp = context.new_cdp_session(page)
    pauses = []
    cdp.on("Fetch.requestPaused", lambda e: pauses.append(e["requestId"]))
    cdp.send("Fetch.enable", {"patterns": [{"urlPattern": endpoint, "requestStage": "Response"}]})
    # Keep normal timer and SSE readbacks out of this lost-receipt assertion.
    # Explicit refresh below uses the real host; synthetic responses are never used.
    page.route(origin + "/api/v1/chat", lambda r: r.abort() if r.request.method == "GET" else r.continue_())
    stop.click()
    expect(stop).to_be_disabled()
    expect(feedback).not_to_be_empty()
    cases["scopedImmediateStop"] = feedback.inner_text() == "Requesting Stop…"
    expect(status).to_have_text("running")
    for _ in range(150):
        if pauses:
            break
        page.wait_for_timeout(10)
    assert len(pauses) == 1, pauses
    mark("stop-pending", "The Stop response is held. The shown turn is still running.")
    stop.evaluate("btn => btn.click()")
    assert posts.count("/api/v1/chat/interrupt") == 1, posts
    cdp.send("Fetch.failRequest", {"requestId": pauses.pop(), "errorReason": "Aborted"})
    cdp.send("Fetch.disable")
    expect(error).to_contain_text("confirmation" if not cases["scopedImmediateStop"] else "not confirmed")
    cases["unknownStopLocked"] = stop.is_disabled()
    if cases["activeDraftEditable"]:
        expect(message).to_have_value(draft)
        assert message.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]") == [2, 9, "backward"]

    mark("stop-uncertain", "The response was lost; an uncertain Stop is not cancellation.")
    page.unroute(origin + "/api/v1/chat")
    error.get_by_role("button", name="Refresh chats").click()
    expect(status).to_have_text("interrupted")
    expect(stop).to_have_count(0)
    expect(error).to_be_empty()
    if cases["activeDraftEditable"]:
        expect(message).to_have_value(draft)
        assert message.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]") == [2, 9, "backward"]
        message.press("Meta+Enter")
    assert posts == ["/api/v1/chat/send"] * 2 + ["/api/v1/chat/interrupt"], posts
    cases["refreshObservedTerminal"] = status.get_attribute("data-state") == "interrupted"
    cases["draftSelectionSurvivedStop"] = cases["activeDraftEditable"] and message.input_value() == draft
    cases["noReplay"] = True
    mark("readback", "Explicit read shows the terminal state without posting again.")

    # Completion after a Stop is not verified cancellation.
    new_chat(page, "codex", "stop-race")
    message.press("Meta+Enter")
    expect(page.locator(".answer p").last).to_have_text("Before Stop")
    stop.click()
    expect(status).to_have_text("completed")
    expect(page.locator(".context-note")).to_contain_text("Cancellation was not confirmed")
    cases["completionDistinctFromInterruption"] = True
    mark("completed-after-stop", "Completion after Stop does not confirm cancellation.")
    return cases, posts


def main():
    args = options()
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-", "_").startswith("process_loopback_")
    with tempfile.TemporaryDirectory(prefix="running-composer-") as temp, sync_playwright() as pw:
        root = Path(temp)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        try:
            with service(args, root, process_fixture=fixture) as (origin, token):
                context = browser.new_context(viewport={"width": 1200, "height": 810})
                page = context.new_page()
                errors = []
                page.on("pageerror", lambda e: errors.append(e.name))
                connect(page, origin, token)
                video = None
                started = None
                timeline = []
                if os.environ.get("DREAMING_RUNNING_COMPOSER_RECORD") == "1":
                    # Pair off-camera. Transfer only an in-memory browser
                    # storage state; do not write session cookies or tokens.
                    state = context.storage_state()
                    context.close()
                    context = browser.new_context(
                        viewport={"width": 1200, "height": 810},
                        storage_state=state, record_video_dir=str(root / "video"),
                    )
                    started = monotonic()
                    page = context.new_page()
                    page.on("pageerror", lambda e: errors.append(e.name))
                    page.goto(origin, wait_until="domcontentloaded")
                    expect(page.locator("#project-nav")).to_be_visible()
                    video = page.video
                def mark(case, description):
                    if started is not None:
                        timeline.append({"case": case, "elapsedMs": round((monotonic() - started) * 1000),
                                         "description": description})
                        page.wait_for_timeout(500)
                cases, posts = exercise(page, context, origin, mark)
                context.close()
                if video:
                    video.save_as(args.out / "journey.webm")
            assert not errors, errors
            result = {"revision": args.revision, "browser": browser.version,
                      "host": digest(args.server), "wasm": digest(args.dist / "dreaming_web_bg.wasm"),
                      "fixture": digest(fixture), "nativeProvider": False, "physicalIME": False,
                      "cases": cases, "posts": posts,
                      "estimatedVideoTimecodesFromPageOpen": timeline}
            (args.out / "cases.json").write_text(json.dumps(result, indent=2) + "\n")
            failures = [case for case, passed in cases.items() if not passed]
            assert not failures, failures
        finally:
            browser.close()


if __name__ == "__main__":
    main()
