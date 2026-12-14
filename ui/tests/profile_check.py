"""A paired browser shows the real host's check without stealing focus or scroll."""
from playwright.sync_api import expect

from core_journey import main, require


def exercise(page, origin, case):
    # Seed enough saved profiles to put a real trigger just above the fold.
    api = page.context.request
    base = origin.rstrip("/") + "/api/v1/"
    state = api.get(base + "workspace").json()
    profile = dict(role="engineer", runtime="codex", provider_instance="codex",
                   model="fixture", reasoning="high", system_prompt="Synthetic instructions",
                   mode="ask", environment="project", worktree="mission",
                   supervisor_default=False, skills=[],
                   grants=[dict(capability="read", resource="tracked:src/lib.rs")])
    for i in range(7):
        payload = dict(id=f"sample{i}", name=f"Sample {i}", profileVersion=0, profile=profile)
        command = dict(action="profile.create", requestId=f"create{i}", payload=payload,
                       expectedRevision=state["revision"], projectId=state["projectId"])
        reply = api.post(base + "commands", headers={"Origin": origin.rstrip("/")}, data=command)
        require(reply.status == 200, f"Cannot seed profile: {reply.status}")
        state = reply.json()

    page.goto(origin, wait_until="domcontentloaded")
    page.locator("nav [data-action=profiles]").click()
    pane = page.locator("#detail-content")

    def check(i, move_away=False):
        row = pane.locator("article.profile-row").filter(has_text=f"Sample {i}")
        button = row.locator('[data-action="profile.check-desktop"]')
        status = row.locator(".desktop-check [role=status]")
        button.evaluate("""el => {
            const pane = document.getElementById("detail-content");
            pane.scrollTop += el.getBoundingClientRect().bottom
                - pane.getBoundingClientRect().bottom + 3;
        }""")
        expect(button).to_be_in_viewport(ratio=1)
        if move_away:
            # Delay only delivery of an actual reply, never substitute a response.
            def scroll_before_delivery(route):
                response = route.fetch()
                pane.evaluate("el => el.scrollTop = 0")
                route.fulfill(response=response)

            page.route("**/api/v1/profile-options", scroll_before_delivery, times=1)
        button.click()
        expect(status).to_contain_text("environment and worktree")
        expect(button).to_be_focused()
        if move_away:
            require(pane.evaluate("el => el.scrollTop") == 0, "Late reply stole scroll")
            case("check-scroll", "Scroll away during check", "No automatic scroll back")
        else:
            expect(status).to_be_in_viewport(ratio=1)
            expect(button).to_be_in_viewport(ratio=1)
            case(f"check-{i}", "Check a saved profile at the fold",
                 "Both initiating button and explanation in view", viewport=page.viewport_size,
                 message=status.inner_text())

    check(3)
    check(4, move_away=True)
    page.set_viewport_size({"width": 375, "height": 667})
    check(2)
    require(api.get(base + "workspace").json()["revision"] == state["revision"],
            "Checking a saved profile mutated the project")
    require(api.get(base + "chat").json()["threads"] == [], "A check started a conversation")


if __name__ == "__main__":
    main(exercise, scope="6.7.3, 6.7.7")
