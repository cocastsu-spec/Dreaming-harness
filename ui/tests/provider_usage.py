"""Direct Codex terminal reports via a controlled CLI, not billing or live provider evidence."""
from playwright.sync_api import expect

from core_journey import main, require, visible


def check(page, origin, case):
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    page.keyboard.press("Alt+c")
    page.locator("#chat-provider").select_option("codex")
    page.locator("#chat-model").fill("")
    usage = page.locator("details.provider-usage")
    status = page.locator(".chat-state .status")
    notes = page.locator("#chat-history .context-note")
    change = ("CLI default selected. Codex reported fixture-default at the previous turn start and "
              "fixture-resumed at this one. These settings do not confirm which model ran.")
    message = page.locator("#message")

    def snapshot():
        result = page.context.request.get(origin + "/api/v1/chat")
        require(result.ok and "PRIVATE-" not in result.text(), "Private metadata reached the owner")
        threads = result.json()["threads"]
        require(len(threads) == 1 and threads[0]["mode"] == "read-only", "Wrong scope")
        return threads[0]

    def pending(prompt):
        message.fill(prompt)
        message.press("Control+Enter")
        visible(page.locator(".approval"))
        visible(page.locator('[data-action="chat.interrupt"]'))
        expect(usage).to_have_count(0)
        thread = snapshot()
        require(thread.get("usage") is None and thread.get("startModel") is None,
                "Previous turn report survived into a pending turn")

    pending("allow")
    page.locator('[data-action="chat.allow"]').click()
    expect(status).to_have_text("completed")
    expect(usage.locator("summary")).to_have_text("Model & usage · 127 tokens last call")
    usage.locator("summary").click()
    visible(usage.get_by_role("table"))
    rows = [[c.strip() for c in row.locator("th, td").all_text_contents()]
            for row in usage.locator("tbody tr").all()]
    require(rows == [["Input", "100", "500"], ["Cached input", "70", "201"],
                     ["Cache writes", "Unknown", "14"], ["Output", "27", "254"],
                     ["Reasoning", "9", "51"], ["Total", "127", "754"]], "Uncorrelated counts")
    expect(usage).to_contain_text("Model context window: 16,384")
    expect(usage).to_contain_text("Reported by Codex")
    first = snapshot()
    expect(notes).to_have_count(0)
    expect(usage.locator(".model-receipt")).to_have_text("Requested: CLI default · At turn start: fixture-default")
    require(first["model"] is None and first["startModel"] == "fixture-default",
            "Requested default mutated into a pinned launch model")
    require(first["usage"]["last"]["totalTokens"] == 127, "Wrong latest report")
    page.wait_for_timeout(850)
    case("usage-reported", "Open the reported usage disclosure after approval",
         "CLI default reported without pinning; latest not summed, absent cache writes unknown", rows=rows)

    page.set_viewport_size({"width": 375, "height": 667})
    expect(usage.locator(".model-receipt")).to_be_in_viewport(ratio=1)
    expect(usage.get_by_role("table")).to_be_in_viewport(ratio=1)
    require(page.evaluate("document.documentElement.scrollWidth <= innerWidth"), "Narrow overflow")
    page.wait_for_timeout(500)
    case("usage-narrow", "Narrow the browser", "No horizontal overflow or clipped report")
    page.set_viewport_size({"width": 1370, "height": 900})
    page.reload(wait_until="domcontentloaded")
    page.locator("#chat-list .row").click()
    expect(usage.locator("summary")).to_have_text("Model & usage · 127 tokens last call")
    restored = snapshot()
    require(restored["usage"] == first["usage"] and restored["startModel"] == first["startModel"],
            "Turn evidence changed after reload")
    page.wait_for_timeout(650)
    case("usage-reload", "Reload and revisit the thread", "Identical provider counts without replay")

    pending("deny")
    page.locator('[data-action="chat.decline"]').click()
    expect(status).to_have_text("completed")
    expect(usage.locator("summary")).to_have_text("Model & usage · tokens unknown")
    usage.locator("summary").click()
    expect(usage).to_contain_text("Unknown does not mean zero")
    expect(usage.get_by_role("table")).to_have_count(0)
    latest = snapshot()
    require(latest["usage"] is None, "Malformed latest report retained older numbers")
    require(latest["model"] is None and latest["startModel"] == "fixture-resumed",
            "Reloaded turn silently pinned or retained the previous CLI default")
    expect(usage.locator(".model-receipt")).to_have_text("Requested: CLI default · At turn start: fixture-resumed")
    page.wait_for_timeout(700)
    case("usage-unknown", "Continue, decline, and inspect the malformed telemetry path",
         "New startup model, no previous-turn readout, phantom zero or unrelated report")

    usage.locator("summary").click()
    expect(notes).to_have_text([change])
    notes.scroll_into_view_if_needed()
    visible(notes)
    require([m["text"] for m in latest["messages"] if m["role"] == "context"] == [change],
            "Missing or duplicate notice after a confirmed startup change")
    page.wait_for_timeout(750)
    case("default-change", "Compare consecutive reported CLI default starts",
         "Both start settings are disclosed without asserting execution or changing the request")

    pending("deny")
    page.locator('[data-action="chat.decline"]').click()
    expect(status).to_have_text("completed")
    require(snapshot()["startModel"] == "fixture-resumed", "Missing identical default")
    expect(notes).to_have_text([change])
    page.wait_for_timeout(500)
    case("default-unchanged", "Continue again with the same start setting",
         "One historical change only, no duplicate notice")

    pending("no-ack")
    page.locator('[data-action="chat.decline"]').click()
    expect(status).to_have_text("completed")
    usage.locator("summary").click()
    expect(usage.locator(".model-receipt")).to_have_text("Requested: CLI default · At turn start: Unknown")
    current = snapshot()
    require(current["model"] is None and current["startModel"] is None
            and current["usage"]["last"]["totalTokens"] == 127, "Assumed model despite absent acknowledgement")
    expect(notes).to_have_text([change])
    page.wait_for_timeout(700)
    case("model-unconfirmed", "Review a turn with notifications but no start reply",
         "Unknown launch model, independent matching token report still visible")

    page.reload(wait_until="domcontentloaded")
    page.locator("#chat-list .row").click()
    expect(notes).to_have_text([change])
    notes.scroll_into_view_if_needed()
    visible(notes)
    require(snapshot() == current, "Model change receipt drifted on reopen")
    page.wait_for_timeout(550)
    case("default-reopen", "Revisit the conversation after a missing acknowledgment",
         "One historical change survives. The most recent turn still has no reported startup model.")


if __name__ == "__main__":
    main(check, scope="6.4")
