"""Real stock editor, private loopback and a disposable Git project. No live provider."""
import json
import subprocess
import tempfile
from pathlib import Path
from urllib.parse import urlparse

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def exercise(page, root):
    project = root / "Dreaming demo β"

    def git(*args, cwd=project):
        return subprocess.check_output(
            ["git", "-c", "user.name=Local test", "-c", "user.email=test@example.invalid", *args],
            cwd=cwd, env=isolated(root), text=True,
        ).strip()

    def base_state():
        return (git("rev-parse", "HEAD"), git("symbolic-ref", "HEAD"),
                git("status", "--porcelain"), git("diff", "--cached"), git("diff"),
                (project / "untracked").read_bytes())

    editor = page.locator("#profile-editor")
    tree = editor.locator("select#worktree")
    def open_editor(button):
        with page.expect_response(lambda r: urlparse(r.url).path == "/api/v1/profile-options") as call:
            button.click()
        assert call.value.status == 200 and call.value.request.method == "POST"
        assert "no-store" in call.value.headers["cache-control"]
        body = call.value.json()
        expect(editor.locator("input[name=runtime]")).to_have_count(3)
        for runtime in body["runtimes"]:
            control = editor.locator(f'input[name=runtime][value="{runtime["id"]}"]')
            assert control.is_enabled() == runtime["available"] == (runtime["id"] == "planning")
        assert body["router"]["status"] == "unconfigured"
        expect(editor.locator("select#model")).to_be_disabled()
        expect(editor.locator("select#reasoning")).to_be_disabled()
        return body

    writes = []
    page.on("request", lambda r: writes.append(True)
            if urlparse(r.url).path == "/api/v1/worktrees" else None)
    page.locator("nav [data-action=profiles]").click()
    new = page.locator('aside [data-action="profile.create"]')
    assert open_editor(new)["canCreateWorktree"] is False
    expect(editor.locator("#create-worktree")).to_have_count(0)
    expect(tree).to_be_disabled()
    page.keyboard.press("Escape")

    # Preserve all three kinds of uncommitted work in the primary checkout.
    tracked = project / "sample"
    tracked.write_bytes(b"committed")
    git("add", "sample")
    git("commit", "-q", "-m", "Temporary UI project")
    tracked.write_bytes(b"staged")
    git("add", "sample")
    tracked.write_bytes(b"dirty")
    (project / "untracked").write_bytes(b"local only")
    git("worktree", "add", "-q", "-b", "existing", str(root / "peer"), "HEAD")
    before = base_state()
    choices = open_editor(new)
    assert choices["canCreateWorktree"] and len(choices["worktrees"]) == 1
    editor.locator("#new-id").fill("tree-test")
    editor.locator("#profile-name").fill("Tree selection")
    editor.locator("#profile-prompt").fill("Keep this draft β")
    known = choices["worktrees"][0]["id"]
    tree.select_option(known)
    expect(tree).to_have_value(known)
    expect(editor.locator("#worktree-note")).to_contain_text("Profile only")
    # The full managed branch name often does not fit in a native select
    # on a phone. Show it in a wrapping receipt, not a hover-only tooltip.
    wide = page.viewport_size
    page.set_viewport_size({"width": 320, "height": 568})
    editor.locator("#new-worktree summary").click()
    effect = editor.locator("#checkout-effect")
    expect(effect).to_be_visible()
    expect(effect).to_contain_text("In the desktop app")
    expect(effect).to_contain_text("Ctrl+O")
    expect(effect).to_contain_text("Canceling")
    assert effect.evaluate("e => e.scrollWidth <= e.clientWidth")
    assert str(root) not in effect.inner_text()
    assert writes == [] and base_state() == before
    with page.expect_response(lambda r: urlparse(r.url).path == "/api/v1/worktrees") as call:
        editor.locator("#create-worktree").click()
    assert call.value.status == 200
    assert set(call.value.request.post_data_json) == {"requestId", "projectId", "expectedRevision"}
    result = call.value.json()
    created = result["createdWorktree"]
    assert created and created != known and len(result["worktrees"]) == 2
    assert str(root) not in json.dumps(result, ensure_ascii=False)
    expect(tree).to_have_value(created)
    expect(tree).to_be_focused()
    label = next(item["label"] for item in result["worktrees"] if item["id"] == created)
    note = editor.locator("#worktree-note")
    expect(note).to_contain_text(label, timeout=1000)
    expect(note).to_contain_text("Profile only")
    assert str(root) not in note.inner_text() and created not in note.inner_text()
    assert note.evaluate("e => e.scrollWidth <= e.clientWidth")
    assert tree.evaluate("""e => {
        const box = e.closest('label').getBoundingClientRect();
        const body = e.closest('.editor-body').getBoundingClientRect();
        return box.top >= body.top - 1 && box.bottom <= body.bottom + 1;
    }""")
    page.set_viewport_size(wide)
    expect(editor.locator("#profile-prompt")).to_have_value("Keep this draft β")
    editor.locator('button[type="submit"]').click()
    row = page.locator("aside article").filter(has_text="Tree selection")
    expect(row).to_contain_text("v1")
    open_editor(row.locator('[data-action="profile.edit"]'))
    expect(tree).to_have_value(created)
    expect(editor.locator("#profile-prompt")).to_have_value("Keep this draft β")
    expect(note).to_contain_text(label)
    expect(note).to_contain_text("Profile only")
    tree.select_option(known)
    expect(note).not_to_contain_text(label)
    page.keyboard.press("Escape")
    assert writes == [True] and base_state() == before
    entries = git("worktree", "list", "--porcelain", "-z").split("\0\0")
    paths = {Path(item.split("\0")[0].removeprefix("worktree ")) for item in entries if item}
    assert len(paths) == 3
    added, = paths - {project.resolve(), (root / "peer").resolve()}
    assert added.parent == root.resolve() and (added / "sample").read_bytes() == b"committed"
    assert git("rev-parse", "HEAD", cwd=added) == before[0]
    assert git("branch", "--show-current", cwd=added) == next(
        item["label"] for item in result["worktrees"] if item["id"] == created)
    assert not git("status", "--porcelain", cwd=added)


if __name__ == "__main__":
    args = options()
    errors = []
    with tempfile.TemporaryDirectory() as folder, sync_playwright() as pw:
        root = Path(folder)
        with service(args, root) as (origin, code):
            browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                         chromium_sandbox=True, env=isolated(root),
                                         args=["--disable-background-networking"])
            try:
                page = browser.new_page()
                page.on("pageerror", lambda exc: errors.append(exc.name))
                connect(page, origin, code)
                exercise(page, root)
                assert not errors, errors
                result = dict(candidate=args.revision, browser=browser.version, profile=args.profile,
                              server=digest(args.server), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                              router="unconfigured", native="not run",
                              checks=["no HEAD", "runtime availability", "no model or effort invented",
                                      "select existing", "explicit create at HEAD", "narrow branch receipt",
                                      "saved choice readback",
                                      "original branch, commit and uncommitted work preserved"])
                (args.out / "cases.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
            finally:
                browser.close()
