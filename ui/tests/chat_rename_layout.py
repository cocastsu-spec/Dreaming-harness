"""Click-visible rename, find and jump controls on a real settled chat.

The service uses the repository's isolated Claude stdio fixture; no paid
provider, fake frontend, simulated CSS targets, or saved pairing data.
Focus and fit are UI results, not latency or native Windows evidence.
"""
import json
import os
import subprocess
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from settings_layout import hit_focus


def test(page, width, height, theme, colors, out):
    page.set_viewport_size(dict(width=width, height=height))
    page.emulate_media(color_scheme=theme, forced_colors=colors, reduced_motion="reduce")
    state = page.locator(".chat-state")
    rename = state.get_by_role("button", name="Rename chat", exact=True)
    find = state.get_by_role("button", name="Find in chat", exact=True)
    jump = state.get_by_role("button", name="Jump", exact=True)
    for button in [rename, find, jump]:
        expect(button).to_be_visible()
        assert button.evaluate("""(b, floor) => {
            const r = b.getBoundingClientRect(), s = b.closest('.chat-state').getBoundingClientRect();
            return r.left >= s.left && r.right <= s.right && r.height >= floor &&
                b.scrollWidth <= b.clientWidth;
        }""", 44 if width <= 720 else 30)
    rename.click()
    dialog = page.get_by_role("dialog", name="Rename chat")
    field = dialog.get_by_role("textbox", name="Chat name")
    expect(field).to_be_focused()
    assert dialog.evaluate("""d => {
        const r = d.getBoundingClientRect(), s = getComputedStyle(d);
        return r.left >= 0 && r.right <= innerWidth && r.top >= 0 &&
            r.bottom <= innerHeight && d.scrollWidth <= d.clientWidth &&
            s.opacity === '1' && s.transform === 'none' && s.animationName === 'none';
    }""")
    hit_focus(page, "#thread-name")
    page.keyboard.press("Tab")
    hit_focus(page, "#thread-name-cancel")
    page.keyboard.press("Tab")
    hit_focus(page, "#thread-name-save")
    page.keyboard.press("Shift+Tab")
    hit_focus(page, "#thread-name-cancel")
    page.screenshot(path=out / f"rename-{width}x{height}-{theme}-{colors}.png",
                    animations="disabled")
    page.keyboard.press("Escape")
    expect(dialog).not_to_be_visible()
    expect(rename).to_be_focused()
    expect(page.locator(".chat-state .status")).to_have_text("completed")
    return dict(width=width, height=height, theme=theme, forcedColors=colors,
                keyboardFocusHits=4, renameFindJumpFit=True, closeRestoresFocus=True)


def main():
    args = options()
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-", "_").startswith("process_loopback_")
    with tempfile.TemporaryDirectory(prefix="dreaming-rename-layout-") as folder, sync_playwright() as pw:
        root = Path(folder)
        project = root / "Dreaming demo β"
        project.mkdir()
        subprocess.run(["git", "init", "-q", str(project)], env=isolated(root), check=True)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     env=isolated(root), args=["--disable-background-networking"])
        try:
            with service(args, root, process_fixture=fixture) as (origin, token):
                page = browser.new_page()
                failures = []
                page.on("pageerror", lambda error: failures.append(error.name))
                connect(page, origin, token)
                page.locator("#project-nav [data-action='chat.new']").click()
                page.locator("#chat-provider").select_option("claude")
                page.locator("#chat-model").fill("fixture")
                page.locator("#message").fill("Inspect the options in this conversation")
                page.locator("button[data-action='chat.send']").click()
                expect(page.locator(".chat-state .status")).to_have_text("completed")
                runs = [test(page, w, h, theme, colors, args.out)
                        for w, h, theme, colors in (
                            (1366, 768, "light", "none"), (320, 568, "dark", "none"),
                            (575, 320, "light", "none"), (690, 280, "dark", "active"),
                        )]
                assert not failures
            report = dict(candidate=args.revision, profile=args.profile, server=digest(args.server),
                          css=digest(args.dist / "app.css"), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                          browser=browser.version, checks=runs)
            (args.out / "cases.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
