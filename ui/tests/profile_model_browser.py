"""Real paired profile UX with the repository's controlled Codex stdio fixture.
Use the same arguments and DREAMING_CATALOG_FIXTURE as catalog_journey.py.
"""
from urllib.parse import urlsplit

from playwright.sync_api import expect

from core_journey import main, require, visible


def exercise(page, origin, case):
    posts = []
    page.on("request", lambda r: posts.append(urlsplit(r.url).path.rsplit("/", 1)[-1])
            if r.method == "POST" else None)
    page.goto(origin, wait_until="domcontentloaded")
    page.locator("nav [data-action=profiles]").click()
    page.locator('aside [data-action="profile.create"]').click()
    modal = page.locator("#profile-editor")
    modal.locator("#new-id").fill("search-catalog")
    modal.locator("#profile-name").fill("Model review")
    prompt = modal.locator("#profile-prompt")
    instructions = "Keep changes small and explain the tests."
    prompt.fill(instructions)
    modal.locator("[data-action=workspace-preset]").click()
    toggle = modal.locator("#profile-catalog-toggle")
    expect(toggle).to_have_count(0)
    require(posts == ["profile-options"], "Implicit discovery")
    modal.locator("#discover-local").click()
    expect(toggle).to_contain_text("Browse local Codex models")
    toggle.click()
    query = modal.get_by_role("searchbox", name="Search models")
    rows = modal.locator(".profile-model-choice")
    level = modal.locator("#reasoning")
    model = modal.locator("select#model")
    count = modal.locator("#profile-model-count")
    visible(query)
    expect(rows).to_have_count(2)
    expect(model).to_have_value("")
    expect(rows.first).to_contain_text("medium · high")
    expect(rows.last).to_contain_text("No reasoning levels listed")
    expect(modal).not_to_contain_text("PRIVATE-FIXTURE")
    expect(rows.last).to_be_in_viewport(ratio=0.95)
    page.wait_for_timeout(900)
    case("profile-browse-models", "Open the explicit local catalog",
         "Two actual options have the same display name; only visible IDs and supported levels are shown",
         labels=rows.all_inner_texts(), model=model.input_value())
    query.fill("EXAMPLE high")
    expect(rows).to_have_count(1)
    expect(rows).to_contain_text("alpha")
    rows.click()
    expect(model).to_have_value("alpha")
    expect(level).to_be_focused()
    expect(level).to_have_value("")
    level.select_option("high")
    page.wait_for_timeout(600)
    case("profile-filter-level", "Filter by name and level, choose alpha and high",
         "Scoped model selected without implicitly choosing its reasoning effort",
         model=model.input_value(), effort=level.input_value())
    toggle.click()
    query.fill("missing")
    expect(count).to_contain_text("No matches")
    expect(rows).to_have_count(0)
    query.press("Enter")
    expect(model).to_have_value("alpha")
    expect(level).to_have_value("high")
    require(posts == ["profile-options"] * 2, "Filtering saved a valid draft")
    query.press("Escape")
    expect(toggle).to_be_focused()
    expect(modal).to_be_visible()
    case("profile-search-no-submit", "Enter and Escape with no matches in a valid draft",
         "Editor stays open; no save, model switch or extra request",
         model=model.input_value(), effort=level.input_value(), requests=list(posts))
    toggle.click()
    query.fill("alpha")
    expect(rows).to_have_attribute("aria-pressed", "true")
    rows.click()
    expect(level).to_have_value("high")
    case("profile-reselect", "Click the selected model again",
         "Existing explicit effort survives re-selection", effort=level.input_value())
    toggle.click()
    query.fill("beta")
    visible(rows)
    page.wait_for_timeout(600)
    rows.click()
    expect(model).to_have_value("beta")
    expect(level).to_have_value("")
    expect(level).to_be_disabled()
    expect(prompt).to_have_value(instructions)
    expect(modal.locator("#worktree")).to_have_value("project")
    expect(modal.locator("[data-field=grant-type]")).to_have_count(3)
    require(posts == ["profile-options"] * 2, "Selecting saved or sent the profile")
    page.wait_for_timeout(650)
    case("profile-switch-model", "Switch to a model without reasoning choices",
         "Old effort cleared, profile instructions, worktree and grants preserved",
         model=model.input_value(), effort=level.input_value(), grants=modal.locator("[data-field=grant-type]").count())
    modal.locator("button[type=submit]").click()
    row = page.locator("aside article").filter(has_text="Model review")
    expect(row).to_contain_text("v1")
    row.locator('[data-action="profile.edit"]').click()
    expect(modal.locator("input#model")).to_have_value("beta")
    expect(toggle).to_have_count(0)
    expect(prompt).to_have_value(instructions)
    expect(level).to_have_value("")
    expect(modal.locator("#discover-local")).to_be_enabled()
    require(posts == ["profile-options"] * 2 + ["commands", "profile-detail", "profile-options"],
            "Unexpected save, discovery or provider request")
    case("profile-browser-reopen", "Save once and reopen the profile",
         "Exact model restored, no old search data, no implicit CLI lookup", requests=posts)


if __name__ == "__main__":
    main(exercise, "Search and choose a profile model", catalog_case="ok")
