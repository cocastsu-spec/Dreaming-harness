"""Actual Rust Git checkout inventory, examined through visible project actions.

Fixture: isolated Git project + a real linked checkout with a long branch.
Opening, scrolling and canceling confirmation must preserve the Git state.
This is UI geometry/keyboard proof, not performance or native Windows proof.
"""
import json
import subprocess
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from settings_layout import hit_focus


LONG_BRANCH = "feature/" + "current-checkout-keeps-its-branch-after-cancel-" * 3 + "end"


def fixture(root):
    project = root / "Dreaming demo β"
    project.mkdir()

    def git(*args):
        return subprocess.run(["git", "-c", "user.email=test@example.invalid",
                               "-c", "user.name=Local test", *args], cwd=project,
                              env=isolated(root), check=True, capture_output=True).stdout

    git("init", "-q", "-b", "local-base")
    (project / "draft.rs").write_text("fn local() {}\n", encoding="utf-8")
    git("add", "draft.rs")
    git("commit", "-q", "-m", "Base")
    git("worktree", "add", "-q", "-b", LONG_BRANCH, str(root / "linked"))
    return git


def test(page, width, height, theme, colors, out, approved_head):
    page.set_viewport_size(dict(width=width, height=height))
    page.emulate_media(color_scheme=theme, forced_colors=colors, reduced_motion="reduce")
    launch = page.get_by_role("button", name="Project actions", exact=True)
    toggle = page.locator("#toggle-nav")
    if not launch.is_visible():
        toggle.click()
    launch.click()
    page.get_by_role("dialog", name="Project actions").get_by_role(
        "button", name="Worktrees", exact=True).click()
    panel = page.get_by_role("dialog", name="Worktrees")
    branch = panel.get_by_text(LONG_BRANCH, exact=True)
    expect(branch).to_be_visible()
    badges = panel.locator(".worktree-row .worktree-kind")
    expect(badges.get_by_text("Primary checkout", exact=True)).to_be_visible()
    expect(badges.get_by_text("Linked checkout", exact=True)).to_be_visible()
    assert panel.evaluate("""d => {
        const r = d.getBoundingClientRect(), s = getComputedStyle(d);
        return r.left >= 0 && r.right <= innerWidth && r.top >= 0 &&
            r.bottom <= innerHeight && d.scrollWidth <= d.clientWidth &&
            s.opacity === '1' && s.transform === 'none' && s.animationName === 'none';
    }""")
    assert branch.evaluate("""b => {
        const tree = b.closest('li'), branch = b.getBoundingClientRect(),
            row = tree.getBoundingClientRect();
        return branch.right <= row.right && branch.left >= row.left;
    }""")
    hit_focus(page, "#worktree-close")
    page.keyboard.press("Tab")
    hit_focus(page, "#worktree-refresh")
    page.keyboard.press("Tab")
    hit_focus(page, "#worktree-preview")
    expect(panel.get_by_role("button", name="Preview cleanup", exact=True)).to_be_enabled()
    page.keyboard.press("Tab")
    create = panel.locator("#worktree-create")
    hit_focus(page, "#worktree-create")
    assert create.evaluate("""(el, minimum) =>
        el.getBoundingClientRect().height >= minimum""", 44 if width <= 720 else 30)
    name = f"worktrees-{width}x{height}-{theme}-{colors}"
    page.screenshot(path=out / f"{name}.png", animations="disabled")
    page.keyboard.press("Enter")
    expect(panel.get_by_role("heading", name="Create a linked checkout?")).to_be_visible()
    hit_focus(page, "#worktree-cancel")
    page.keyboard.press("Shift+Tab")
    hit_focus(page, "#worktree-base-ref")
    expect(panel.get_by_label("Branch from", exact=True)).to_have_value("head")
    page.keyboard.press("Tab")
    hit_focus(page, "#worktree-cancel")
    page.keyboard.press("Tab")
    hit_focus(page, "#worktree-create-now")
    expect(panel.locator("#worktree-base")).to_contain_text(approved_head)
    # A short sticky title must not cover the confirmation or its base SHA,
    # even after keyboard focus lands on the last action.
    positions = panel.evaluate("""d => {
        const rect = el => { const r = el.getBoundingClientRect(); return [r.top, r.bottom]; };
        const ids = ['#worktree-confirm-title', '#worktree-base-ref', '#worktree-base',
                     '#worktree-create-now', '#worktree-cancel'];
        return {
            usable: [rect(d.querySelector('.title'))[1], rect(d)[1]],
            extent: [d.scrollTop, d.scrollHeight, d.clientHeight],
            items: Object.fromEntries(ids.map(id => [id, rect(d.querySelector(id))]))
        };
    }""")
    page.screenshot(path=out / f"{name}-confirm.png", animations="disabled")
    top, bottom = positions["usable"]
    for selector in ("#worktree-confirm-title", "#worktree-base", "#worktree-create-now"):
        start, end = positions["items"][selector]
        assert top <= start < end <= bottom, (name, selector, positions)
    page.keyboard.press("Escape")
    expect(panel.get_by_role("heading", name="Create a linked checkout?")).to_be_hidden()
    hit_focus(page, "#worktree-create")
    for selector in ("#worktree-preview", "#worktree-refresh", "#worktree-close"):
        page.keyboard.press("Shift+Tab")
        hit_focus(page, selector)
    page.keyboard.press("Escape")
    expect(panel).not_to_be_visible()
    # A breadcrumb, rail or mobile nav opener can own the original action.
    close_nav = page.locator("#close-nav")
    if close_nav.is_visible():
        close_nav.click()
    return dict(width=width, height=height, theme=theme, forcedColors=colors,
                keyboardFocusHits=12, refreshPreviewCreateOrder=True, branchSelectorFocus=True,
                longBranchFits=True, createCanceled=True,
                confirmationBaseVisible=True)


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-worktree-layout-") as folder, sync_playwright() as pw:
        root = Path(folder)
        git = fixture(root)
        registered = git("worktree", "list", "--porcelain")
        approved_head = git("rev-parse", "HEAD").decode().strip()
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     env=isolated(root), args=["--disable-background-networking"])
        try:
            with service(args, root) as (origin, token):
                page = browser.new_page()
                failures = []
                page.on("pageerror", lambda error: failures.append(error.name))
                connect(page, origin, token)
                mutations = []
                page.on("request", lambda req: mutations.append(req.url)
                        if req.method == "POST" and req.url.endswith("/api/v1/worktrees") else None)
                runs = [test(page, w, h, theme, colors, args.out, approved_head)
                        for w, h, theme, colors in (
                            (1366, 768, "light", "none"), (320, 568, "dark", "none"),
                            (575, 320, "light", "none"), (690, 280, "dark", "active"),
                        )]
                assert not failures
                assert not mutations, mutations
            assert git("worktree", "list", "--porcelain") == registered
            report = dict(candidate=args.revision, profile=args.profile, server=digest(args.server),
                          css=digest(args.dist / "app.css"), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                          browser=browser.version, inventoryUnchanged=True, checks=runs)
            (args.out / "cases.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
