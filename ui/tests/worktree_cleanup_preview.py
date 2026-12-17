"""Non-destructive real Git/provenance preview. Never opens a user repository."""
import json
import sqlite3
import subprocess
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from worktrees_manager import is_api


class Fixture:
    def __init__(self, root):
        self.root = root
        self.project = root / "Dreaming demo β"

    def git(self, *args, cwd=None):
        return subprocess.check_output(
            ["git", "-c", "user.name=Local test", "-c", "user.email=test@example.invalid", *args],
            cwd=cwd or self.project, env=isolated(self.root), text=True,
        ).strip()

    def listed(self):
        raw = self.git("worktree", "list", "--porcelain", "-z")
        return {
            Path(row.split("\0", 1)[0].removeprefix("worktree "))
            for row in raw.split("\0\0") if row
        }

    def store(self):
        database = self.root / "data" / "dreaming.sqlite3"
        with sqlite3.connect(database.as_uri() + "?mode=ro", uri=True) as db:
            return tuple(
                db.execute(f"SELECT * FROM {table} ORDER BY 1").fetchall()
                for table in ("linked_checkout_receipts", "workspace", "chat", "receipts", "effects")
            )

    def setup(self):
        (self.project / ".gitignore").write_text("ignored-local.data\n", encoding="utf-8")
        (self.project / "tracked.rs").write_bytes(b"committed\n")
        self.git("add", "--", ".gitignore", "tracked.rs")
        self.git("commit", "-qm", "Independent fixture base")
        self.git("worktree", "add", "-qb", "dreaming/profile-9876543210abcdef",
                 str(self.root / "external-unverified"), "HEAD")


def open_manager(page):
    page.locator("#project-actions").click()
    with page.expect_response(is_api("worktree-inventory")) as read:
        page.locator('#workspace-actions [data-id="worktree-manager"]').click()
    assert read.value.status == 200
    return page.locator("#worktree-manager"), read.value.json()["inventory"]


def create(page, modal, f):
    before = f.listed()
    modal.locator("#worktree-create").click()
    with page.expect_response(is_api("worktrees")) as confirming:
        modal.locator("#worktree-create-now").click()
    assert confirming.value.status == 200
    expect(modal.locator("#worktree-status")).to_have_text("Checkout created and verified in Git’s list.")
    row = modal.locator(".worktree-row").filter(has_text="Created")
    expect(row).to_contain_text("Dreaming creation verified")
    created, = f.listed() - before
    return {
        "branch": f.git("branch", "--show-current", cwd=created),
        "path": created,
        "id": confirming.value.json()["createdWorktree"],
    }


def inspect(page, modal):
    with page.expect_response(is_api("worktree-inventory")) as read:
        modal.locator("#worktree-preview").click()
    expect(modal.locator("#worktree-status")).to_have_text("Cleanup preview ready. Nothing was removed.")
    assert read.value.status == 200 and read.value.request.post_data_json["previewCleanup"] is True
    return {x["branch"]: x for x in read.value.json()["inventory"]["linked"]}


def proof_rows(f, modal, rows, expected):
    for branch, (owned, key, text) in expected.items():
        row = rows[branch]
        assert (row["verifiedCreation"], row["cleanupState"]) == (owned, key), row
        expect(modal.locator(".worktree-row").filter(has_text=branch).locator(".worktree-reason")).to_contain_text(text)
    assert str(f.root) not in json.dumps(rows, ensure_ascii=False)
    expect(modal.get_by_role("button", name="Remove", exact=True)).to_have_count(0)
    expect(modal.get_by_role("button", name="Delete", exact=True)).to_have_count(0)


def pin(page, modal, item):
    modal.locator("#worktree-close").click()
    page.locator('nav [data-action="profiles"]').click()
    page.locator('aside [data-action="profile.create"]').click()
    editor = page.locator("#profile-editor")
    tree = editor.locator("select#worktree")
    expect(tree).to_be_enabled()
    editor.locator("#new-id").fill("preview-keep")
    editor.locator("#profile-name").fill("Keep this checkout")
    editor.locator("#profile-prompt").fill("This planning profile retains the checkout.")
    tree.select_option(item["id"])
    with page.expect_response(is_api("commands")) as saved:
        editor.locator("button[type=submit]").click()
    assert saved.value.status == 200
    expect(editor).to_have_count(0)


