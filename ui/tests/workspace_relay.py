"""Project actions with a real paired host and isolated Supervisor stdio.

Use browser.py options and DREAMING_SUPERVISOR_FIXTURE as in paired_relay.py.
Checks UI state and effects without a live model or native Windows.
"""
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from paired_relay import provider, send


def exercise(page, writes):
    launcher = page.locator("#project-actions")
    close = page.locator('[data-action="workspace.close"]')
    tasks = page.locator('[data-action="workspace.go"][data-id="tasks"]')
    warning = page.locator("#workspace-warning")
    send(page, "Review the worktree changes", "codex")
    launcher.click()
    page.locator('[data-action="workspace.go"][data-id="supervisor"]').click()
    provider_choice = page.locator("#relay-provider")
    expect(provider_choice).to_be_visible()
    page.on("request", lambda req: writes.append(req.method) if req.method != "GET" else None)

    # A changed checkbox blocks the new route. Ordinary untouched checkboxes
    # must not count as dirty just because they default to an implicit 'on'.
    check = page.locator("#observeTranscript")
    check.check()
    launcher.click()
    tasks.click()
    expect(warning).to_be_visible()
    close.click()
    expect(check).to_be_checked()
    check.uncheck()
    launcher.click()
    tasks.click()
    expect(page.locator("#detail-tab-tasks")).to_be_focused()
    assert not writes

    launcher.click()
    page.locator('[data-action="workspace.go"][data-id="supervisor"]').click()
    provider_choice.select_option("codex")
    model = page.locator("#relay-model")
    model.fill("fixture")
    launcher.click()
    tasks.click()
    expect(warning).to_be_visible()
    close.click()
    expect(model).to_have_value("fixture")
    assert not writes
    page.locator('form[data-action="relay.configure"] button').click()
    expect(page.locator("#relay")).to_have_attribute("data-generation", "1")
    assert writes == ["POST"]
    writes.clear()

    question = page.locator("#relay-question")
    question.fill("Do not send this question")
    launcher.click()
    expect(page.locator("#workspace-actions")).not_to_contain_text("Do not send this question")
    switch = page.locator('[data-action="workspace.go"][data-id="palette"]')
    switch.click()
    expect(warning).to_be_visible()
    close.click()
    expect(question).to_have_value("Do not send this question")
    question.fill("")
    launcher.click()
    switch.click()
    expect(page.locator("#search")).to_be_focused()
    assert not writes

    page.keyboard.press("Escape")
    expect(question).to_be_visible()
    question.fill("Private pointer and keyboard draft")
    detail_tasks = page.locator("#detail-tab-tasks")
    detail_supervisor = page.locator("#detail-tab-supervisor")
    detail_warning = page.locator("#detail-unsaved")
    keep = page.locator("#detail-keep")
    discard = page.locator("#detail-discard")

    detail_tasks.click()
    expect(detail_warning).to_be_visible()
    expect(keep).to_be_focused()
    expect(detail_supervisor).to_have_attribute("aria-pressed", "true")
    expect(question).to_have_value("Private pointer and keyboard draft")
    expect(detail_warning).not_to_contain_text("Private pointer and keyboard draft")
    keep.press("Enter")
    expect(detail_warning).to_be_hidden()
    expect(detail_supervisor).to_be_focused()
    expect(question).to_have_value("Private pointer and keyboard draft")

    detail_tasks.focus()
    page.keyboard.press("Space")
    expect(keep).to_be_focused()
    expect(question).to_have_value("Private pointer and keyboard draft")
    discard.dispatch_event("click")
    expect(detail_supervisor).to_have_attribute("aria-pressed", "true")
    expect(question).to_have_value("Private pointer and keyboard draft")
    discard.focus()
    page.keyboard.press("Enter")
    expect(detail_tasks).to_have_attribute("aria-pressed", "true")
    expect(detail_tasks).to_be_focused()
    detail_supervisor.click()
    expect(question).to_have_value("")

    question.fill("Another private draft")
    detail_supervisor.click()
    expect(question).to_have_value("Another private draft")
    expect(detail_warning).to_be_hidden()
    page.locator("main header [data-action=supervisor]").click()
    expect(question).to_have_value("Another private draft")

    page.locator("#nav-cockpit").click()
    expect(keep).to_be_focused()
    expect(question).to_have_value("Another private draft")
    keep.click()

    page.locator("#toggle-inspector").click()
    expect(keep).to_be_focused()
    expect(discard).to_have_text("Discard and close Details")
    expect(question).to_have_value("Another private draft")
    page.keyboard.press("Escape")
    expect(detail_warning).to_be_hidden()
    expect(detail_supervisor).to_be_focused()
    page.keyboard.press("Escape")
    expect(keep).to_be_focused()
    expect(question).to_have_value("Another private draft")
    discard.click()
    expect(page.locator("#inspector")).to_have_count(0)
    expect(page.locator("#toggle-inspector")).to_be_focused()
    page.locator("#toggle-inspector").click()
    expect(question).to_have_value("")
    assert not writes


def main():
    args = options()
    fixture = provider("supervisor")
    errors, writes = [], []
    with TemporaryDirectory(prefix="workspace-relay-") as temp, sync_playwright() as pw:
        root = Path(temp)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                     chromium_sandbox=True, args=["--disable-background-networking"],
                                     env=isolated(root))
        try:
            with service(args, root, process_fixture=fixture, peer=fixture) as (origin, token):
                page = browser.new_page(viewport={"width": 1380, "height": 780})
                page.on("pageerror", lambda err: errors.append(err.name))
                connect(page, origin, token)
                exercise(page, writes)
                assert not errors, errors
                report = dict(candidate=args.revision, server=digest(args.server),
                              wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                              css=digest(args.dist / "app.css"), fixture=digest(fixture),
                              driver=digest(Path(__file__)), browser=browser.version,
                              checks=["unsaved permission change preserved", "revert restores Tasks",
                                      "unsaved model preserved", "private Supervisor question preserved",
                                      "clear draft restores quick switch",
                                      "direct tab pointer preserves Supervisor draft",
                                      "keyboard Keep editing restores focus",
                                      "direct tab keyboard preserves Supervisor draft",
                                      "synthetic Discard leaves private draft untouched",
                                      "trusted Discard switches without sending or retaining draft",
                                      "reselecting active Supervisor from tab or header does not redraw",
                                      "rail Cockpit keeps private draft",
                                      "Details toggle and Escape guard unsent draft",
                                      "Escape on the inline alert keeps draft",
                                      "trusted Discard close does not send or retain draft"],
                              errors=errors, unrequestedWrites=writes)
                (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
