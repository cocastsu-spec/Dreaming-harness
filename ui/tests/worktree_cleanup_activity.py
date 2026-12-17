"""Busy checkouts in a disposable Git project. Uses no live service credentials."""
import json
import os
import re
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from worktree_cleanup_preview import Fixture, create, inspect, open_manager


if __name__ == "__main__":
    args = options()
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-", "_").startswith("process_loopback_")
    with tempfile.TemporaryDirectory() as folder, sync_playwright() as pw:
        f = Fixture(Path(folder))
        with service(args, f.root, process_fixture=fixture) as (origin, code):
            f.setup()
            browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                         chromium_sandbox=True, env=isolated(f.root),
                                         args=["--disable-background-networking"])
            try:
                login = browser.new_context()
                connect(login.new_page(), origin, code)
                clip = (
                    {"record_video_dir": args.out / "raw",
                     "record_video_size": {"width": 1280, "height": 800}}
                    if os.environ.get("DREAMING_WORKTREES_VIDEO") else {}
                )
                context = browser.new_context(storage_state=login.storage_state(),
                                              viewport={"width": 1280, "height": 800}, **clip)
                login.close()
                page = context.new_page()
                page.goto(origin, wait_until="domcontentloaded")

                def hold_video(ms):
                    # Presentation only, never used to await correctness.
                    if clip:
                        page.wait_for_timeout(ms)

                modal, _ = open_manager(page)
                target = create(page, modal, f)
                hold_video(1200)
                modal.locator("#worktree-close").click()
                page.locator('nav [data-action="chat.new"]').click()
                page.locator("#chat-model").fill("fixture")
                page.locator("#message").fill("allow")
                page.keyboard.press("Control+Enter")
                expect(page.locator(".approval")).to_be_visible()
                hold_video(1100)
                modal, _ = open_manager(page)
                row = inspect(page, modal)[target["branch"]]
                assert row["verifiedCreation"] and row["cleanupState"] == "active"
                expect(modal.locator(".worktree-row").filter(has_text=target["branch"])).to_contain_text("active or resumable work")
                hold_video(1700)
                modal.locator("#worktree-close").click()
                page.locator('[data-action="chat.decline"]').click()
                # This fixture may report a failed terminal outcome after a
                # declined command. The protection concerns whether work is
                # still active, not whether the fixture's turn succeeded.
                expect(page.locator(".chat-state .status")).to_have_text(re.compile("^(completed|failed)$"))

                # This is an ordinary empty Git lock fixture, not a request to
                # clear an operator's lock. Preview must leave it alone.
                lock = f.project / ".git" / "refs" / "heads" / (target["branch"] + ".lock")
                with lock.open("xb") as file:
                    file.write(b"private fixture lock")
                before = (f.listed(), f.git("show-ref"), f.store())
                modal, _ = open_manager(page)
                assert inspect(page, modal)[target["branch"]]["cleanupState"] == "git_busy"
                assert lock.read_bytes() == b"private fixture lock"
                assert (f.listed(), f.git("show-ref"), f.store()) == before
                hold_video(1700)
                lock.unlink()
                assert inspect(page, modal)[target["branch"]]["cleanupState"] == "read_only_candidate"
                assert (f.listed(), f.git("show-ref"), f.store()) == before
                hold_video(1800)

                # Defensive policy control: this key has no path, executable
                # or command value. The app must withhold its verdict without
                # copying original configuration or exposing the key.
                f.git("config", "--local", "filter.preview-disabled.required", "false")
                observed = inspect(page, modal)
                assert observed[target["branch"]]["cleanupState"] == "config_unsupported"
                expect(modal.locator(".worktree-row").filter(has_text=target["branch"])).to_contain_text("configuration is not supported")
                assert "preview-disabled" not in modal.inner_text() and "preview-disabled" not in json.dumps(observed)
                assert (f.listed(), f.git("show-ref"), f.store()) == before
                hold_video(1700)
                f.git("config", "--local", "--unset", "filter.preview-disabled.required")
                assert inspect(page, modal)[target["branch"]]["cleanupState"] == "read_only_candidate"
                result = dict(candidate=args.revision, browser=browser.version, profile=args.profile,
                              server=digest(args.server), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                              fixture=digest(fixture),
                              checks=["Live controlled-provider approval prevents an idle cleanup preview",
                                      "Settled chat with a branch ref lock remains blocked; lock untouched",
                                      "Removing the disposable test lock only outside app changes the read-only verdict",
                                      "A harmless unsupported filter setting withholds status without returning its name; normal settings recover"])
                video = page.video
                context.close()
                if video is not None:
                    video.save_as(args.out / "journey.webm")
                    video.delete()
                (args.out / "cases.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
            finally:
                browser.close()
