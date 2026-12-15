"""Observe the live checklist from an isolated stdio fixture, never a real tool."""
from playwright.sync_api import expect

from core_journey import main, require, visible


def check(page, origin, case):
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    page.keyboard.press("Alt+c")
    page.locator("#chat-provider").select_option("codex")
    page.locator("#chat-model").fill("fixture")
    message = page.locator("#message")
    status = page.locator(".chat-state .status")
    plan = page.locator("#reported-plan")
    summary = plan.locator("summary")
    steps = plan.locator("li bdi")
    stop = page.locator('[data-action="chat.interrupt"]')

    def snapshot():
        response = page.context.request.get(origin + "/api/v1/chat")
        # The separate complete approval request intentionally retains its own
        # scope. The checklist must contain only safe projected steps and the
        # local turn ID, never the native identifier or private explanation.
        require(response.ok and "PRIVATE-" not in response.text(), "Leaked provider metadata")
        threads = response.json()["threads"]
        require(len(threads) == 1 and threads[0]["mode"] == "read-only", "Wrong scope")
        require(all("Compare totals" not in m["text"] for m in threads[0]["messages"]),
                "Checklist persisted in transcript")
        return threads[0]

    message.fill("plan-pending")
    message.press("Control+Enter")
    visible(page.locator(".approval"))
    expect(plan).to_have_count(0)
    require("reportedPlan" not in snapshot(), "Live steps competed with a decision")
    page.wait_for_timeout(500)
    page.locator('[data-action="chat.decline"]').click()
    expect(status).to_have_text("completed")
    expect(plan).to_have_count(0)
    require("reportedPlan" not in snapshot(), "Completed turn still live")
    case("plan-decision", "Decline the controlled request", "No checklist under approval or completion")

    message.fill("plan-progress")
    message.press("Control+Enter")
    expect(summary).to_have_text("Codex plan · 0 of 2 reported done")
    summary.click()
    expect(steps).to_have_text(["Review <b>β</b>", "Compare totals"])
    expect(plan.locator("b, a, button, [data-action]")).to_have_count(0)
    expect(summary).to_be_focused()
    visible(stop)
    case("plan-live", "Open the reported checklist", "Two plain-text steps, not actions or results")

    expect(summary).to_have_text("Codex plan · 1 of 2 reported done")
    expect(summary).to_be_focused()
    expect(steps).to_have_count(2)
    expect(plan.locator("li span")).to_have_text(["Done", "Pending"])
    visible(steps.first)
    thread = snapshot()
    require(thread["turnId"] != "opaque%3Arun" and thread["reportedPlan"] == {
        "turnId": thread["turnId"], "steps": [
            {"step": "Review <b>β</b>", "status": "completed"},
            {"step": "Compare totals", "status": "pending"},
        ]}, "Unscoped plan or provider metadata")
    page.set_viewport_size({"width": 375, "height": 667})
    visible(steps.last)
    visible(stop)
    require(page.evaluate("document.documentElement.scrollWidth <= innerWidth"), "Narrow overflow")
    page.wait_for_timeout(800)
    case("plan-replace", "Observe the update on the same turn", "Focus and open state retained; Stop remains visible at 375 px")

    page.set_viewport_size({"width": 1370, "height": 900})
    page.keyboard.press("Alt+c")
    expect(plan).to_have_count(0)
    page.locator("#chat-list .row").click()
    expect(summary).to_have_text("Codex plan · 1 of 2 reported done")
    stop.click()
    expect(status).to_have_text("interrupted")
    expect(plan).to_have_count(0)
    require("reportedPlan" not in snapshot(), "Late update after Stop")
    page.reload(wait_until="domcontentloaded")
    page.locator("#chat-list .row").click()
    expect(status).to_have_text("interrupted")
    expect(plan).to_have_count(0)
    require("reportedPlan" not in snapshot(), "Stale progress after reload")
    page.wait_for_timeout(650)
    case("plan-stop", "Switch chats, return, stop and reload",
         "Displayed only on its active thread; no late or stored checklist")


if __name__ == "__main__":
    main(check, scope="6.7.5")
