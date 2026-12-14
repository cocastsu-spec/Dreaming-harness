"""Real Rust host and WASM, with the repo's separate stdio protocol fixture.
No paid provider sessions, credentials, stubbed HTTP, or mock frontend.
"""
import json
import os
import subprocess
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def profiles(page):
    page.locator('nav [data-action=profiles]').click()
    for role in ["engineer", "reviewer", "lead"]:
        page.locator('aside [data-action="profile.create"]').click()
        editor = page.locator("#profile-editor")
        editor.locator("#new-id").fill("native-" + role)
        editor.locator("#profile-name").fill("Project " + role)
        editor.locator("[data-field=profile-role]").select_option(role)
        editor.locator("#profile-prompt").fill("Read only the granted project files.")
        editor.locator('input[name=runtime][value="codex"]').check()
        expect(editor.locator("#worktree")).to_have_value("mission")
        expect(editor.locator("#provider_instance")).to_have_value("codex")
        editor.locator("#model").fill("fixture")
        if role == "engineer":
            editor.locator("[data-field=profile-mode]").select_option("ask")
        for grant in (["read", "write"] if role == "engineer" else ["read"]):
            editor.locator("#add-grant").click()
            editor.locator("[data-field=grant-type]").last.select_option(grant)
            editor.locator("[data-field=resource]").last.fill("tracked:src/lib.rs")
        editor.locator("button[type=submit]").click()
        expect(editor).to_have_count(0)
    page.locator('aside [data-action=inspect]').click()
    page.locator("#lead").select_option("native-lead")
    expect(page.locator("#start-info")).to_contain_text("Codex team")
    expect(page.locator(".composer button.primary")).to_be_enabled()


