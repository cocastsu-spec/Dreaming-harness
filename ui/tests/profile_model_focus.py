"""One Profile keyboard regression; real paired app, synthetic catalog delivery.

Use the stock catalog_loopback "ok" fixture. Narrow its successful discovery
response to its existing beta row (no reasoning choices), preserving the
project/revision and all other fields. This is only a UI delivery fixture:
it does not qualify provider catalog cardinality, live inference or Windows.
"""
from urllib.parse import urlsplit

from playwright.sync_api import expect

from core_journey import main, require, visible


def exercise(page, origin, case):
    posts, narrowed = [], []
    api = origin.rstrip("/") + "/api/v1/profile-options"
    page.on("request", lambda r: posts.append(urlsplit(r.url).path)
            if r.method == "POST" else None)

    page.goto(origin, wait_until="domcontentloaded")
    page.locator("nav [data-action=profiles]").click()
    page.locator('aside [data-action="profile.create"]').click()
    modal = page.locator("#profile-editor")
    modal.locator("#new-id").fill("single-model-focus")
    modal.locator("#profile-name").fill("Single model keyboard check")
    prompt = modal.locator("#profile-prompt")
    instructions = "Review only this synthetic project."
    prompt.fill(instructions)
    modal.locator("[data-action=workspace-preset]").click()

    # Explicitly choose beta while the native ID field is editable, so the
    # discovery redraw produces a selected, locked singleton model select.
    native_id = modal.locator("input#model")
    expect(native_id).to_be_enabled()
    native_id.fill("beta")
    native_id.press("Tab")  # commit the ordinary input change by blurring
    discover = modal.locator("#discover-local")
    expect(discover).to_be_enabled()
    require(posts == ["/api/v1/profile-options"], "Unexpected implicit request")

    def singleton(route):
        request = route.request
        if request.method != "POST" or not request.post_data_json.get("discoverLocalCodex"):
            route.continue_()
            return
        # Forward the explicit discovery to the real local service. Modify
        # only the delivery of this known synthetic fixture response.
        response = route.fetch(max_redirects=0)
        require(response.status == 200, "Expected real fixture HTTP 200")
        data = response.json()
        query = request.post_data_json
        require(data["projectId"] == query["projectId"]
                and data["revision"] == query["expectedRevision"],
                "Discovery response scope mismatch")
        local = data["localCodex"]
        require("router" not in data and local["source"] == "codex-app-server"
                and local["status"] == "available",
                "Unexpected fixture source or status")
        require([m["id"] for m in local["models"]] == ["alpha", "beta"],
                "Expected exact stock fixture's two rows")
        beta = local["models"][1]
        require(beta["reasoning"] == [] and beta["defaultReasoning"] is None,
                "Expected beta with no reasoning choices")
        local["models"] = [beta]
        narrowed.append(True)
        route.fulfill(response=response, json=data)

    toggle = modal.locator("#profile-catalog-toggle")
    catalog = modal.locator("#profile-catalog")
    model = modal.locator("select#model")
    level = modal.locator("select#reasoning")
    row = modal.locator(".profile-model-choice")
    query = modal.get_by_role("searchbox", name="Search models")
    page.route(api, singleton)
    try:
        discover.click()
        expect(toggle).to_contain_text("Browse local Codex models · 1")
        expect(model).to_have_value("beta")
        expect(level).to_have_value("")
    finally:
        page.unroute(api, singleton)

    require(narrowed == [True], "Expected one narrowed fixture response")
    expect(model).to_be_disabled()
    expect(level).to_be_disabled()
    expect(model.locator("option")).to_have_count(1)
    expect(level.locator("option")).to_have_count(1)
    expect(prompt).to_have_value(instructions)
    expect(modal.locator("#worktree")).to_have_value("project")
    expect(modal.locator("[data-field=grant-type]")).to_have_count(3)
    expect(modal.locator("button[type=submit]")).to_be_enabled()
    require(posts == ["/api/v1/profile-options"] * 2, "Unexpected setup request")

    # Starting from the visible Browse control, tab through its real query
    # to the sole selected, actionable result. No DOM focus/event injection.
    toggle.click()
    expect(toggle).to_be_focused()
    expect(row).to_have_count(1)
    expect(row).to_have_attribute("data-id", "beta")
    expect(row).to_have_attribute("aria-pressed", "true")
    expect(row).to_contain_text("No reasoning levels listed")
    visible(query)
    page.keyboard.press("Tab")
    expect(query).to_be_focused()
    page.keyboard.press("Tab")
    expect(row).to_be_focused()
    visible(row)
    page.keyboard.press("Enter")
    expect(row).not_to_be_visible()
    expect(catalog).not_to_have_attribute("open", "")
    expect(toggle).to_be_focused()  # Focus regression: both selects are locked.
    expect(model).to_be_disabled()
    expect(level).to_be_disabled()
    expect(model).to_have_value("beta")
    expect(level).to_have_value("")

    # Use current keyboard focus; do not call locator.press(), which can
    # move focus and falsely hide the regression.
    page.keyboard.press("Enter")
    visible(query)
    expect(toggle).to_be_focused()
    expect(row).to_have_count(1)
    expect(row).to_have_attribute("data-id", "beta")
    expect(row).to_have_attribute("aria-pressed", "true")
    expect(model).to_have_value("beta")
    expect(level).to_have_value("")
    expect(prompt).to_have_value(instructions)
    expect(modal.locator("#profile-name")).to_have_value("Single model keyboard check")
    expect(modal.locator("#worktree")).to_have_value("project")
    expect(modal.locator("[data-field=grant-type]")).to_have_count(3)
    expect(modal.locator("button[type=submit]")).to_be_enabled()
    expect(modal).not_to_contain_text("PRIVATE-FIXTURE")
    expect(page.locator("#chat-list .row")).to_have_count(0)
    require(posts == ["/api/v1/profile-options"] * 2,
            "Activation saved, sent or requested an unexpected operation")
    case("profile-single-model-focus",
         "Open catalog, Tab to selected beta, Enter, then Enter again",
         "Locked model and effort stay unchanged; focus returns to Browse and keyboard reopens it",
         model=model.input_value(), effort=level.input_value(),
         focused=toggle.evaluate("el => document.activeElement === el"),
         requests=list(posts), deliveryFixture="stock metadata narrowed to beta")


if __name__ == "__main__":
    main(exercise, "Profile singleton keyboard focus", catalog_case="ok")
