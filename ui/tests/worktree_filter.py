"""Read-only filter in actual paired Rust/WASM with disposable local Git."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from settings_layout import hit_focus
from stop_race import settle
from worktrees_manager import is_api


def exercise(page, origin, root):
    project = root / "Dreaming demo β"
    checks = []

    def hold_for_viewer():
        if os.environ.get("DREAMING_WORKTREE_FILTER_VIDEO"):
            page.wait_for_timeout(900)

    def git(*args):
        return subprocess.check_output(
            ["git", "--no-optional-locks", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", *args],
            cwd=project, env=isolated(root), text=True,
        ).strip()

    tracked = project / "tracked.rs"
    tracked.write_bytes(b"branching baseline\n")
    git("add", "--", "tracked.rs")
    git("commit", "-qm", "Fixture checkout base")
    base = git("rev-parse", "HEAD")
    git("branch", "-m", "main-fixture")
    git("branch", "branch-without-checkout")
    tracked.write_bytes(b"new primary only\n")
    git("commit", "-qam", "Advance primary separately")
    git("worktree", "add", "-qb", "ZULU/Review", str(root / "private-zulu-directory"), base)
    git("worktree", "add", "-qb", "alpha-feature", str(root / "private-alpha-directory"), base)
    git("worktree", "add", "-q", "--detach", str(root / "private-detached-directory"), base)
    locked = root / "private-locked-directory"
    git("worktree", "add", "-qb", "review-β", str(locked), base)
    git("worktree", "lock", "--reason", "private fixture note", str(locked))
    missing = root / "private-missing-directory"
    git("worktree", "add", "-qb", "fixture-stale", str(missing), base)
    missing.rename(root / "moved-fixture-only")
    tracked.write_bytes(b"preserve local draft\n")

    def snapshot():
        return (git("worktree", "list", "--porcelain"), git("show-ref"),
                git("status", "--porcelain"), (project / ".git/index").read_bytes(), tracked.read_bytes())

    before = snapshot()
    expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
    launcher = page.locator("#project-actions")
    panel = page.locator("#worktree-manager")

    def open_manager():
        launcher.click()
        with page.expect_response(is_api("worktree-inventory")) as response:
            page.locator('#workspace-actions [data-id="worktree-manager"]').click()
        assert response.value.status == 200
        assert set(response.value.request.post_data_json) == {"projectId", "expectedRevision"}
        return response.value.json()["inventory"]

    original = open_manager()
    match_count = panel.locator("#worktree-match-count")
    search = panel.get_by_role("searchbox", name="Find worktrees")
    category = panel.get_by_label("Status", exact=True)
    clear = panel.get_by_role("button", name="Clear filters", exact=True)
    rows = panel.locator(".worktree-row bdi")
    expect(match_count).to_have_text("Showing 6 of 6 checkouts")
    expect(rows).to_have_text(["main-fixture", "alpha-feature", "ZULU/Review",
                               "Detached HEAD", "review-β", "fixture-stale"])
    assert panel.locator(".worktree-group").evaluate_all(
        "items => items.map(e => e.getAttribute('aria-label'))") == [
            "Linked branches", "Detached checkouts", "Locked checkouts", "Missing or stale checkouts"]
    checks.append("Sorted real ordinary/detached/locked/stale groups and primary count")
    hold_for_viewer()

    writes, reads = [], []
    page.on("request", lambda r: writes.append(r.post_data_json) if is_api("worktrees")(r) else None)
    page.on("request", lambda r: reads.append(r.post_data_json) if is_api("worktree-inventory")(r) else None)
    for _ in range(4):
        page.keyboard.press("Tab")
    hit_focus(page, "#worktree-filter")
    page.keyboard.insert_text("REVIEW-Β")
    expect(search).to_be_focused()
    expect(rows).to_have_text(["review-β"])
    expect(match_count).to_have_text("Showing 1 of 6 checkouts")
    checks.append("Visible accessible search matches Unicode case, retains input focus and gives 1/6 result")
    hold_for_viewer()

    search.fill(base)
    expect(match_count).to_have_text("Showing 5 of 6 checkouts")
    search.fill("branch-without-checkout")
    expect(match_count).to_have_text("Showing 0 of 6 checkouts")
    expect(panel.get_by_text("No worktrees match.", exact=False)).to_be_visible()
    search.fill("private-locked-directory")
    expect(match_count).to_have_text("Showing 0 of 6 checkouts")
    hold_for_viewer()
    assert reads == [] and writes == [] and snapshot() == before
    checks.append("Exact SHA and empty-state search only filter registered rows; no requests or Git changes")

    search.fill("")
    category.select_option("locked")
    expect(rows).to_have_text(["review-β"])
    search.fill("unrelated")
    expect(rows).to_have_count(0)
    clear.click()
    expect(search).to_be_focused()
    expect(search).to_have_value("")
    expect(category).to_have_value("all")
    expect(match_count).to_have_text("Showing 6 of 6 checkouts")
    category.select_option("stale")
    expect(rows).to_have_text(["fixture-stale"])
    checks.append("Status composes with search; Clear restores both criteria and keyboard focus")
    hold_for_viewer()

    # Filters do not become base-selection filters. The nonregistered branch
    # remains the selected exact old OID until explicit Cancel.
    with page.expect_response(is_api("worktree-inventory")) as refreshed:
        panel.locator("#worktree-refresh").click()
    assert refreshed.value.status == 200
    assert set(reads[-1]) == {"projectId", "expectedRevision"}
    expect(category).to_have_value("stale")
    expect(rows).to_have_text(["fixture-stale"])
    panel.locator("#worktree-create").click()
    branch = next(item for item in original["localBases"]["branches"]
                  if item["label"] == "branch-without-checkout")
    panel.locator("#worktree-base-ref").select_option(branch["id"])
    expect(panel.locator("#worktree-base")).to_contain_text(base)
    hold_for_viewer()
    expect(search).to_be_disabled()
    expect(category).to_be_disabled()
    panel.locator("#worktree-cancel").click()
    expect(category).to_have_value("stale")
    expect(rows).to_have_text(["fixture-stale"])
    assert len(reads) == 1 and writes == [] and snapshot() == before
    checks.append("Read Refresh preserves the filter; normal base selector and approved SHA stay independent")

    page.set_viewport_size({"width": 320, "height": 568})
    page.emulate_media(reduced_motion="reduce", forced_colors="active")
    clear.click()
    hit_focus(page, "#worktree-filter")
    page.keyboard.press("Tab")
    hit_focus(page, "#worktree-status-filter")
    assert panel.evaluate("""d => d.scrollWidth === d.clientWidth &&
        ['#worktree-filter','#worktree-status-filter','#worktree-filter-clear'].every(id => {
            const { left, right } = d.querySelector(id).getBoundingClientRect();
            return left >= 0 && right <= innerWidth;
        })""")
    for marker in ("private-locked-directory", "private-missing-directory", "private fixture note", str(root)):
        assert marker not in panel.inner_text()
    checks.append("320px constrained forced-colors filter controls fit and can be reached without private path text")

    page.set_viewport_size({"width": 1280, "height": 800})
    search.fill("review")
    panel.get_by_role("button", name="Close", exact=True).click()
    expect(panel).to_have_count(0)
    expect(launcher).to_be_focused()
    # An ordinary detached primary remains in the Primary group but must also
    # match the user-facing Detached HEAD selector, just as text search does.
    git("switch", "--detach", "-q", "HEAD")
    assert "detached" in git("worktree", "list", "--porcelain").split("\n\n", 1)[0].splitlines()
    before = snapshot()
    open_manager()
    expect(search).to_have_value("")
    expect(category).to_have_value("all")
    expect(match_count).to_have_text("Showing 6 of 6 checkouts")
    checks.append("Close and reopen forget local filter, preserving launcher focus")
    reads_before = tuple(reads)
    search.fill("Detached HEAD")
    expect(match_count).to_have_text("Showing 2 of 6 checkouts")
    search.fill("")
    category.select_option("detached")
    expect(match_count).to_have_text("Showing 2 of 6 checkouts")
    expect(panel.locator('section[aria-labelledby="worktree-primary"] .worktree-row bdi')).to_have_text("Detached HEAD")
    expect(panel.locator('section[aria-labelledby="worktree-linked"] .worktree-row bdi')).to_have_text("Detached HEAD")
    clear.click()
    assert tuple(reads) == reads_before and writes == [] and snapshot() == before
    checks.append("Detached HEAD status includes detached primary and linked rows without a Git operation")

    # The independent peer changes a real workspace revision (not Git). Test
    # both a delayed read and a spontaneous retirement while search owns focus.
    direct = bool(os.environ.get("DREAMING_WORKTREE_DIRECT_PEER"))
    if direct:
        panel.locator("#worktree-create").click()
        panel.locator("#worktree-base-ref").select_option(branch["id"])
        expect(panel.locator("#worktree-base")).to_contain_text(base)
        panel.locator("#worktree-cancel").click()
    search.fill("review")
    expect(search).to_be_focused()
    if direct:
        page.set_viewport_size({"width": 320, "height": 568})
        hit_focus(page, "#worktree-filter")
    before_peer = tuple(reads)
    api = origin.rstrip("/") + "/api/v1/worktree-inventory"
    session = page.context.new_cdp_session(page) if not direct else None
    held = []
    peer = page.context.new_page()
    try:
        if session is not None:
            session.on("Fetch.requestPaused", lambda e: held.append(e["requestId"]))
            session.send("Fetch.enable", {"patterns": [{"urlPattern": api, "requestStage": "Response"}]})
            panel.locator("#worktree-refresh").click()
            settle(page, lambda: len(held) == 1)
            expect(search).to_be_disabled()
            expect(rows).to_have_count(0)
        else:
            expect(search).to_be_focused()
        peer.goto(origin, wait_until="domcontentloaded")
        peer.locator("#objective").fill("Local peer revision control")
        peer.keyboard.press("Control+Enter")
        expect(peer.locator("main .status").first).to_have_text("planning")
        expect(panel.locator("#worktree-status")).to_contain_text("Workspace changed")
        if session is not None:
            session.send("Fetch.continueResponse", {"requestId": held.pop()})
        expect(search).to_have_value("")
        expect(search).to_be_disabled()
        expect(category).to_be_disabled()
        expect(match_count).to_have_text("")
        expect(rows).to_have_count(0)
        assert writes == [] and snapshot() == before
        if direct:
            assert tuple(reads) == before_peer
            expect(panel.locator("#worktree-confirm")).to_be_hidden()
            focused = page.evaluate("() => ({id:document.activeElement.id, tag:document.activeElement.tagName})")
            assert focused["id"] == "worktree-close", focused
            hit_focus(page, "#worktree-close")
            expect(panel.locator("#worktree-base-ref")).to_have_count(0)
            expect(panel.locator("#worktree-base")).to_have_text("")
    finally:
        peer.close()
        if session is not None:
            session.send("Fetch.disable")
            session.detach()
    checks.append("Direct peer revision retires focused search at 320px and restores visible Close without requests or stale base"
                  if direct else "Real peer revision clears old scope and delayed report; every filter/cancel action leaves Git untouched")
    return checks


if __name__ == "__main__":
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-worktree-filter-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     env=isolated(root), args=["--disable-background-networking"])
        try:
            with service(args, root) as (origin, code):
                login = browser.new_context()
                connect(login.new_page(), origin, code)
                clip = ({"record_video_dir": args.out / "raw",
                         "record_video_size": {"width": 1280, "height": 800}}
                        if os.environ.get("DREAMING_WORKTREE_FILTER_VIDEO") else {})
                context = browser.new_context(storage_state=login.storage_state(),
                                              viewport={"width": 1280, "height": 800}, **clip)
                login.close()
                page = context.new_page()
                errors = []
                page.on("pageerror", lambda e: errors.append(e.name))
                page.goto(origin, wait_until="domcontentloaded")
                checks = exercise(page, origin, root)
                assert not errors, errors
                video = page.video
                context.close()
                if video is not None:
                    video.save_as(args.out / "journey.webm")
                    video.delete()
            report = dict(candidate=args.revision, profile=args.profile, browser=browser.version,
                          server=digest(args.server), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                          css=digest(args.dist / "app.css"), checks=checks,
                          scope="Paired Linux Chromium and disposable Git. No Windows or Git write in filter.")
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        finally:
            browser.close()
