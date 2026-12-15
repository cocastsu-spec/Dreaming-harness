"""Record authoring a desktop preset in a paired browser, never granting access.

Use the real service and compiled, isolated process_loopback fixture only.
The final API check (not a UI action) deliberately requests a workspace turn
without a desktop grant; the request must be rejected before a turn exists.
"""
from urllib.parse import urlsplit

from playwright.sync_api import expect

from core_journey import main, require, visible


def exercise(page, origin, case):
    api = page.context.request
    chat_url = origin.rstrip("/") + "/api/v1/chat"
    sends = []
    page.on("request", lambda r: sends.append(True)
            if urlsplit(r.url).path == "/api/v1/chat/send" else None)
    page.goto(origin, wait_until="domcontentloaded")
    page.locator("nav [data-action=profiles]").click()
    page.locator('aside [data-action="profile.create"]').click()
    editor = page.locator("#profile-editor")
    preset = editor.locator("[data-action=workspace-preset]")
    message = editor.locator("#editor-notice")
    grants = editor.locator("#grant-items")
    expect(preset).to_be_enabled()
    editor.locator("#new-id").fill("offline-coder")
    editor.locator("#profile-name").fill("Offline Coder")
    prompt = "Explore and report evidence first β"
    editor.locator("#profile-prompt").fill(prompt)
    page.wait_for_timeout(800)
    editor.locator("input[name=runtime][value=codex]").check()
    editor.locator("#model").fill("fixture")
    # Commit the text field change as a user would before choosing effort.
    page.keyboard.press("Tab")
    editor.locator("#reasoning").select_option("low")
    expect(editor.locator("#reasoning")).to_have_value("low")
    page.wait_for_timeout(800)
    preset.click()
    expect(message).to_contain_text("Workspace preset applied")

    def inspect():
        fields = {"[data-field=profile-role]": "engineer", "[data-field=profile-mode]": "ask",
                  "#worktree": "project", "#model": "fixture", "#reasoning": "low",
                  "#profile-prompt": prompt, "#provider_instance": "codex", "#environment": "project"}
        for field, value in fields.items():
            expect(editor.locator(field)).to_have_value(value)
        expect(editor.locator("#worktree-note")).to_contain_text("current project")
        expect(grants.locator("[data-field=grant-type]")).to_have_count(3)
        actual = []
        for index, resource in enumerate(["host-readable", "project", "sandbox"]):
            key = grants.locator("[data-field=grant-type]").nth(index)
            value = grants.locator("[data-field=resource]").nth(index)
            expect(key).to_have_value(["read", "write", "shell"][index])
            expect(value).to_have_value(resource)
            actual.append([key.input_value(), value.input_value()])
        return actual

    grants.scroll_into_view_if_needed()
    page.wait_for_timeout(1300)
    visible(grants)
    visible(message)
    case("preset-apply", "Apply the workspace Engineer preset",
         "Three specific grants; original instructions, model and effort preserved", grants=inspect())
    preset.click()
    page.wait_for_timeout(950)
    expect(message).to_contain_text("Keep your current permissions")
    visible(message)
    case("preset-guard", "Try to replace existing grants with the preset",
         "Existing table unchanged; visible warning", grants=inspect(), notice=message.inner_text())
    editor.locator('button[type="submit"]').click()
    row = page.locator("aside article").filter(has_text="Offline Coder")
    expect(row).to_contain_text("v1")
    page.wait_for_timeout(800)
    visible(row)
    row.locator('[data-action="profile.edit"]').click()
    expect(preset).to_be_visible()
    grants.scroll_into_view_if_needed()
    page.wait_for_timeout(1000)
    visible(grants)
    case("preset-reopen", "Reopen version 1 of the saved profile",
         "Instructions, model, effort and role still match; all three grants persisted", grants=inspect())
    page.keyboard.press("Escape")
    page.keyboard.press("Alt+c")
    page.wait_for_timeout(850)
    visible(page.locator("#message"))
    expect(page.locator("#chat-mode [value=workspace-write]")).to_have_count(0)
    before = api.get(chat_url)
    require(before.status == 200, "Could not read paired chat")
    view = before.json()
    require(not sends and view["threads"] == [] and view["workspaceWriteAvailable"] is False,
            "Saving a preset created a chat or authorized a workspace writer")
    case("preset-no-send", "Open direct chat in the paired preview",
         "No provider send, no thread, no workspace edit option",
         browserSends=len(sends), writeAvailable=view["workspaceWriteAvailable"])
    response = api.post(chat_url + "/send", headers={"Origin": origin.rstrip("/")},
                        data={"requestId": "test-denied-edit", "provider": "codex",
                              "mode": "workspace-write", "projectId": view["projectId"],
                              "prompt": "Only check whether the project is available.",
                              "profile": {"id": "offline-coder", "version": 1}})
    require(response.status == 422 and "desktop workspace authorization" in response.json()["error"],
            "Expected a host-level desktop authorization refusal, not merely a UI restriction")
    after = api.get(chat_url).json()
    require(after["threads"] == [] and after["workspaceWriteAvailable"] is False,
            "Rejected request still changed workspace authority or started a turn")
    case("preview-write-denied", "API only: request a workspace turn from paired browser session",
         "Missing desktop authority rejected before a turn; UI unchanged",
         status=response.status, hostThreads=len(after["threads"]))


if __name__ == "__main__":
    main(exercise, scope="6.7.3, 6.7.7")
