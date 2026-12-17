"""Explicit local branch choices against real disposable Git; no remote or provider."""
import json
import os
import subprocess
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from worktree_cleanup_preview import Fixture, open_manager
from worktrees_manager import is_api


if __name__ == "__main__":
    args = options()
    checks = []
    with tempfile.TemporaryDirectory() as folder, sync_playwright() as pw:
        f = Fixture(Path(folder))
        with service(args, f.root) as (origin, code):
            f.setup()
            old = f.git("rev-parse", "HEAD")
            branch = "topic/older-β"
            f.git("branch", branch, old)
            f.git("branch", "fixture-vanished", old)
            f.git("tag", "fixture-tag", old)
            f.git("symbolic-ref", "refs/heads/fixture-symbolic", "refs/heads/" + branch)
            f.git("update-ref", "refs/remotes/fixture/remote-only", old)
            tracked = f.project / "tracked.rs"
            tracked.write_bytes(b"selected branch snapshot\n")
            f.git("commit", "-qam", "Intermediate branch base")
            middle = f.git("rev-parse", "HEAD")
            tracked.write_bytes(b"latest primary snapshot\n")
            f.git("commit", "-qam", "Distinct current primary")
            primary = f.git("rev-parse", "HEAD")
            primary_branch = f.git("symbolic-ref", "HEAD")
            assert len({old, middle, primary}) == 3

            browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                         env=isolated(f.root), args=["--disable-background-networking"])
            try:
                login = browser.new_context()
                connect(login.new_page(), origin, code)
                clip = (
                    {"record_video_dir": args.out / "raw", "record_video_size": {"width": 1280, "height": 800}}
                    if os.environ.get("DREAMING_WORKTREES_VIDEO") else {}
                )
                context = browser.new_context(storage_state=login.storage_state(),
                                              viewport={"width": 1280, "height": 800}, **clip)
                login.close()
                page = context.new_page()
                page.goto(origin, wait_until="domcontentloaded")

                def show_for_viewer():
                    if clip:
                        page.wait_for_timeout(1250)

                modal, initial = open_manager(page)
                base_list = initial["localBases"]
                assert base_list["available"] and not base_list["truncated"]
                rows = {r["label"]: r for r in base_list["branches"]}
                chosen = rows[branch]
                assert chosen["commit"] == old
                assert not ({"fixture-tag", "remote-only", "fixture-symbolic", "fixture/remote-only"} & rows.keys())
                assert "reference" not in chosen and chosen["id"].startswith("base-")
                write_calls = []
                page.on("request", lambda r: write_calls.append(r.post_data_json) if is_api("worktrees")(r) else None)
                picker = modal.locator("#worktree-base-ref")
                new = modal.locator("#worktree-create")
                run = modal.locator("#worktree-create-now")
                base = modal.locator("#worktree-base")
                registered = f.listed()
                new.click()
                expect(picker).to_have_value("head")
                expect(base).to_contain_text(primary)
                picker.select_option(chosen["id"])
                expect(base).to_contain_text(branch)
                expect(base).to_contain_text(old)
                show_for_viewer()
                assert write_calls == [] and f.listed() == registered
                checks.append("Visible local-only dropdown shows exact selected commit and keeps HEAD as default")

                # Ordinary Git advances only that fixture branch after the UI
                # displayed it, without changing the current project branch.
                f.git("update-ref", "refs/heads/" + branch, middle, old)
                with page.expect_response(is_api("worktrees")) as stale:
                    run.click()
                assert stale.value.status == 409
                assert write_calls == [stale.value.request.post_data_json]
                assert write_calls[0]["expectedBaseRef"] == chosen["id"]
                assert write_calls[0]["expectedBaseCommit"] == old
                expect(modal.locator("#worktree-status")).to_contain_text("No retry")
                show_for_viewer()
                assert f.listed() == registered and f.git("rev-parse", "HEAD") == primary
                checks.append("Moved branch is refused without checkout or retry despite unchanged primary HEAD")

                with page.expect_response(is_api("worktree-inventory")) as refreshed:
                    modal.locator("#worktree-refresh").click()
                exact = next(x for x in refreshed.value.json()["inventory"]["localBases"]["branches"] if x["id"] == chosen["id"])
                assert exact["commit"] == middle
                new.click()
                expect(picker).to_have_value("head")
                picker.select_option(exact["id"])
                expect(base).to_contain_text(middle)
                with page.expect_response(is_api("worktrees")) as created:
                    run.click()
                assert created.value.status == 200
                expect(modal.locator("#worktree-status")).to_have_text("Checkout created and verified in Git’s list.")
                new_row = modal.locator(".worktree-row").filter(has_text="Created")
                expect(new_row).to_contain_text("Dreaming creation verified")
                assert new_row.locator(".worktree-head").get_attribute("title") == middle
                created_path, = f.listed() - registered
                assert f.git("rev-parse", "HEAD", cwd=created_path) == middle
                assert (created_path / "tracked.rs").read_bytes() == b"selected branch snapshot\n"
                assert f.git("symbolic-ref", "HEAD") == primary_branch
                assert tracked.read_bytes() == b"latest primary snapshot\n"
                show_for_viewer()
                checks.append("Real private checkout contains the selected non-HEAD commit; primary branch and files stay intact")

                # Only the test's unused branch is forgotten by Git between
                # confirmation and dispatch. The app must not substitute HEAD.
                vanished = rows["fixture-vanished"]
                new.click()
                picker.select_option(vanished["id"])
                f.git("update-ref", "-d", "refs/heads/fixture-vanished", old)
                n = len(write_calls)
                with page.expect_response(is_api("worktrees")) as missing:
                    run.click()
                assert missing.value.status == 409 and len(write_calls) == n + 1
                assert f.listed() == registered | {created_path}
                checks.append("A vanished local ref never falls back to the primary head")

                refs = "".join(f"create refs/heads/zz-bound-{i:03} {primary}\n" for i in range(105))
                subprocess.run(["git", "update-ref", "--stdin"], cwd=f.project,
                               env=isolated(f.root), input=refs, text=True, check=True)
                with page.expect_response(is_api("worktree-inventory")) as limited:
                    modal.locator("#worktree-refresh").click()
                catalog = limited.value.json()["inventory"]["localBases"]
                assert catalog["truncated"] and 1 <= len(catalog["branches"]) <= 96
                new.click()
                expect(modal.locator("#worktree-base-choice")).to_contain_text("first 96 local refs")
                expect(picker).to_have_value("head")
                page.set_viewport_size({"width": 360, "height": 575})
                assert picker.evaluate("e => e.getBoundingClientRect().right <= innerWidth")
                assert base.evaluate("e => e.scrollWidth <= e.clientWidth")
                checks.append("Oversized ref list is bounded and explained; branch and commit fit a narrow viewport")

                video = page.video
                context.close()
                if video is not None:
                    video.save_as(args.out / "journey.webm")
                    video.delete()
                report = dict(candidate=args.revision, browser=browser.version, profile=args.profile,
                              server=digest(args.server), wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                              checks=checks, scope="Linux Chromium + local Git; no remote or Windows run")
                (args.out / "cases.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
            finally:
                browser.close()
