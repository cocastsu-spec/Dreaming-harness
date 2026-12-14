"""Paired native model picker in chat and profiles, using only catalog_loopback."""
import os
from urllib.parse import urlsplit

from playwright.sync_api import expect

from core_journey import main, require, visible


def values(field):
    return field.locator("option").evaluate_all("rows => rows.map(row => row.value)")


def exercise(page, origin, record):
    reads, sends = [], []

    def observe(req):
        path = urlsplit(req.url).path
        if path == "/api/v1/chat/send":
            sends.append(True)
        if (path == "/api/v1/profile-options" and req.method == "POST"
                and req.post_data_json.get("discoverLocalCodex")):
            reads.append(True)

    def check(requests):
        require(len(reads) == requests and not sends, "Unexpected discovery or chat request")
        require("PRIVATE-FIXTURE" not in page.locator("body").inner_text(), "Private metadata leaked")
        expect(page.locator("#chat-list .row")).to_have_count(0)

    page.on("request", observe)
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    page.keyboard.press("Alt+c")
    message = page.locator("#message")
    draft = "Review this Rust project without editing the files."
    message.fill(draft)
    discover = page.locator("#chat-discover")
    note = page.locator("#chat-catalog-note")
    model = page.locator("select#chat-model")
    effort = page.locator("#chat-effort")
    submit = page.locator(".chat-composer button.primary")
    page.wait_for_timeout(700)
    visible(discover)
    check(0)
    discover.click()

    if scenario == "empty":
        expect(note).to_contain_text("Local Codex listed no available models")
        page.wait_for_timeout(1000)
        visible(note)
        expect(submit).to_be_disabled()
        expect(model).to_have_count(0)
        check(1)
        manual = page.locator("#chat-manual")
        visible(manual)
        manual.click()
        text = page.locator("input#chat-model")
        expect(text).to_be_focused()
        text.fill("manual-example")
        page.wait_for_timeout(850)
        visible(text)
        expect(text).to_have_value("manual-example")
        expect(message).to_have_value(draft)
        expect(submit).to_be_enabled()
        check(1)
        record("catalog-empty", "Request an empty catalog; choose Enter ID",
               "No fallback auto-send; manual entry restores editing with the original draft",
               manual=text.input_value(), lookups=len(reads), sends=len(sends))
        return

    expect(model).to_be_enabled()
    expect(note).to_contain_text("Local Codex CLI · 2 models")
    page.wait_for_timeout(850)
    visible(note)
    visible(model)
    expect(model).to_have_value("")
    choices = values(model)
    require(choices == ["", "alpha", "beta"], "Unexpected model list or order")
    check(1)
    model.select_option("alpha")
    expect(effort).to_be_enabled()
    levels = values(effort)
    require(levels == ["", "medium", "high"], "Unexpected effort levels")
    expect(effort).to_have_value("")
    effort.select_option("high")
    page.wait_for_timeout(900)
    visible(effort)
    expect(effort).to_have_value("high")
    record("catalog-direct", "Read local models and choose alpha, high",
           "Two models, source identified, no silent selection, only supported levels",
           source=note.inner_text(), models=choices, levels=levels, selection=effort.input_value())

    model.select_option("beta")
    page.wait_for_timeout(850)
    visible(model)
    visible(message)
    expect(model).to_have_value("beta")
    expect(effort).to_have_value("")
    expect(message).to_have_value(draft)
    require(values(effort) == [""], "Previous or invented reasoning level")
    check(1)
    record("catalog-fixed", "Change to beta in the same draft",
           "No explicit effort possible, previous level cleared, draft intact",
           levels=values(effort), retained=message.input_value() == draft)

    page.locator("nav [data-action=profiles]").click()
    page.locator('aside [data-action="profile.create"]').click()
    editor = page.locator("#profile-editor")
    editor.locator("#new-id").fill("catalog-review")
    editor.locator("#profile-name").fill("Catalog preview")
    prompt = editor.locator("#profile-prompt")
    instructions = "Check the tests before suggesting a change."
    prompt.fill(instructions)
    editor.locator("[data-action=workspace-preset]").click()
    refresh = editor.locator("#discover-local")
    expect(refresh).to_be_enabled()
    refresh.scroll_into_view_if_needed()
    page.wait_for_timeout(750)
    visible(refresh)
    check(1)
    refresh.click()
    picked = editor.locator("select#model")
    reasoning = editor.locator("#reasoning")
    source = editor.locator("#model-note")
    expect(source).to_contain_text("Local Codex · 2 models")
    expect(picked).to_have_value("")
    visible(source)
    require(values(picked) == choices, "Chat/profile catalog mismatch")
    picked.select_option("alpha")
    expect(reasoning).to_have_value("")
    require(values(reasoning) == levels, "Chat/profile effort mismatch")
    reasoning.select_option("high")
    page.wait_for_timeout(900)
    visible(reasoning)
    expect(reasoning).to_have_value("high")
    expect(prompt).to_have_value(instructions)
    expect(editor.locator("[data-field=grant-type]")).to_have_count(3)
    check(2)
    record("catalog-profile", "Request local models in a new Engineer profile",
           "Same models and reasoning as direct chat, instructions and grants retained",
           source=source.inner_text(), models=values(picked), levels=values(reasoning))

    editor.locator("button[type=submit]").click()
    row = page.locator("aside article").filter(has_text="Catalog preview")
    expect(row).to_contain_text("v1")
    page.wait_for_timeout(750)
    visible(row)
    row.locator('[data-action="profile.edit"]').click()
    expect(refresh).to_be_enabled()
    expect(editor.locator("input#model")).to_have_value("alpha")
    expect(reasoning).to_have_value("high")
    refresh.scroll_into_view_if_needed()
    page.wait_for_timeout(900)
    check(2)
    refresh.click()
    expect(source).to_contain_text("Local Codex · 2 models")
    page.wait_for_timeout(900)
    visible(picked)
    visible(reasoning)
    expect(picked).to_have_value("alpha")
    expect(reasoning).to_have_value("high")
    expect(prompt).to_have_value(instructions)
    check(3)
    record("catalog-profile-reopen", "Save, reopen, then explicitly refresh",
           "Persisted selection unchanged with no implicit CLI lookup or chat send",
           model=picked.input_value(), level=reasoning.input_value(), lookups=len(reads), sends=len(sends))


if __name__ == "__main__":
    scenario = os.environ.get("DREAMING_CATALOG_CASE", "ok")
    require(scenario in ("ok", "empty"), "Use ok or empty")
    main(exercise, "6.7.3, 6.7.5", catalog_case=scenario)
