"""Check that a keyboard jump shows its destination in a long mixed rail."""
import json
import os
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def run(page):
    keys = page.keyboard
    rail = page.locator("#mission-list")
    selected = rail.locator('.row[aria-current="true"]')
    names = [f"Review thread {n:02}" for n in range(12)]
    mission = "Check branch status β"
    page.locator("#objective").fill(mission)
    keys.press("Control+Enter")
    expect(page.locator("main .objective")).to_have_text(mission)
    for i, name in enumerate(names):
        keys.press("Alt+c")
        page.locator("#chat-provider").select_option("claude")
        page.locator("#chat-model").fill("fixture")
        page.locator("#message").fill(name)
        keys.press("Control+Enter")
        expect(page.locator(".chat-state .status")).to_have_text("completed")
        expect(page.locator("#chat-list .row")).to_have_count(i + 1)
    commands = []
    page.on("request", lambda req: commands.append(req.method) if req.method == "POST" else None)

    def snapshot():
        return rail.evaluate("""list => {
          const item = list.querySelector('[aria-current=true]');
          const r = item.getBoundingClientRect(), b = list.getBoundingClientRect();
          return {offset:list.scrollTop, height:list.clientHeight, content:list.scrollHeight,
                  visible:r.top>=b.top-1 && r.bottom<=b.bottom+1,
                  retained:window.before.every(el=>el.isConnected)};
        }""")

    def jump(name):
        keys.press("Control+k")
        page.locator("#search").fill(name)
        expect(page.locator("#matches button:visible")).to_have_count(1)
        keys.press("Enter")
        expect(page.locator("#mission-search")).to_have_count(0)
        expect(selected).to_have_attribute("title", name)
        expect(page.locator("#mission-title")).to_have_text(name)
        if name == mission:
            expect(page.locator("#feed")).to_be_focused()
            expect(page.locator("main .objective")).to_have_text(name)
            expect(page.locator("#chat-history")).to_have_count(0)
        else:
            expect(page.locator("#message")).to_be_focused()
            expect(page.locator(".chat-state .status")).to_have_text("completed")
            expect(page.locator("#chat-history .objective")).to_have_text(name)

    page.evaluate("""() => { window.before=['nav','header','#mission-list'].map(k=>document.querySelector(k)) }""")
    initial = snapshot()
    assert initial["visible"] and initial["content"] > initial["height"] * 2
    jump(names[0])
    offscreen = snapshot()
    rail.evaluate("el => { el.scrollTop=el.scrollHeight }")
    page.locator("#message").fill("Keep my unsent draft")
    page.locator("#message").evaluate("el=>el.setSelectionRange(5,10,'backward')")
    anchor = snapshot()
    jump(mission)
    switch = snapshot()
    jump(names[0])
    back = snapshot()
    expect(page.locator("#message")).to_have_value("Keep my unsent draft")
    assert page.locator("#message").evaluate(
        "el=>[el.selectionStart,el.selectionEnd,el.selectionDirection]") == [5, 10, 'backward']
    # A stale target in the rail must trigger a complete render, not a hybrid.
    page.locator('#mission-row-0').evaluate('el => el.remove()')
    jump(mission)
    fallback = snapshot()
    # Deliberately duplicate a chat row only in this browser. Navigation
    # must repair it before putting focus back in the composer.
    page.locator("#chat-list .row").last.evaluate("e => e.after(e.cloneNode(true))")
    expect(page.locator("#chat-list .row")).to_have_count(13)
    jump(names[0])
    expect(page.locator("#chat-list .row")).to_have_count(12)
    repaired = snapshot()
    assert not commands
    return dict(initial=initial, offscreen=offscreen, anchor=anchor, switch=switch,
                back=back, fallback=fallback, repaired=repaired)


if __name__ == "__main__":
    args = options()
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-", "_").startswith("process_loopback_")
    with tempfile.TemporaryDirectory(prefix="switch-rail-") as folder, sync_playwright() as pw:
        root = Path(folder)
        with service(args, root, process_fixture=fixture) as (origin, token):
            browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                         args=["--disable-background-networking"], env=isolated(root))
            page = browser.new_page(viewport={"width": 1220, "height": 560})
            errors = []
            page.on("pageerror", lambda err: errors.append(err.name))
            connect(page, origin, token)
            positions = run(page)
            browser.close()
        doc = dict(candidate=args.revision, profile=args.profile, server=digest(args.server),
                   wasm=digest(args.dist / "dreaming_web_bg.wasm"), fixture=digest(fixture),
                   browser=browser.version, nativeModel=False, positions=positions)
        (args.out / "rail.json").write_text(json.dumps(doc, indent=2) + "\n")
        print(positions)
        assert not errors and all(p["visible"] for p in positions.values())
        for key in ("switch", "back"):
            assert positions[key]["retained"] and positions[key]["offset"] == positions["anchor"]["offset"]
        assert not positions["fallback"]["retained"]
