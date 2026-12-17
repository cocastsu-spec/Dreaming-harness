"""Real Chromium: duplicate saved chat names must be distinguishable before opening.

Uses only a disposable loopback workspace and the existing local stdio fixture.
The original app can be replayed with DREAMING_EXPECT_DUPLICATE_RED=1; that
record marks ambiguity as EXPECTED_RED, not as a product pass. No latency claim.
"""
import json
import os
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


TITLE = "Dreaming fixture · Bản nháp giống tên β"
OPENERS = ("Project fixture older", "Project fixture newer")
BLIND_ROLES = "#matches [data-action='palette.chat']:visible"
DRAFT = "Nội dung chưa gửi 🦀"


def seed(page, initial, title):
    page.locator("#project-nav button[data-action='chat.new']").click()
    page.locator("#chat-provider").select_option("claude")
    page.locator("#chat-model").fill("fixture")
    page.locator("#message").fill(initial)
    page.get_by_role("button", name="Send message").click()
    expect(page.locator(".chat-state .status")).to_have_text("completed")
    identity = page.locator("#chat-list [aria-current=true]").get_attribute("data-id")
    assert identity
    if title != initial:
        page.get_by_role("button", name="Rename chat", exact=True).click()
        page.get_by_role("textbox", name="Chat name").fill(title)
        page.get_by_role("button", name="Save name", exact=True).click()
    expect(page.locator("#mission-title")).to_have_text(title)
    return identity


def labels(rows):
    return rows.evaluate_all(r"""els => els.map(el=>({
        text: el.innerText.replace(/\s+/g, " ").trim(),
        description: el.getAttribute('aria-description') || '',
        nameOverride: el.getAttribute('aria-label') || '',
    }))""")


def accessible(rows):
    return [row.aria_snapshot().splitlines()[0].replace(" [selected]", "")
            for row in rows.all()]


