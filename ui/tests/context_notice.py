"""Show a scoped provider notice, not actual model activity or a memory guarantee."""
from playwright.sync_api import expect

from core_journey import main, require, visible

NOTE = "Codex reported that it compacted the conversation context."


def check(page, origin, case):
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    page.keyboard.press("Alt+c")
    page.locator("#chat-provider").select_option("codex")
    page.locator("#chat-model").fill("fixture")
    history = page.locator("#chat-history")
    notes = history.get_by_role("note")
    message = page.locator("#message")

    def verify(turn, expected):
        expect(history.locator(".answer")).to_have_count(turn)
        expect(page.locator(".chat-state .status")).to_have_text("completed")
        expect(notes).to_have_count(expected)
        expect(page.locator(".approval")).to_have_count(0)
        require(notes.all_text_contents() == [NOTE] * expected, "Unexpected note text")
        thread, = page.context.request.get(origin + "/api/v1/chat").json()["threads"]
        require(thread["mode"] == "read-only" and not thread["approval"], "Wrong authority")
        roles = [m["role"] for m in thread["messages"]]
        expected_roles = ["user", "assistant", "context", "user", "assistant",
                          "user", "assistant", "context"]
        require(roles == expected_roles[:2 * turn + expected], "Wrong receipt position")
        require("PRIVATE-" not in str(thread) and "PRIVATE-" not in history.text_content(),
                "Provider-only metadata was retained")
        return thread

    for turn, (prompt, count, expected) in enumerate([
        ("compact-both", 1, "Legacy and current completion notifications produce one notice"),
        ("compact-start", 1, "No new notice for a start alone or foreign completions"),
        ("compact-legacy", 2, "A later confirmed turn gets its own notice"),
    ], 1):
        message.fill(prompt)
        page.wait_for_timeout(400)
        message.press("Control+Enter")
        state = verify(turn, count)
        visible(notes.last)
        page.wait_for_timeout(850)
        case(prompt, "Send a direct conversation turn to the controlled provider", expected,
             turn=turn, notices=count)
    page.reload(wait_until="domcontentloaded")
    page.locator("#chat-list .row").click()
    require(verify(3, 2) == state, "Thread changed on readback")
    visible(notes.last)
    page.wait_for_timeout(700)
    case("compact-reopen", "Reopen the same conversation",
         "Both notices stay with the matching reply, without replay")


if __name__ == "__main__":
    main(check, scope="6.4, 6.7.5")
