"""Owner editor races in Chromium. Delay only delivery from the real Rust service."""
import json
from pathlib import Path
import subprocess
import tempfile

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from stop_race import settle


def exercise(page, project, env, origin):
    editor = page.locator("#profile-editor")
    add = page.locator('aside [data-action="profile.create"]')
    save = editor.locator("button[type=submit]")
    prompt = editor.locator("#profile-prompt")
    tree = editor.locator("#worktree")
    sent, held, completed = [], [], []
    api = origin.rstrip("/") + "/api/v1/"
    page.on("request", lambda r: sent.append(r.url.split("/")[-1]) if r.method == "POST" else None)
    page.on("requestfinished", lambda r: completed.append(True) if r.url == api + "profile-options" else None)
    expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
    page.locator("nav [data-action=profiles]").click()
    add.click()
    prompt.fill("Kiểm thử cửa sổ Tauri")
    editor.locator("#new-worktree summary").click()
    session = page.context.new_cdp_session(page)
    session.on("Fetch.requestPaused", lambda e: held.append((e["requestId"], e["responseStatusCode"])))

    def hold(path):
        session.send("Fetch.enable", {"patterns": [{"urlPattern": api + path, "requestStage": "Response"}]})

    try:
        hold("worktrees")
        create = editor.locator("#create-worktree")
        create.click()
        settle(page, lambda: len(held) == 1)
        expect(create).to_be_disabled()
        expect(save).to_be_disabled()
        # The checkout exists, but confirmation hasn't reached Dreaming.
        listings = subprocess.check_output(["git", "worktree", "list", "--porcelain"], cwd=project, env=env)
        assert sum(line.startswith(b"worktree ") for line in listings.splitlines()) == 2
        request, status = held.pop()
        assert status == 200
        session.send("Fetch.failRequest", {"requestId": request, "errorReason": "Failed"})
        expect(editor.locator("#editor-notice")).to_contain_text("unconfirmed")
        expect(tree).to_have_count(0)
        expect(save).to_be_disabled()
        expect(prompt).to_have_value("Kiểm thử cửa sổ Tauri")
        expect(create).to_have_count(0)
        # Even a programmatic submit must not send stale launch settings.
        editor.locator("form").evaluate("el => el.dispatchEvent(new Event('submit', {bubbles:true, cancelable:true}))")
        expect(save).to_be_disabled()
        assert sent == ["profile-options", "worktrees"]
        page.keyboard.press("Escape")
        session.send("Fetch.disable")

        # Two successive dialogs for the same revision, newer reply first.
        hold("profile-options")
        add.click()
        settle(page, lambda: len(held) == 1)
        expect(save).to_be_disabled()
        page.keyboard.press("Escape")
        add.click()
        settle(page, lambda: len(held) == 2)
        assert [status for _, status in held] == [200, 200]
        session.send("Fetch.continueResponse", {"requestId": held[1][0]})
        expect(tree).to_be_enabled()
        expect(tree.locator("option")).to_have_count(2)
        expect(tree).to_have_value("none")
        tree.select_option(index=1)
        picked = tree.input_value()
        assert picked and picked != "none"
        prompt.fill("Keep this second draft")
        tree.evaluate("el => {window.currentTree = el}")
        session.send("Fetch.continueResponse", {"requestId": held[0][0]})
        settle(page, lambda: len(completed) == 3)
        expect(tree).to_have_value(picked)
        assert tree.evaluate("el => el === window.currentTree")
        assert sent == ["profile-options", "worktrees", "profile-options", "profile-options"]
    finally:
        session.send("Fetch.disable")
        session.detach()

    # A real revision hint invalidates choices and Save, not the owner's draft.
    peer = page.context.new_page()
    try:
        peer.goto(origin, wait_until="domcontentloaded")
        peer.locator("#objective").fill("Local peer")
        peer.keyboard.press("Control+Enter")
        expect(peer.locator("main .status").first).to_have_text("planning")
        expect(editor.locator("#editor-notice")).to_contain_text("Workspace changed")
        expect(save).to_be_disabled()
        expect(tree).to_have_count(0)
        expect(prompt).to_have_value("Keep this second draft")
    finally:
        peer.close()

    # Closing the editor before the server's denial arrives must not
    # leave the previous owner's projection visible in the workspace.
    page.keyboard.press("Escape")
    page.locator('header [data-action="refresh"]').click()
    expect(page.locator("#updates[data-pending]")).to_have_count(0)
    page.locator("nav [data-action=profiles]").click()
    held.clear()
    session = page.context.new_cdp_session(page)
    session.on("Fetch.requestPaused", lambda e: held.append((e["requestId"], e["responseStatusCode"])))
    try:
        hold("profile-options")
        page.context.clear_cookies()
        add.click()
        settle(page, lambda: len(held) == 1)
        request, status = held.pop()
        assert status == 401
        expect(save).to_be_disabled()
        page.keyboard.press("Escape")
        expect(editor).to_have_count(0)
        session.send("Fetch.continueResponse", {"requestId": request})
        expect(page.locator("#token")).to_be_visible()
        expect(page.locator("#workspace")).to_have_count(0)
    finally:
        session.send("Fetch.disable")
        session.detach()
    return sent


def main():
    args = options()
    errors = []
    with tempfile.TemporaryDirectory(prefix="dreaming-profile-") as folder, sync_playwright() as pw:
        root = Path(folder)
        env = isolated(root)
        project = root / "Dreaming demo β"
        project.mkdir()
        subprocess.run(["git", "init", "-q"], check=True, cwd=project, env=env)
        subprocess.run(["git", "-c", "user.name=Fixture", "-c", "user.email=test@example.test",
                        "commit", "-q", "--allow-empty", "-m", "Baseline"], check=True, cwd=project, env=env)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     env=env, args=["--disable-background-networking"])
        try:
            with service(args, root) as (origin, code):
                page = browser.new_context(viewport={"width": 1260, "height": 790}).new_page()
                page.on("pageerror", lambda e: errors.append(e.name))
                connect(page, origin, code)
                posts = exercise(page, project, env, origin)
                assert not errors, errors
            result = dict(candidate=args.revision, browser=browser.version, profile=args.profile,
                          server=digest(args.server), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                          editorPosts=posts, cases=["lost create response", "reopened editor", "peer revision",
                                                  "closed editor receives 401"])
            (args.out / "cases.json").write_text(json.dumps(result, indent=2) + "\n")
            print("PASS", result)
        finally:
            browser.close()


if __name__ == "__main__":
    main()
