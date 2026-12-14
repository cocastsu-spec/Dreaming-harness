"""Direct Codex terminal reports via a controlled CLI, not billing or live provider evidence."""
from playwright.sync_api import expect

from core_journey import main, require, visible


def check(page, origin, case):
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    page.keyboard.press("Alt+c")
    page.locator("#chat-provider").select_option("codex")
    page.locator("#chat-model").fill("fixture")
    usage = page.locator("details.provider-usage")
    status = page.locator(".chat-state .status")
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
        require(snapshot().get("usage") is None, "Previous turn counters survived into a pending turn")

    pending("allow")
    page.locator('[data-action="chat.allow"]').click()
    expect(status).to_have_text("completed")
    expect(usage.locator("summary")).to_have_text("Latest call · 127 tokens")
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
    require(first["usage"]["last"]["totalTokens"] == 127, "Wrong latest report")
    page.wait_for_timeout(850)
    case("usage-reported", "Open the reported usage disclosure after approval",
         "Latest not summed, cumulative separate, absent cache writes unknown", rows=rows)

    page.set_viewport_size({"width": 375, "height": 667})
    expect(usage.get_by_role("table")).to_be_in_viewport(ratio=1)
    require(page.evaluate("document.documentElement.scrollWidth <= innerWidth"), "Narrow overflow")
    page.wait_for_timeout(500)
    case("usage-narrow", "Narrow the browser", "No horizontal overflow or clipped report")
    page.set_viewport_size({"width": 1370, "height": 900})
    page.reload(wait_until="domcontentloaded")
    page.locator("#chat-list .row").click()
    expect(usage.locator("summary")).to_have_text("Latest call · 127 tokens")
    require(snapshot()["usage"] == first["usage"], "Usage changed after reload")
    page.wait_for_timeout(650)
    case("usage-reload", "Reload and revisit the thread", "Identical provider counts without replay")

    pending("deny")
    page.locator('[data-action="chat.decline"]').click()
    expect(status).to_have_text("completed")
    expect(usage.locator("summary")).to_have_text("Token usage · unknown")
    usage.locator("summary").click()
    expect(usage).to_contain_text("Unknown does not mean zero")
    expect(usage.get_by_role("table")).to_have_count(0)
    require(snapshot()["usage"] is None, "Malformed latest report retained older numbers")
    page.wait_for_timeout(700)
    case("usage-unknown", "Continue, decline, and inspect the malformed telemetry path",
         "No previous-turn readout, phantom zero or report from an unrelated thread")


if __name__ == "__main__":
    main(check, scope="6.4")
