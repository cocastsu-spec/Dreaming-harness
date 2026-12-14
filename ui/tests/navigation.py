"""Local planning only. Real loopback, keyboard and selection tests in Chromium."""
import json
import tempfile
from pathlib import Path
from unicodedata import normalize

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def visible_within(row, container):
    bounds = container.bounding_box()
    item = row.bounding_box()
    assert bounds and item
    assert bounds["y"] <= item["y"] <= bounds["y"] + bounds["height"] - item["height"] + 1


def switcher_layout(page):
    close = page.locator('[aria-label="Close search"]')
    assert close.evaluate("""el => {
        const range = document.createRange();
        range.selectNodeContents(el);
        return range.getClientRects().length === 1 && el.scrollWidth <= el.clientWidth;
    }""")
    assert page.locator("#mission-search").evaluate("el => el.scrollWidth <= el.clientWidth")


def exercise(p, out):
    nav = p.locator("nav")
    rows = nav.locator(".row")
    selected = nav.locator('[aria-current="true"].row')
    rail = nav.locator(".rail")
    heading = nav.locator("summary")
    target = p.locator("#objective")
    search = p.locator("#search")
    matches = p.locator("#matches")
    active = matches.locator('[aria-selected="true"]')
    expect(rows).to_have_count(0)
    expect(rail.locator("p")).to_be_visible()
    for _ in range(150):
        if p.evaluate("performance.getEntriesByName('dreaming:chat-readback').length"):
            break
        p.wait_for_timeout(20)
    else:
        raise AssertionError("First chat read did not finish")
    nav.locator('[data-action="palette"]').click()
    expect(search).to_be_focused()
    expect(p.locator("#no-matches")).not_to_be_visible()
    expect(active).to_have_attribute("title", "New chat")
    assert search.get_attribute("aria-activedescendant") == active.get_attribute("id")
    p.locator('[aria-label="Close search"]').click()
    expect(nav.locator('[data-action="palette"]')).to_be_focused()
    # Keep both core actions accessible without reopening the desktop rail.
    toggle = p.locator("#toggle-rail")
    toggle.click()
    expect(nav).not_to_be_visible()
    quick = p.locator('header [data-action="palette"]')
    quick.click()
    expect(search).to_be_focused()
    expect(p.locator("#mission-search")).to_have_accessible_name("Actions")
    p.keyboard.press("Escape")
    expect(quick).to_be_focused()
    # A menu opened on a desktop can lose its launcher when the WebView
    # changes width. Escape must leave a keyboard route back to search.
    wide = p.viewport_size
    for launcher in (quick, nav.locator(".find")):
        launcher.click()
        expect(search).to_be_focused()
        p.set_viewport_size({"width": 320, "height": 568})
        expect(launcher).not_to_be_visible()
        p.keyboard.press("Escape")
        expect(p.locator("#toggle-nav")).to_be_focused(timeout=1000)
        p.set_viewport_size(wide)
        toggle.click()
    p.locator('header [data-action="new"]').click()
    expect(target).to_be_focused()
    toggle.click()
    heading.focus()
    p.keyboard.press("Enter")
    expect(rail).not_to_be_visible()
    p.keyboard.press("Space")
    expect(rail).to_be_visible()
    titles = ["Kiểm thử cửa sổ Tauri", "Kiểm thử cửa số Tauri", normalize("NFD", "Kiểm thử bàn phím")]
    for i in range(15):
        objective = f"Review {i:02} · Dự án β <safe> local release readiness"
        if i < len(titles):
            objective += " · " + titles[i]
        if i:
            p.keyboard.press("Alt+n")
        target.fill(objective)
        p.keyboard.press("Control+Enter")
        expect(p.locator("main .objective")).to_have_text(objective)
        expect(rows).to_have_count(i + 1)
        if i % 2 == 0:
            p.locator('[data-action="stop"]').click()
            expect(p.locator("main .status").first).to_have_text("stopped")
    # Only the search key is canonicalized: distinguish tone marks and keep
    # both the exact title and original mission ID across keyboard selection.
    for title in titles:
        original = rows.filter(has_text=title)
        expect(original).to_have_count(1)
        mission_id = original.get_attribute("data-id")
        assert mission_id
        for form in ("NFC", "NFD"):
            p.keyboard.press("Control+k")
            search.fill(normalize(form, title.upper()))
            expect(matches.locator("button:visible")).to_have_count(1)
            expect(active).to_have_attribute("data-id", mission_id)
            p.keyboard.press("Enter")
            expect(selected).to_have_attribute("data-id", mission_id)
            assert title in p.locator("main .objective").text_content()
    assert rail.evaluate("e => e.scrollHeight > e.clientHeight")
    p.keyboard.press("Control+k")
    expect(active).to_have_text(rows.first.text_content())
    p.keyboard.press("ArrowUp")
    expect(active).to_have_text(rows.last.text_content())
    visible_within(active, matches)
    search.fill(" STOPPED ")
    expect(matches.locator("button:visible")).to_have_count(8)
    visible_within(active, matches)
    search.fill("NO RESULT")
    expect(active).to_have_count(0)
    p.keyboard.press("Enter")
    expect(search).to_be_focused()
    search.fill("dự án")
    expect(matches.locator("button:visible")).to_have_count(15)
    p.keyboard.press("ArrowUp")
    expected = rows.last.text_content()
    expect(active).to_have_text(expected)
    switcher_layout(p)
    p.screenshot(path=out / "switch.png")
    p.keyboard.press("Enter")
    expect(selected).to_have_text(expected)
    expect(p.locator("#feed")).to_be_focused()
    visible_within(selected, rail)
    p.screenshot(path=out / "long.png")
    rows.first.click()
    expect(selected).to_have_text(rows.first.text_content())
    visible_within(selected, rail)
    p.set_viewport_size({"width": 360, "height": 670})
    p.emulate_media(color_scheme="dark")
    p.keyboard.press("Control+k")
    switcher_layout(p)
    p.keyboard.press("ArrowUp")
    expect(active).to_have_text(expected)
    p.screenshot(path=out / "mobile-switch.png")
    p.keyboard.press("Enter")
    expect(p.locator("main .objective")).to_have_text(expected)
    expect(nav).not_to_be_visible()
    p.locator("header .mobile").click()
    expect(nav).to_be_visible()
    expect(selected).to_have_text(expected)
    visible_within(selected, rail)
    p.screenshot(path=out / "mobile.png")
    p.locator("#close-nav").click()
    expect(nav).not_to_be_visible()
    assert p.evaluate("document.documentElement.scrollWidth <= window.innerWidth")
    p.set_viewport_size({"width": 320, "height": 568})
    p.locator(".run-controls .next-mission").click()
    expect(target).to_be_focused()
    assert p.locator("#mission-title").evaluate("e => e.scrollWidth <= e.clientWidth")
    target.fill("Chọn hồ sơ")
    p.locator("#start-info summary").first.click()
    p.locator('#start-info [data-action="profiles"]').click()
    expect(p.locator("#inspector .profiles")).to_be_visible()
    p.keyboard.press("Escape")
    expect(target).to_have_value("Chọn hồ sơ")
    expect(p.locator("header .quick[data-action=new]")).to_be_visible()



if __name__ == "__main__":
    args = options()
    errors = []
    with tempfile.TemporaryDirectory(prefix="dreaming-navigation-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        try:
            page = browser.new_page(viewport={"width": 1180, "height": 530}, color_scheme="light")
            page.on("pageerror", lambda exc: errors.append(exc.name))
            with service(args, root) as (url, code):
                connect(page, url, code)
                exercise(page, args.out)
            assert not errors
            result = dict(candidate=args.revision, browser=browser.version, profile=args.profile,
                          server=digest(args.server), css=digest(args.dist / "app.css"),
                          wasm=digest(args.dist / "dreaming_web_bg.wasm"), missions=15,
                          checks=["empty search and return focus", "keyboard fold", "long rail",
                                  "status and Unicode search", "NFC/NFD exact ID and tone marks", "no match", "last to first",
                                  "one-line Esc", "narrow drawer reveals previous selection",
                                  "collapsed quick actions and return focus", "resize search restores keyboard access",
                                  "mobile stopped to new",
                                  "mobile profile shortcut preserves draft"])
            (args.out / "cases.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
        finally:
            browser.close()
