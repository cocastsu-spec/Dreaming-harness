"""Inspect real browser and server state over the marker-only stdio fixture.

The fixture does not run the displayed command. Check observation metadata
separately from the explicit approval request, which must retain its scope.
"""
import json

from playwright.sync_api import expect

from core_journey import main, require, visible


def check(page, origin, case):
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    page.keyboard.press("Alt+c")
    page.locator("#chat-provider").select_option("codex")
    page.locator("#chat-model").fill("fixture")
    history = page.locator("#chat-history")
    details = history.locator("details.tool").filter(has_text="Command test")
    status = page.locator(".chat-state .status")

    def readback():
        r = page.context.request.get(origin + "/api/v1/chat")
        require(r.ok and "PRIVATE-" not in r.text(), "Fixture metadata reached owner readback")
        require("PRIVATE-" not in history.text_content(), "Fixture metadata reached the DOM")
        threads = r.json()["threads"]
        require(len(threads) == 1 and threads[0]["mode"] == "read-only", "Unexpected thread or authority")
        items = [m["text"] for m in threads[0]["messages"]
                 if m["role"] == "tool" and m["text"].startswith("item/")]
        result = []
        for item in items:
            event, separator, payload = item.partition(" ")
            if separator and event in ("item/started", "item/completed"):
                data = json.loads(payload)
                require(set(data) <= {"command", "cwd", "status", "durationMs", "exitCode",
                                      "aggregatedOutput", "type"}, "Unexpected activity field")
                require(data["command"] == "test" and data["cwd"] == ".", "Command or location changed")
                result.append(data)
        return result

    for i, (prompt, decision, outcome) in enumerate([
            ("allow", "allow", "completed"), ("deny", "decline", "declined")]):
        message = page.locator("#message")
        message.fill(prompt)
        message.press("Control+Enter")
        request = page.locator(".approval")
        visible(request)
        expect(request.locator(".approval-command")).to_have_text("test")
        expect(request.locator("p").first).to_contain_text("Working folder:")
        expect(history.locator(".answer p")).to_have_count(i)
        require(len(readback()) == 2 * i + 1, "Activity ran ahead of approval")
        page.wait_for_timeout(500)
        page.locator(f'[data-action="chat.{decision}"]').click()
        expect(request).to_have_count(0)
        expect(status).to_have_text("completed")
        expect(history.locator(".answer p")).to_have_count(i + 1)
        expect(details).to_have_count((i + 1) * 2)
        details.last.locator("summary").click()
        body = details.last.locator("code")
        visible(body)
        expect(body).to_contain_text(outcome)
        result = readback()
        require(len(result) == 2 * (i + 1) and result[-1]["status"] == outcome, "Wrong item status")
        if decision == "allow":
            require(result[-1]["exitCode"] == 0 and result[-1]["durationMs"] == 28, "Wrong result")
            expect(body).to_contain_text("fixture output")
        else:
            require(not {"exitCode", "durationMs", "aggregatedOutput"}.intersection(result[-1]),
                    "Decline was presented as command execution")
        page.wait_for_timeout(750)
        case(f"activity-{decision}", f"Send {prompt}, inspect scope and choose {decision}",
             "Command and scope visible; only approved fields in the read-only activity",
             status=outcome, observedItems=len(result))

    page.reload(wait_until="domcontentloaded")
    page.locator("#chat-list .row").filter(has_text="allow").click()
    expect(details).to_have_count(4)
    expect(page.locator(".approval")).to_have_count(0)
    require(readback() == result, "History changed after reload")
    page.wait_for_timeout(600)
    case("activity-reopen", "Reload and inspect the original thread",
         "Four scoped observations, no replay and no private marker")


if __name__ == "__main__":
    main(check, scope="6.7.5, 6.7.7")