def run(page, origin, out, width, motion, colors, expected_red):
    a = seed(page, OPENERS[0], TITLE)
    b = seed(page, OPENERS[1], TITLE)
    single = seed(page, "One unique title", "One unique title")
    assert len({a, b, single}) == 3
    # Reopen B by its position in real fixture setup only. The selection
    # asserted below will use only the labels rendered for a real user.
    page.locator("#chat-list [data-id='" + b + "']").click()
    expect(page.locator("#mission-title")).to_have_text(TITLE)
    page.set_viewport_size(dict(width=width, height=620 if width < 500 else 768))
    page.emulate_media(color_scheme="dark" if motion == "reduce" else "light",
                       reduced_motion=motion, forced_colors=colors)
    field = page.locator("#message")
    field.fill(DRAFT)
    field.evaluate("e => e.setSelectionRange(2, 8, 'backward')")
    seen = []
    page.on("request", lambda req: seen.append(urlsplit(req.url).path)
            if req.method == "POST" and urlsplit(req.url).path.startswith("/api/v1/") else None)
    field.focus()
    page.keyboard.press("Control+k")
    query = page.get_by_role("combobox", name="Filter actions, chats and missions")
    expect(query).to_be_focused()
    if motion == "reduce" or colors == "active":
        assert page.locator("#mission-search").evaluate(
            'el => getComputedStyle(el, "::backdrop").animationName === "none"')
    query.fill(TITLE)
    rows = page.locator(BLIND_ROLES)
    expect(rows).to_have_count(2)
    assert {row.get_attribute("data-id") for row in rows.all()} == {a, b}
    for row in rows.all():
        expect(row).to_be_in_viewport(ratio=0.95)
    visual = labels(rows)
    ax = accessible(rows)
    page.screenshot(path=out / f"same-title-{width}-{motion}-{colors}.png",
                    animations="disabled")
    distinct_visual = len({o["text"] for o in visual})
    distinct_ax = len(set(zip(ax, [o["description"] for o in visual])))
    if expected_red:
        assert distinct_visual == distinct_ax == 1, (visual, ax)
        page.keyboard.press("Escape")
        expect(field).to_be_focused()
        expect(field).to_have_value(DRAFT)
        assert field.evaluate("e => [e.selectionStart,e.selectionEnd,e.selectionDirection]") == [2,8,"backward"]
        assert seen == []
        return dict(width=width, reducedMotion=motion, forcedColors=colors,
                    status="EXPECTED_RED", duplicateRows=2,
                    distinctVisual=distinct_visual, distinctAccessible=distinct_ax,
                    visualLabels=visual, accessibleLabels=ax, noWrites=True)
    assert distinct_visual == distinct_ax == 2, (visual, ax)
    assert all("Ref " in item["text"] and ident not in item["text"]
               for item in visual for ident in (a, b))
    refs = {
        row.get_attribute("data-id"): row.locator(".palette-chat-caption").inner_text().split("Ref ")[1]
        for row in rows.all()
    }
    for row in rows.all():
        caption = row.locator(".palette-chat-caption")
        expect(caption).to_be_in_viewport(ratio=0.95)
        assert caption.evaluate("el => el.scrollWidth <= el.clientWidth")

    def choose_by_caption(hint, expected_id):
        option = rows.filter(has_text=hint)
        expect(option).to_have_count(1)
        assert hint in accessible(option)[0]
        # Arrow/Enter follows the rendered label. Routing IDs are asserted
        # only after navigation, never used to steer the keyboard.
        for _ in range(2):
            if hint in page.locator("#matches [aria-selected=true]").inner_text():
                break
            page.keyboard.press("ArrowDown")
        expect(page.locator("#matches [aria-selected=true]")).to_contain_text(hint)
        page.keyboard.press("Enter")
        expect(page.locator("#mission-search")).not_to_be_visible()
        expect(page.locator("#chat-list [aria-current=true]")).to_have_attribute("data-id", expected_id)
        expect(field).to_be_focused()

    expect(rows.filter(has_text="Current chat")).to_have_count(1)
    choose_by_caption("Earlier chat", a)
    expect(field).to_have_value("")
    before_a = "A riêng β"
    field.fill(before_a)
    field.focus()
    page.keyboard.press("Control+k")
    query.fill(TITLE)
    expect(rows).to_have_count(2)
    for row in rows.all():
        assert row.locator(".palette-chat-caption").inner_text().endswith(refs[row.get_attribute("data-id")])
    choose_by_caption("Most recent turn", b)
    expect(field).to_have_value(DRAFT)
    assert field.evaluate("e => [e.selectionStart,e.selectionEnd,e.selectionDirection]") == [2,8,"backward"]
    page.keyboard.press("Control+k")
    query.fill("One unique title")
    expect(rows).to_have_count(1)
    expect(rows.locator(".palette-chat-caption")).to_have_count(0)
    page.keyboard.press("Escape")
    expect(field).to_be_focused()
    expect(field).to_have_value(DRAFT)
    # The alternate tab really renames B while this palette has an active
    # search and keyboard target A. Identity, input node, caret and scope
    # stay intact when the duplicate captions are recalculated.
    page.keyboard.press("Control+k")
    query.fill(TITLE)
    page.keyboard.press("ArrowDown")
    selected = page.locator("#matches [aria-selected=true]")
    expect(selected).to_contain_text("Earlier chat")
    query.evaluate("e => e.setSelectionRange(1, 5, 'backward')")
    search = query.element_handle()
    peer = page.context.new_page()
    peer_posts = []
    peer.on("request", lambda req: peer_posts.append(urlsplit(req.url).path)
            if req.method == "POST" and urlsplit(req.url).path.startswith("/api/v1/") else None)
    try:
        peer.goto(origin, wait_until="domcontentloaded")
        peer.locator("#chat-list [data-id='" + b + "']").click()
        peer.get_by_role("button", name="Rename chat", exact=True).click()
        peer.get_by_role("textbox", name="Chat name").fill("Peer: no longer the same title")
        peer.get_by_role("button", name="Save name", exact=True).click()
        expect(peer.locator("#mission-title")).to_have_text("Peer: no longer the same title")
        assert peer_posts == ["/api/v1/chat/title"]
        page.bring_to_front()
        expect(rows).to_have_count(1)
        expect(rows.locator(".palette-chat-caption")).to_have_count(0)
        expect(selected).to_have_attribute("data-id", a)
        expect(query).to_have_value(TITLE)
        expect(query).to_be_focused()
        assert search.evaluate("""e => e === document.getElementById('search') &&
            e.selectionStart === 1 && e.selectionEnd === 5 && e.selectionDirection === 'backward'""")
        page.keyboard.press("Escape")
        expect(field).to_be_focused()
        expect(field).to_have_value(DRAFT)
        assert field.evaluate("e => [e.selectionStart,e.selectionEnd,e.selectionDirection]") == [2,8,"backward"]
    finally:
        peer.close()

    # Product dialogs stay exclusive; Project actions never opens Quick
    # Switch via Ctrl+K while its native shell owns focus. Its explicit
    # Quick switch entry still hands over to the existing palette path.
    launch = page.locator("#project-actions")
    if not launch.is_visible():
        page.locator("#toggle-nav").click()
    launch.click()
    work = page.get_by_role("dialog", name="Project actions")
    expect(work).to_be_visible()
    page.keyboard.press("Control+k")
    expect(work).to_be_visible()
    expect(page.locator("#mission-search")).to_have_count(0)
    work.get_by_role("button", name="Quick switch", exact=True).click()
    expect(work).not_to_be_visible()
    expect(query).to_be_focused()
    assert page.locator("dialog[open]").count() == 1
    page.keyboard.press("Escape")
    expect(query).not_to_be_visible()
    expect(field).to_have_value(DRAFT)

    assert seen == []
    return dict(width=width, reducedMotion=motion, forcedColors=colors,
                status="PASS", duplicateRows=2,
                distinctVisual=distinct_visual, distinctAccessible=distinct_ax,
                keyboardChoseByVisibleCaption=True, stableReferences=True,
                uniqueRowUnchanged=True, separateDraftPreserved=True,
                activeSearchSurvivesPeerRename=True, modalHandoffExclusive=True, noWrites=True)


def main():
    args = options()
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-", "_").startswith("process_loopback_")
    expected_red = os.getenv("DREAMING_EXPECT_DUPLICATE_RED") == "1"
    report = dict(candidate=args.revision, profile=args.profile,
                  server=digest(args.server), css=digest(args.dist / "app.css"),
                  wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                  driver=digest(Path(__file__)), fixture=digest(fixture), checks=[])
    with tempfile.TemporaryDirectory(prefix="dreaming-palette-duplicate-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                     chromium_sandbox=True, env=isolated(root),
                                     args=["--disable-background-networking"])
        try:
            for width, motion, colors in (
                (1366, "no-preference", "none"),
                (320, "no-preference", "none"),
                (320, "reduce", "none"),
                (320, "no-preference", "active"),
            ):
                home = root / f"{width}-{motion}-{colors}"
                home.mkdir()
                with service(args, home, process_fixture=fixture) as (origin, token):
                    context = browser.new_context()
                    page = context.new_page()
                    errors = []
                    page.on("pageerror", lambda error: errors.append(error.name))
                    try:
                        connect(page, origin, token)
                        report["checks"].append(run(page, origin, args.out, width, motion, colors, expected_red))
                        assert not errors
                    finally:
                        context.close()
            report["browser"] = browser.version
            (args.out / "cases.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