def main():
    args = options()
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-", "_").startswith("process_loopback_"), "Use cargo's process_loopback test binary"
    with tempfile.TemporaryDirectory(prefix="dreaming-chat-") as folder, sync_playwright() as pw:
        root = Path(folder)
        project = root / "Dreaming demo β"
        (project / "src").mkdir(parents=True)
        (project / "src" / "lib.rs").write_text("fn main() {}\n", encoding="utf-8")
        for command in (["init", "-q"], ["add", "src/lib.rs"], ["commit", "-q", "-m", "Base"]):
            subprocess.run(["git", "-c", "user.email=test@example.invalid", "-c", "user.name=Local test", *command],
                           cwd=project, env=isolated(root), check=True)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        page = browser.new_page(viewport={"width": 1370, "height": 900})
        errors = []
        page.on("pageerror", lambda exc: errors.append(str(exc)))
        with service(args, root, process_fixture=fixture) as (origin, token):
            connect(page, origin, token)
            page.keyboard.press("Alt+c")
            expect(page.locator("#chat-provider")).to_have_value("codex")
            expect(page.locator("#message")).to_be_editable()
            page.screenshot(path=args.out / "chat-home.png")

            def send(text):
                page.locator("#message").fill(text)
                page.keyboard.press("Control+Enter")

            page.locator("#chat-model").fill("fixture")
            page.locator("#chat-effort").select_option("low")
            send("allow")
            expect(page.locator(".approval")).to_be_visible()
            page.screenshot(path=args.out / "approval.png")
            page.locator('[data-action="chat.allow"]').click()
            expect(page.locator(".answer p")).to_have_text("OK 字")
            send("deny")
            page.locator('[data-action="chat.decline"]').click()
            expect(page.locator(".answer p")).to_have_count(2)
            page.locator("#message").fill("Private thread draft β")
            page.keyboard.press("Alt+c")
            expect(page.locator("#message")).to_have_value("")
            page.locator("#chat-provider").select_option("claude")
            page.locator("#chat-model").fill("fixture")
            send("initial")
            expect(page.locator(".chat-state .status")).to_have_text("completed")
            send("continue")
            expect(page.locator(".answer p")).to_have_count(2)
            # Keep the bounded project rail stable across direct switches.
            # Only the visible thread, draft and recipient may be active.
            expect(page.locator(".chat-state .status")).to_have_text("completed")
            page.locator("#message").fill("Different Claude draft")
            page.locator("#message").evaluate("e => e.setSelectionRange(2,10,'backward')")
            page.evaluate("""() => {
                window.switchRail = document.querySelector('#chat-list');
                window.priorFeed = document.querySelector('#feed');
            }""")
            codex = page.locator("#chat-list .row").filter(has_text="allow")
            claude = page.locator("#chat-list .row").filter(has_text="initial")
            codex.click()
            assert page.evaluate("switchRail === document.querySelector('#chat-list') && !priorFeed.isConnected")
            expect(page.locator("#chat-list [aria-current=true]")).to_have_count(1)
            expect(codex).to_have_attribute("aria-current", "true")
            expect(page.locator("#mission-title")).to_have_text("allow")
            expect(page.locator("#message")).to_be_focused()
            expect(page.locator("#message")).to_have_value("Private thread draft β")
            expect(page.locator(".chat-state strong")).to_have_text("Codex")
            claude.focus()
            page.keyboard.press("Enter")
            expect(page.locator("#message")).to_have_value("Different Claude draft")
            expect(page.locator("#message")).to_be_focused()
            assert page.locator("#message").evaluate("e => e.selectionStart===2 && e.selectionEnd===10 && e.selectionDirection==='backward'")
            expect(page.locator(".chat-state strong")).to_have_text("Claude")
            expect(page.locator("#chat-history .decision")).to_have_count(0)
            expect(claude).to_have_attribute("aria-current", "true")
            codex.click()
            expect(page.locator("#message")).to_have_value("Private thread draft β")
            send("interrupt")
            page.locator('[data-action="chat.interrupt"]').click()
            expect(page.locator(".chat-state .status")).to_have_text("interrupted")
            expect(page.locator("#message")).to_have_count(0)
            page.emulate_media(color_scheme="dark")
            page.screenshot(path=args.out / "chat-stopped-dark.png")
            page.set_viewport_size({"width": 390, "height": 740})
            assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
            page.screenshot(path=args.out / "chat-narrow.png")
            page.set_viewport_size({"width": 1370, "height": 900})
            page.emulate_media(color_scheme="light")
            page.keyboard.press("Alt+n")
            profiles(page)
            page.screenshot(path=args.out / "mission-team.png")
            page.locator("#lead").select_option("local-planning")
            page.locator("#objective").fill("Review the repository and report risks")
            page.keyboard.press("Control+Enter")
            page.locator('[data-action=stop]').click()
            expect(page.locator(".run-heading .status")).to_have_text("stopped")
            page.reload()
            expect(page.locator("#chat-list .row")).to_have_count(2)
            page.locator("#chat-list .row").filter(has_text="initial").click()
            expect(page.locator(".answer p")).to_have_count(2)
            page.context.clear_cookies()
            page.locator('header [data-action=refresh]').click()
            expect(page.locator("#token")).to_be_visible()
            expect(page.locator("#chat-history")).to_have_count(0)
        assert not errors, errors
        report = {"candidate": args.revision, "profile":args.profile, "browser":browser.version,
                  "serverSha256":digest(args.server), "wasmSha256":digest(args.dist / "dreaming_web_bg.wasm"),
                  "processFixtureSha256":digest(fixture), "nativeModel":False,
                  "passed":["approval and decline", "Codex and Claude continuation", "thread draft isolation",
                            "same-rail chat switch", "keyboard provider, draft and selection isolation",
                            "interrupt", "narrow viewport", "native roster setup", "local mission start/stop",
                            "reload history", "access revocation"]}
        (args.out / "cases.json").write_text(json.dumps(report,indent=2), encoding="utf-8")
        print("Browser chat checks passed")
        browser.close()


if __name__ == "__main__":
    main()
