"""Same-scope Worktree registration comparison with real Git and WASM.

The app only uses its existing read operation. The test independently
updates a disposable Git repository. A separate paired tab supplies the
real revision that retires a held list.
"""
import json
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from worktree_cleanup_preview import Fixture, open_manager
from worktree_filter import settle
from worktrees_manager import is_api


INVENTORY = "**/api/v1/worktree-inventory"


def refresh(page, modal, expected=200):
    with page.expect_response(is_api("worktree-inventory")) as reply:
        modal.locator("#worktree-refresh").click()
    assert reply.value.status == expected
    return reply.value


def git_snapshot(f):
    return (
        f.git("worktree", "list", "--porcelain", "-z"),
        f.git("rev-parse", "HEAD"),
        f.git("status", "--porcelain=v1"),
        (f.project / "tracked.rs").read_bytes(),
    )


def run(page, f, origin, out, cases):
    f.setup()
    before_head = f.git("rev-parse", "HEAD")
    variant = "topic/new-β"
    old_directory = f.root / "private-detached-old"
    kept_directory = f.root / "private-detached-kept"
    locked_directory = f.root / "external-unverified"
    f.git("worktree", "add", "-q", "--detach", str(old_directory), before_head)
    f.git("worktree", "add", "-q", "--detach", str(kept_directory), before_head)
    normal = git_snapshot(f)
    modal, baseline = open_manager(page)
    surface = modal.locator("#worktree-observed-changes")
    status = modal.locator("#worktree-status")
    summary = surface.locator("summary")
    expect(surface).to_contain_text("Refresh worktrees to compare")
    expect(summary).to_have_count(0)
    first = refresh(page, modal)
    expect(surface).to_have_text("No registration changes since the previous list.")
    assert first.json()["inventory"] == baseline
    assert git_snapshot(f) == normal
    cases.append(dict(id="initial-and-noop", observed="Exact unchanged Git registrations and bytes"))

    # Changes come from a different local Git client, never from this view.
    unrelated_path = f.root / "entirely-private-dir"
    f.git("worktree", "remove", str(old_directory))
    f.git("worktree", "lock", str(locked_directory))
    f.git("worktree", "add", "-qb", variant, str(unrelated_path), before_head)
    (f.project / "tracked.rs").write_bytes(b"New approved fixture HEAD.\n")
    f.git("commit", "-qam", "Independent fixture commit")
    after_head = f.git("rev-parse", "HEAD")
    changed = git_snapshot(f)
    assert after_head != before_head
    request = refresh(page, modal).request
    assert set(request.post_data_json) == {"projectId", "expectedRevision"}
    expect(summary).to_have_text("Changes since the previous list · 4")
    page.set_viewport_size({"width": 320, "height": 650})
    page.emulate_media(forced_colors="active", reduced_motion="reduce")
    summary.scroll_into_view_if_needed()
    assert summary.evaluate("""e=>{
        const b=e.getBoundingClientRect(), top=e.closest('dialog').querySelector('.title').getBoundingClientRect();
        return b.x>=0 && b.right<=innerWidth && b.top>=top.bottom-1 && e.contains(document.elementFromPoint(b.x+b.width/2,b.y+b.height/2));
    }""")
    summary.click()
    rows = surface.get_by_role("list",name="Worktree registration changes").get_by_role("listitem")
    expect(rows).to_have_count(4)
    primary = rows.filter(has_text="Primary")
    expect(primary).to_contain_text("Updated")
    expect(primary.get_by_label("Commit "+before_head,exact=True)).to_have_count(1)
    expect(primary.get_by_label("Commit "+after_head,exact=True)).to_have_count(1)
    linked = rows.filter(has_text="profile-9876543210abcdef")
    expect(linked).to_contain_text("Locked")
    appeared = rows.filter(has_text=variant)
    expect(appeared).to_contain_text("Newly listed")
    retired = rows.filter(has_text="No longer listed")
    expect(retired).to_contain_text("Detached HEAD")
    assert "Deleted" not in retired.inner_text()
    assert kept_directory in f.listed() and old_directory not in f.listed()
    expect(surface).to_contain_text("Files and commit ancestry were not compared")
    for private in (str(f.root), old_directory.name, kept_directory.name, unrelated_path.name):
        assert private not in modal.inner_text()
    assert modal.evaluate("e=>e.scrollWidth===e.clientWidth")
    page.screenshot(path=out/"worktrees-observed-320.png")
    assert git_snapshot(f) == changed
    cases.append(dict(id="external-git-delta", updated=2,newlyListed=1,noLongerListed=1,
                      sameHeadDetachedNotMerged=True, authorizedReads=1, writeCalls=0, viewport=[320,650]))

    search = modal.get_by_role("searchbox",name="Find worktrees")
    search.fill("filter says nothing matches")
    expect(modal.locator("#worktree-match-count")).to_have_text("Showing 0 of 4 checkouts")
    expect(summary).to_have_text("Changes since the previous list · 4")
    expect(rows).to_have_count(4)
    modal.get_by_role("button",name="Clear filters").click()
    page.set_viewport_size({"width":1280,"height":800})
    page.emulate_media(forced_colors="none")
    cases.append(dict(id="filters-do-not-change-comparison", items=4))

    # A bounded transport fault supplies no "successful" rows. A later
    # valid inventory becomes a fresh baseline, not a stale comparison.
    page.route(INVENTORY,lambda route:route.fulfill(status=503,body=""))
    refresh(page,modal,503)
    expect(status).to_contain_text("inventory unavailable")
    expect(summary).to_have_count(0)
    expect(surface).to_be_hidden()
    page.unroute(INVENTORY)
    refresh(page,modal)
    expect(surface).to_contain_text("Refresh worktrees to compare")
    expect(summary).to_have_count(0)
    refresh(page,modal)
    expect(surface).to_contain_text("No registration changes")
    assert git_snapshot(f) == changed
    cases.append(dict(id="failed-refresh-discards-baseline", failure=503, oldRowsExposed=False))

    # Pause an actual old Rust response at Chromium's response boundary.
    # The other paired tab sets up a real newer workspace revision before
    # the old list is delivered. No local Git bytes or UI scope are mocked.
    exact_url=origin.rstrip("/")+"/api/v1/worktree-inventory"
    cdp=page.context.new_cdp_session(page)
    pending=[]
    peer=page.context.new_page()
    try:
        cdp.on("Fetch.requestPaused",lambda event:pending.append(event["requestId"]))
        cdp.send("Fetch.enable",{"patterns":[{"urlPattern":exact_url,"requestStage":"Response"}]})
        modal.locator("#worktree-refresh").click()
        settle(page,lambda:len(pending)==1)
        expect(surface).to_be_hidden()
        peer.goto(origin,wait_until="domcontentloaded")
        peer.locator("#objective").fill("Independent next workspace revision")
        peer.keyboard.press("Control+Enter")
        expect(peer.locator("main .status").first).to_have_text("planning")
        expect(status).to_contain_text("Workspace changed")
        with page.expect_response(is_api("worktree-inventory")):
            cdp.send("Fetch.continueResponse",{"requestId":pending.pop()})
        expect(surface).to_be_hidden()
        expect(modal.locator("#worktree-inventory .worktree-row")).to_have_count(0)
        expect(modal.locator("#worktree-refresh")).to_be_disabled()
        expect(modal.locator("#worktree-close")).to_be_focused()
        assert git_snapshot(f) == changed
    finally:
        cdp.send("Fetch.disable")
        cdp.detach()
        peer.close()
    cases.append(dict(id="held-old-inventory-does-not-cross-workspace-revision",
                      formerRevision=True, actualPeerAdvance=True, oldRowsExposed=False))


if __name__=="__main__":
    args=options()
    report=dict(candidate=args.revision,server=digest(args.server),wasm=digest(args.dist/"dreaming_web_bg.wasm"),
                scope="Linux Chromium plus ordinary local Git in a disposable project",
                cases=[],complete=False)
    with tempfile.TemporaryDirectory(prefix="worktree-observations-") as tmp,sync_playwright() as pw:
        f=Fixture(Path(tmp))
        browser=pw.chromium.launch(executable_path=args.chromium,headless=True,chromium_sandbox=True,
                    env=isolated(f.root),args=["--disable-background-networking"])
        report["browser"]=browser.version
        try:
            with service(args,f.root) as (origin,code):
                context=browser.new_context(viewport={"width":1280,"height":800})
                page=context.new_page()
                connect(page,origin,code)
                writes=[]
                page.on("request",lambda req:writes.append(req.url) if is_api("worktrees")(req) else None)
                run(page,f,origin,args.out,report["cases"])
                assert writes == [],writes
                report["complete"]=True
        finally:
            browser.close()
            (args.out/"cases.json").write_text(json.dumps(report,indent=2)+"\n")
    print(f"Worktree registration comparisons: {len(report['cases'])}/5")
