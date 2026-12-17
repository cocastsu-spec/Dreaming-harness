"""Verify discoverable shell controls against real Rust/WASM on an isolated fixture."""
import json
import os
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from palette_duplicate_labels import seed


MISSION = "Inspect checked-in formatting β"
ONE = "Workspace fixture: first chat"
TWO = "Workspace fixture: second chat"
DRAFT = "Keep the unsent note 🦀"


def named(page, region, *labels):
    group = page.get_by_role("group", name=region, exact=True)
    expect(group).to_have_count(1)
    for label in labels:
        expect(group.get_by_role("button", name=label, exact=True)).to_be_visible()
    return group


def exercise(page, out):
    nav = page.locator("#project-nav")
    header = page.locator("#workspace-header")
    create = named(nav, "Create", "New chat", "New mission")
    navigate = named(nav, "Navigate", "Quick switch: search chats and missions", "Project actions")
    expect(nav.get_by_role("heading", name="Chats", exact=True)).to_have_count(1)
    expect(nav.get_by_role("heading", name="Missions", exact=True)).to_have_count(1)
    expect(nav.get_by_text("No chats yet", exact=True)).to_be_visible()
    expect(nav.get_by_text("No missions yet", exact=True)).to_be_visible()
    # Both pointer actions open real separate editors; neither starts a turn.
    create.get_by_role("button", name="New chat", exact=True).click()
    expect(page.locator("#message")).to_be_visible()
    create.get_by_role("button", name="New mission", exact=True).click()
    expect(page.locator("#objective")).to_be_visible()
    page.locator("#objective").fill(MISSION)
    page.get_by_role("button", name="Start mission", exact=True).click()
    expect(page.locator("#mission-workspace .objective")).to_have_text(MISSION)
    expect(nav.get_by_text("No missions yet", exact=True)).to_have_count(0)
    a = seed(page, ONE, ONE)
    b = seed(page, TWO, TWO)
    assert a != b
    expect(nav.get_by_text("No chats yet", exact=True)).to_have_count(0)
    expect(nav.get_by_role("heading", name="Chats", exact=True)).to_have_count(1)
    expect(nav.get_by_role("heading", name="Missions", exact=True)).to_have_count(1)

    def selected(title):
        expect(page.locator("#mission-title")).to_have_text(title)
        expect(nav.locator(".row[aria-current='true']")).to_have_count(1)
        expect(nav.locator(".row[aria-current='true']")).to_have_text(title)

    writes = []
    page.on("request", lambda req: writes.append(urlsplit(req.url).path) if req.method == "POST" else None)
    page.evaluate("window.savedShell = ['#project-nav','#workspace-header','#mission-list'].map(id=>document.querySelector(id))")
    selected(TWO)
    draft = page.locator("#message")
    draft.fill(DRAFT)
    draft.evaluate("e=>e.setSelectionRange(2,8,'backward')")
    nav.get_by_role("button", name=ONE, exact=True).click()
    selected(ONE)
    expect(page.locator("#chat-history .objective")).to_have_text(ONE)
    nav.get_by_role("button", name=TWO, exact=True).click()
    selected(TWO)
    expect(page.locator("#chat-history .objective")).to_have_text(TWO)
    expect(draft).to_have_value(DRAFT)
    assert draft.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]")==[2,8,"backward"]
    assert page.evaluate("savedShell.every(e=>e.isConnected)")
    page.screenshot(path=out/"workspace-wide.png",animations="disabled",mask=[page.locator("#project-title")])

    # Discover Quick switch without knowing the shortcut at compact width.
    for width,height,forced in ((690,460,"active"),(320,568,"none")):
        page.set_viewport_size({"width":width,"height":height})
        page.emulate_media(color_scheme="dark",forced_colors=forced,reduced_motion="reduce")
        go=header.locator("#quick-switch-header")
        expect(go).to_be_visible()
        assert go.evaluate("""e=>{
            const r=e.getBoundingClientRect(), at=document.elementFromPoint((r.left+r.right)/2,(r.top+r.bottom)/2);
            return r.top>=0 && r.left>=0 && r.right<=innerWidth && r.bottom<=innerHeight
                && r.width>=44 && r.height>=44 && e.contains(at);
        }"""), ("Quick switch hit outside compact toolbar",width)
        go.click()
        field=page.get_by_role("combobox",name="Filter actions, chats and missions")
        expect(field).to_be_focused()
        field.fill(ONE)
        page.locator("#matches [data-action='palette.chat']:visible").click()
        expect(page.locator("#mission-search")).to_have_count(0)
        expect(page.locator("#mission-title")).to_have_text(ONE)
        expect(page.locator("#chat-history .objective")).to_have_text(ONE)
        expect(draft).to_be_focused()
        assert page.evaluate("document.documentElement.scrollWidth<=innerWidth+1")
        page.screenshot(path=out/f"workspace-{width}.png",animations="disabled",mask=[page.locator("#project-title")])
        header.get_by_role("button",name="Toggle project list").click()
        expect(navigate.get_by_role("button",name="Project actions",exact=True)).to_be_visible()
        expect(page.locator("#mission-workspace[inert]")).to_have_count(1)
        page.keyboard.press("Escape")
        expect(header.get_by_role("button",name="Toggle project list")).to_be_focused()
    assert not writes,writes
    return [
        "Discoverable create/navigation groups; real pointer routes",
        "Exact chat and mission empty states and independent groups on readback",
        "Pointer chat switching retains current row, productive shell, draft and backward caret",
        "Compact header Quick switch reachable at 690 forced colors and 320, correct destination focus",
        "Mobile drawer stays inert/focus-safe and restores the opener; no POST from navigation",
    ]


if __name__=="__main__":
    args=options()
    fixture=Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-","_").startswith("process_loopback_")
    with tempfile.TemporaryDirectory(prefix="dreaming-shell-") as folder,sync_playwright() as pw:
        root=Path(folder)
        browser=pw.chromium.launch(executable_path=args.chromium,headless=True,chromium_sandbox=True,
                                    env=isolated(root),args=["--disable-background-networking"])
        try:
            with service(args,root,process_fixture=fixture) as (origin,token):
                page=browser.new_page(viewport={"width":1366,"height":768})
                errors=[]
                page.on("pageerror",lambda error:errors.append(error.name))
                connect(page,origin,token)
                cases=exercise(page,args.out)
                assert not errors,errors
            report=dict(revision=args.revision,browser=browser.version,server=digest(args.server),
                        wasm=digest(args.dist/"dreaming_web_bg.wasm"),css=digest(args.dist/"app.css"),
                        fixture=digest(fixture),checks=cases,windowsWebView2=False,liveProvider=False)
            (args.out/"cases.json").write_text(json.dumps(report,indent=2)+"\n")
        finally:
            browser.close()