if __name__ == "__main__":
    args = options()
    checks = []
    with tempfile.TemporaryDirectory() as folder, sync_playwright() as pw:
        f = Fixture(Path(folder))
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     env=isolated(f.root), args=["--disable-background-networking"])
        try:
            with service(args, f.root) as (origin, code):
                f.setup()
                context = browser.new_context()
                page = context.new_page()
                connect(page, origin, code)
                modal, inventory = open_manager(page)
                assert inventory["linked"][0]["verifiedCreation"] is False
                clean, ignored, unmerged, locked, referenced, moved = [create(page, modal, f) for _ in range(6)]
                assert len(f.store()[0]) == 6
                assert not list((f.project / ".git" / "worktrees").glob("*/dreaming-owner*"))
                assert all(not p.name.startswith("dreaming-owner") for item in
                           (clean, ignored, unmerged, locked, referenced, moved) for p in item["path"].iterdir())
                # Ordinary status looks clean with an ignored file. Preview must
                # see the file and leave its bytes untouched.
                (ignored["path"] / "ignored-local.data").write_bytes(b"private ignored fixture")
                assert f.git("status", "--porcelain", cwd=ignored["path"]) == ""
                f.git("commit", "-qm", "Unmerged fixture commitment", "--allow-empty", cwd=unmerged["path"])
                f.git("worktree", "lock", "--reason", "fixture lock", str(locked["path"]))
                f.git("worktree", "move", str(moved["path"]), str(f.root / "moved-checkout"))
                pin(page, modal, referenced)
                modal, _ = open_manager(page)
                expected = {
                    clean["branch"]: (True, "read_only_candidate", "Removal is not available."),
                    ignored["branch"]: (True, "ignored_or_dirty", "ignored or changed files"),
                    unmerged["branch"]: (True, "not_included", "not proven included"),
                    locked["branch"]: (True, "locked", "checkout is locked"),
                    referenced["branch"]: (True, "profile_reference", "saved profile"),
                    moved["branch"]: (False, "unverified", "no verified Dreaming creation receipt"),
                    "dreaming/profile-9876543210abcdef": (False, "unverified", "no verified Dreaming creation receipt"),
                }
                before = (f.listed(), f.git("show-ref"), f.store())
                proof_rows(f, modal, inspect(page, modal), expected)
                assert (f.listed(), f.git("show-ref"), f.store()) == before
                assert (ignored["path"] / "ignored-local.data").read_bytes() == b"private ignored fixture"
                checks.extend([
                    "New registered checkouts have immutable durable receipts; external names and moved registrations are not adopted",
                    "Ignored file blocks a normal-status-clean checkout and is untouched",
                    "Unmerged, locked and profile-referenced checkout each has the correct reason",
                    "Preview changes no checkout registration, Git ref, app record or conversation history; no removal action",
                ])
                context.close()

            # Fresh process, fresh native lookup, same private database. No
            # credentials or prior browser state are persisted by the test.
            with service(args, f.root) as (origin, code):
                context = browser.new_context()
                page = context.new_page()
                connect(page, origin, code)
                modal, inventory = open_manager(page)
                linked = {x["branch"]: x for x in inventory["linked"]}
                assert linked[clean["branch"]]["verifiedCreation"]
                assert linked[clean["branch"]]["cleanupState"] == "not_reviewed"
                assert not linked[moved["branch"]]["verifiedCreation"]
                proof_rows(f, modal, inspect(page, modal), expected)
                assert f.listed() == before[0] and f.git("show-ref") == before[1]
                assert f.store() == before[2]
                checks.append("Fresh Rust process restores genuine provenance and repeats non-destructive preview")
                context.close()
        finally:
            browser.close()
    result = dict(candidate=args.revision, browser=browser.version, profile=args.profile,
                  server=digest(args.server), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                  scope="Linux Chromium, disposable isolated Git; no Windows run or deletion",
                  checks=checks)
    (args.out / "cases.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
