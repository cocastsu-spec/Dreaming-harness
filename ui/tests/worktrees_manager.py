"""Walk the paired Worktrees UI using real Git, isolated files and no provider."""
import json
import os
import subprocess
import tempfile
from pathlib import Path
from urllib.parse import urlparse

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def is_api(path):
    return lambda event: urlparse(event.url).path == "/api/v1/" + path


def exercise(page, origin, root):
    project = root / "Dreaming demo β"
    checks = []

    def git(*args, cwd=project):
        return subprocess.check_output(
            ["git", "-c", "user.name=Local test", "-c", "user.email=test@example.invalid", *args],
            cwd=cwd, env=isolated(root), text=True,
        ).strip()

    def registered():
        raw = git("worktree", "list", "--porcelain", "-z")
        return {row.split("\0", 1)[0].removeprefix("worktree ") for row in raw.split("\0\0") if row}

    def primary_state():
        return (
            git("rev-parse", "HEAD"), git("symbolic-ref", "HEAD"), git("status", "--porcelain"),
            git("diff"), git("diff", "--cached"), (project / "tracked.rs").read_bytes(),
            (project / "untracked.rs").read_bytes(),
        )

    def refresh(control):
        with page.expect_response(is_api("worktree-inventory")) as call:
            control.click()
        assert call.value.status == 200 and call.value.request.method == "POST"
        assert "no-store" in call.value.headers["cache-control"]
        assert set(call.value.request.post_data_json) == {"projectId", "expectedRevision"}
        return call.value

    modal = page.locator("#worktree-manager")
    create = modal.locator("#worktree-create")
    confirm = modal.locator("#worktree-confirm")
    accept = confirm.locator("#worktree-create-now")
    project_actions = page.locator("#project-actions")
    drafts = page.locator("#objective")
    expect(drafts).to_be_visible()
    drafts.fill("Private mission draft β must stay untouched.")
    writes = []
    page.on("request", lambda r: writes.append(r.post_data_json) if is_api("worktrees")(r) else None)
    project_actions.click()
    launcher = page.locator('#workspace-actions [data-id="worktree-manager"]')
    expect(launcher).to_be_visible()
    read = refresh(launcher)
    data = read.json()
    expect(modal).to_be_visible()
    expect(create).to_be_disabled()
    expect(modal.locator(".worktree-head")).to_have_count(0)
    if data["inventory"] is not None:
        assert data["inventory"]["primary"]["head"] is None
        assert data["inventory"]["linked"] == []
    assert writes == []
    checks.append("Visible Project actions opens a read-only Worktrees dialog on unborn repo")

    # Verify normal server ingress gates through a private, disposable host.
    request = read.request.post_data_json
    headers = {"Origin": origin.rstrip("/")}
    anonymous = page.context.browser.new_context()
    try:
        assert anonymous.request.post(origin + "/api/v1/worktree-inventory", data=request, headers=headers).status == 401
        denial = page.request.post(origin + "/api/v1/worktree-inventory", data=request,
                                   headers={"Origin": "https://wrong.invalid"})
        assert denial.status == 403
    finally:
        anonymous.close()
    for invalid in (
        {**request, "projectId": "another-project"},
        {**request, "expectedRevision": request["expectedRevision"] + 1},
    ):
        assert page.request.post(origin + "/api/v1/worktree-inventory", data=invalid, headers=headers).status == 409
    assert page.request.post(origin + "/api/v1/worktree-inventory", data={**request, "path": str(root)},
                             headers=headers).status == 422
    checks.append("Anonymous, wrong-origin, wrong-project, stale-revision and extra path requests rejected")

    # Real repository with private filenames and notes that must not appear in the report.
    git("branch", "-m", "demo-β")
    file = project / "tracked.rs"
    file.write_bytes(b"committed\n")
    git("add", "tracked.rs")
    git("commit", "-qm", "Temporary Git base")
    file.write_bytes(b"staged\n")
    git("add", "tracked.rs")
    file.write_bytes(b"dirty\n")
    (project / "untracked.rs").write_bytes(b"keep me")
    locked = root / "external directory-not-for-ui"
    missing = root / "external missing-not-for-ui"
    detached = root / "external detached-not-for-ui"
    git("worktree", "add", "-qb", "review-β", str(locked), "HEAD")
    git("worktree", "lock", "--reason", "private-lock-note", str(locked))
    git("worktree", "add", "-qb", "missing-branch", str(missing), "HEAD")
    missing.rename(root / "moved fixture")
    git("worktree", "add", "-q", "--detach", str(detached), "HEAD")
    before = primary_state()
    branches = registered()
    read = refresh(modal.locator("#worktree-refresh")).json()
    expect(modal.locator(".worktree-row")).to_have_count(4)
    expect(modal.locator(".worktree-row").filter(has_text="demo-β")).to_contain_text("Primary checkout")
    expect(modal.locator(".worktree-row").filter(has_text="review-β")).to_contain_text("Locked")
    expect(modal.locator(".worktree-row").filter(has_text="missing-branch")).to_contain_text("Missing or stale")
    expect(modal.locator(".worktree-row").filter(has_text="Detached HEAD")).to_contain_text("Linked checkout")
    assert modal.locator(".worktree-head").first.get_attribute("title") == before[0]
    for forbidden in (str(root), str(locked), str(missing), str(detached), "private-lock-note"):
        assert forbidden not in json.dumps(read, ensure_ascii=False)
        assert forbidden not in modal.inner_text()
    assert registered() == branches and primary_state() == before and writes == []
    checks.append("Real primary HEAD, linked/detached, locked and stale registrations; no absolute paths or mutation")

    # Confirm is local and reversible until the final explicit click.
    create.click()
    expect(confirm).to_be_visible()
    expect(confirm.locator("#worktree-base")).to_contain_text(before[0])
    expect(confirm.locator("#worktree-cancel")).to_be_focused()
    page.keyboard.press("Escape")
    expect(confirm).to_be_hidden()
    expect(create).to_be_focused()
    assert writes == [] and registered() == branches
    checks.append("Escape dismisses confirmation with restored keyboard focus and no write")

    # A different Git client advances HEAD while confirmation is visible.
    # --only avoids consuming the fixture's staged/unstaged files.
    create.click()
    git("commit", "-qm", "Independent new HEAD", "--allow-empty", "--only")
    advanced = primary_state()
    assert advanced[0] != before[0]
    with page.expect_response(is_api("worktrees")) as response:
        accept.click()
    assert response.value.status == 409
    expect(modal.locator("#worktree-status")).to_contain_text("No retry")
    expect(create).to_be_disabled()
    assert writes[0]["expectedBaseCommit"] == before[0] and len(writes) == 1
    assert registered() == branches and primary_state() == advanced
    checks.append("Outside Git HEAD change after confirm yields 409 and no checkout or automatic retry")

    refresh(modal.locator("#worktree-refresh"))
    expect(create).to_be_enabled()
    create.click()
    expect(confirm.locator("#worktree-base")).to_contain_text(advanced[0])
    with page.expect_response(is_api("worktrees")) as called:
        accept.click()
    assert called.value.status == 200
    expect(modal.locator("#worktree-status")).to_have_text("Checkout created and verified in Git’s list.")
    new_row = modal.locator(".worktree-row").filter(has_text="Created")
    expect(new_row).to_have_count(1)
    assert new_row.locator("code").get_attribute("title") == advanced[0]
    identity = called.value.json()["createdWorktree"]
    assert identity.startswith("wt-") and identity not in modal.inner_text()
    added, = registered() - branches
    checkout = Path(added)
    assert checkout.parent == root.resolve() and (checkout / "tracked.rs").read_bytes() == b"committed\n"
    assert git("rev-parse", "HEAD", cwd=checkout) == advanced[0]
    assert git("branch", "--show-current", cwd=checkout).startswith("dreaming/profile-")
    assert primary_state() == advanced and len(writes) == 2
    checks.append("Exactly one fresh create uses displayed commit; real Git readback with intact staged, dirty and untracked files")

    # Drop only the browser delivery after the real service has committed a
    # second test checkout. A read refresh must reveal it without a replay.
    known = registered()
    delivered = []

    def lose_write_reply(route):
        reply = route.fetch()
        delivered.append(reply.status)
        route.abort("connectionclosed")

    url = "**/api/v1/worktrees"
    page.route(url, lose_write_reply)
    try:
        create.click()
        accept.click()
        expect(modal.locator("#worktree-status")).to_contain_text("Creation wasn’t confirmed")
        expect(create).to_be_disabled()
    finally:
        page.unroute(url, lose_write_reply)
    assert delivered == [200] and len(writes) == 3
    unknown, = registered() - known
    assert git("rev-parse", "HEAD", cwd=Path(unknown)) == advanced[0]
    read = refresh(modal.locator("#worktree-refresh")).json()
    assert len(read["inventory"]["linked"]) == 5 and len(writes) == 3
    assert primary_state() == advanced
    checks.append("Lost creation receipt is unconfirmed; one manual read discovers the real checkout without replay")

    page.keyboard.press("Escape")
    expect(modal).to_have_count(0)
    expect(project_actions).to_be_focused()
    expect(drafts).to_have_value("Private mission draft β must stay untouched.")
    checks.append("Close restores visible launcher focus and preserves workspace draft")
    return checks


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
                login = browser.new_context()
                connect(login.new_page(), origin, code)
                # Reuse the authorized, disposable browser state in memory only.
                # Fallible video capture never observes the one-time code.
                clip = {"record_video_dir": args.out / "raw"} if os.environ.get("DREAMING_WORKTREES_VIDEO") else {}
                context = browser.new_context(storage_state=login.storage_state(),
                                              viewport={"width": 1280, "height": 800}, **clip)
                login.close()
                page = context.new_page()
                page.on("pageerror", lambda exc: errors.append(exc.name))
                page.goto(origin, wait_until="domcontentloaded")
                checks = exercise(page, origin, root)
                assert not errors, errors
                video = page.video
                context.close()
                if video is not None:
                    video.save_as(args.out / "journey.webm")
                    video.delete()
                result = dict(candidate=args.revision, browser=browser.version,
                              profile=args.profile, server=digest(args.server),
                              wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                              scope="Paired Linux Chromium on disposable Git; not Windows/WebView2",
                              checks=checks)
                (args.out / "cases.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
            finally:
                browser.close()
