"""Read-only Codex activity over the controlled provider. No actual patch is applied."""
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
    status = page.locator(".chat-state .status")
    rows = history.locator("details.tool").filter(has_text="File activity")
    change = {"path": "src/before β.rs", "kind": {"type": "update", "move_path": "src/after.rs"},
              "diff": "-old text\n+new text"}

    def inspect():
        reply = page.context.request.get(origin + "/api/v1/chat")
        require(reply.ok and "PRIVATE-" not in reply.text(), "Unrelated metadata reached owner readback")
        require("PRIVATE-" not in history.text_content(), "Unrelated metadata reached the transcript")
        thread, = reply.json()["threads"]
        require(thread["mode"] == "read-only", "Unexpected edit grant")
        items = []
        for message in thread["messages"]:
            event, _, body = message["text"].partition(" ")
            if message["role"] == "tool" and event in ("item/started", "item/completed"):
                item = json.loads(body)
                require(item == {"type": "fileChange", "status": item["status"], "changes": [change]},
                        "Unexpected activity fields or missing file detail")
                items.append(item["status"])
        return items

    states = []
    for prompt, decision, result in [("file-accept", "allow", "completed"),
                                     ("file-decline", "decline", "declined")]:
        page.locator("#message").fill(prompt)
        page.keyboard.press("Control+Enter")
        approval = page.locator(".approval")
        visible(approval)
        expect(approval).to_contain_text("Review this file change")
        expect(approval).to_contain_text("Controlled file proposal")
        details = approval.locator(".approval-details pre")
        visible(details)
        kind, payload = details.text_content().split("\n", 1)
        require(kind == "item/fileChange/requestApproval" and json.loads(payload)["changes"] == [change],
                "The separate approval payload lost its scope")
        states.append("inProgress")
        require(inspect() == states, "Unexpected file activity before the decision")
        page.wait_for_timeout(650)
        page.locator(f'[data-action="chat.{decision}"]').click()
        expect(status).to_have_text("completed")
        expect(approval).to_have_count(0)
        states.append(result)
        expect(rows).to_have_count(len(states))
        rows.last.locator("summary").click()
        visible(rows.last.locator("code"))
        expect(rows.last.locator("code")).to_contain_text("+new text")
        require(inspect() == states, "Provider result did not match the controlled decision")
        page.wait_for_timeout(700)
        case(prompt, f"Inspect the file proposal, choose {decision} once, then inspect its receipt",
             "Approval retains requested change, observation retains only display fields", reported=result)

    page.reload(wait_until="domcontentloaded")
    page.locator("#chat-list .row").filter(has_text="file-accept").click()
    expect(rows).to_have_count(4)
    expect(page.locator(".approval")).to_have_count(0)
    require(inspect() == states, "Unexpected receipt or replay")
    page.wait_for_timeout(550)
    case("file-reopen", "Reload and reopen the same conversation",
         "Four scoped file observations, no replay or private markers")


if __name__ == "__main__":
    main(check, scope="6.7.5, 6.7.7")
