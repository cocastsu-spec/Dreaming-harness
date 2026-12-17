"""Actual long Quick Switch list at 150% CSS zoom, not native device DPI."""
import json
import os
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from browser import connect, digest, isolated, options, service
from palette_duplicate_labels import seed, BLIND_ROLES


def main():
    args = options()
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-", "_").startswith("process_loopback_")
    expect_red = os.getenv("DREAMING_EXPECT_STOCK_ZOOM_RED") == "1"
    with tempfile.TemporaryDirectory(prefix="dreaming-stock-zoom-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                     chromium_sandbox=True, env=isolated(root),
                                     args=["--disable-background-networking"])
        try:
            with service(args, root, process_fixture=fixture) as (origin, token):
                page = browser.new_page(viewport=dict(width=1366, height=768))
                connect(page, origin, token)
                for index in range(15):
                    name = f"Stock fixture chat {index + 1:02d}"
                    seed(page, name, name)
                field = page.locator("#message")
                field.fill("Keep this unsent β")
                field.evaluate("e => e.setSelectionRange(2, 8, 'backward')")
                writes = []
                page.on("request", lambda req: writes.append(req.method) if req.method == "POST" else None)
                page.set_viewport_size(dict(width=620, height=540))
                page.emulate_media(reduced_motion="reduce")
                page.evaluate("document.documentElement.style.zoom = '1.5'")
                field.focus()
                page.keyboard.press("Control+k")
                page.locator("#search").focus()
                dialog = page.locator("#mission-search")
                expect(dialog).to_be_visible()
                rows = page.locator(BLIND_ROLES)
                expect(rows).to_have_count(15)
                for _ in range(14):
                    page.keyboard.press("ArrowDown")
                selected = page.locator("#matches [aria-selected=true]")
                expect(selected).to_contain_text("Stock fixture chat 01")
                observed = dialog.evaluate("""d => {
                    const list = d.querySelector('#matches');
                    const option = list.querySelector('[aria-selected=true]');
                    const r = d.getBoundingClientRect(), s = option.getBoundingClientRect();
                    const hits = option.contains(document.elementFromPoint(s.x + s.width/2, s.y + s.height/2));
                    return {bottom:r.bottom, screenHeight:innerHeight, selectedBottom:s.bottom,
                            selectedVisible:s.top >= 0 && s.bottom <= innerHeight && hits,
                            actuallyScrollable:list.scrollHeight > list.clientHeight,
                            modalFits:r.left >= 0 && r.right <= innerWidth &&
                                r.top >= 0 && r.bottom <= innerHeight};
                }""")
                page.screenshot(path=args.out / "long-palette-150-percent.png", animations="disabled")
                page.keyboard.press("Escape")
                expect(field).to_be_focused()
                expect(field).to_have_value("Keep this unsent β")
                assert field.evaluate("e => [e.selectionStart,e.selectionEnd,e.selectionDirection]") == [2,8,"backward"]
                assert writes == []
                assert observed["actuallyScrollable"]
                if expect_red:
                    assert not observed["modalFits"] and not observed["selectedVisible"], observed
                else:
                    assert observed["modalFits"] and observed["selectedVisible"], observed
                report = dict(candidate=args.revision, stockTitles=15, cssZoom=1.5,
                              status="EXPECTED_RED" if expect_red else "PASS",
                              wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                              css=digest(args.dist / "app.css"), server=digest(args.server),
                              browser=browser.version, observed=observed,
                              draftAndSelectionPreserved=True, noWrites=True)
                (args.out/"cases.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
