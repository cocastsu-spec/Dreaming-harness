"""Explicit Stop vs terminal delivery. Paired Rust/WASM with an inert CLI fixture."""
from playwright.sync_api import expect

from core_journey import main, require, visible


def check(page, origin, case):
    posts = []
    page.on("request", lambda r: posts.append(r.url.removeprefix(origin))
            if r.method == "POST" else None)
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    status = page.locator(".chat-state .status")
    message = page.locator("#message")
    note = page.locator(".context-note")
    stop = page.locator('[data-action="chat.interrupt"]')
    completed = ("Stop was requested, but Codex reported this turn completed. "
                 "Cancellation was not confirmed.")
    unknown = "Stop was requested. Cancellation was not confirmed."

    def verify(prompt, state, text):
        expect(status).to_have_text(state)
        expect(stop).to_have_count(0)
        expect(note).to_have_count(1 if text else 0)
        if text:
            expect(note).to_have_text(text)
            visible(note)
        response = page.context.request.get(origin + "/api/v1/chat")
        require(response.ok and "PRIVATE-" not in response.text(), "Unrelated output")
        row = next(t for t in response.json()["threads"]
                   if any(m["role"] == "user" and m["text"] == prompt for m in t["messages"]))
        rows = row["messages"]
        require(not row["stopping"] and not row["approval"] and row["status"] == state,
                "Stale stopping state or authorization")
        require([m["text"] for m in rows if m["role"] == "context"] == ([text] if text else []),
                "Wrong or duplicate context")
        require(sum(m["text"] == "Interrupt requested." for m in rows) == 1,
                "The user's explicit request was lost or duplicated")
        if state == "failed":
            require(any(m["role"] == "system" and "disconnected" in m["text"] for m in rows),
                    "The original failure cause was lost")

    for prompt, state, text in [
        ("stop-race", "completed", completed),
        ("stop-confirmed", "interrupted", None),
        ("stop-uncertain", "failed", unknown),
    ]:
        page.keyboard.press("Alt+c")
        page.locator("#chat-provider").select_option("codex")
        page.locator("#chat-model").fill("fixture")
        message.fill(prompt)
        message.press("Control+Enter")
        expect(page.locator(".answer p")).to_have_text("Before Stop")
        visible(stop)
        stop.click()
        verify(prompt, state, text)
        page.wait_for_timeout(600)
        case(prompt, "Request Stop after receiving the first text",
             state + ": " + (text or "interrupted terminal; no uncertain warning"))

    page.reload(wait_until="domcontentloaded")
    page.locator("#chat-list .row").filter(has_text="stop-race").click()
    verify("stop-race", "completed", completed)
    require([path for path in posts if path.startswith("/api/v1/chat/")] ==
            ["/api/v1/chat/send", "/api/v1/chat/interrupt"] * 3, "Unexpected chat operation")
    case("stop-reload", "Reload and open the completed turn",
         "One durable notice, no extra send or decision")


if __name__ == "__main__":
    main(check, scope="6.7.5")
