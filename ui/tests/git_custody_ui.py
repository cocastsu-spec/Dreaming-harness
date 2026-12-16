"""Read-only UI worktree custody checks. All Git setup is disposable and local."""
import json
import subprocess
import tempfile
from pathlib import Path
from urllib.parse import urlparse

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


CASES = {
    "git.worktrees.detached-select-without-checkout": (
        "An existing detached worktree plus a selected primary branch",
        "Select the detached checkout as a profile default without saving",
        "Friendly label and selected option only. Primary remains on the same branch; no Git or command write."
    ),
    "git.worktrees.same-head-detached-identities-stay-distinct": (
        "Two linked detached worktrees share the same commit",
        "Select the first and then the second in the picker",
        "Both friendly labels carry the same commit abbreviation, but choices retain different IDs."
    ),
    "git.worktrees.locked-omitted-fresh-reopen": (
        "The owner locks a previously visible detached worktree in the disposable repository",
        "Close and reopen Profile after Git applies the lock",
        "A fresh read hides the locked worktree but still shows the other linked branch."
    ),
    "git.worktrees.filter-withholds-create-not-selection": (
        "A local content filter is configured without any command value",
        "Open Profile on a real linked worktree repository",
        "List stays available for explicit selection, but Create is withheld; original checkout unchanged."
    ),
    "git.worktrees.saved-locked-remains-unavailable": (
        "A disposable profile was saved with one of two detached worktrees; its checkout is now locked",
        "Open saved profile after lock",
        "Existing exact value remains as disabled Saved, unavailable; no fallback to same-commit worktree."
    ),
    "git.worktrees.explicit-reselection-updates-saved-binding": (
        "A saved detached choice is currently unavailable after lock; second same-commit worktree exists",
        "Select the available worktree explicitly, save, then reopen",
        "The replacement binding persists under the profile; primary and linked Git bytes unchanged."
    ),
    "git.worktrees.unlocked-reappears-on-fresh-reopen": (
        "An independent Git command releases its own worktree lock",
        "Reopen Profile to resolve current eligibility",
        "The detached worktree returns in the list without selecting it automatically."
    ),
}

def main():
    args = options()
    ids = []
    faults = []
    with tempfile.TemporaryDirectory(prefix="git-ui-") as tmp, sync_playwright() as pw:
        root = Path(tmp)
        project = root / "Dreaming demo β"
        detached = root / "π detached workspace"
        sibling = root / "π same pin other workspace"
        linked = root / "linked directory"
        project.mkdir()
        env = isolated(root)
        def git(*params, cwd=project):
            return subprocess.check_output(["git","-c","core.hooksPath=/dev/null",
                "-c","user.name=Fixture","-c","user.email=fixture@example.invalid",
                *params],cwd=cwd,env=env,text=True).strip()
        git("init","--template=","-q","-b","fixture")
        tracked = project/"tracked.txt"
        tracked.write_text("Initial text\n")
        git("add","--","tracked.txt")
        git("commit","-qm","Fixture commit")
        git("worktree","add","-q","--detach",str(detached),"HEAD")
        git("worktree","add","-q","--detach",str(sibling),"HEAD")
        git("worktree","add","-q","-b","qa-visible",str(linked),"HEAD")
        tracked.write_text("Staged\n")
        git("add","--","tracked.txt")
        tracked.write_text("Unstaged\n")
        untracked = project/"ordinary.txt"
        untracked.write_text("Untracked\n")
        fixtures = [project,detached,sibling,linked]
        def on_disk():
            return [(git("rev-parse","HEAD",cwd=p), git("status","--porcelain",cwd=p),
                git("diff","--cached",cwd=p),git("diff",cwd=p),
                (p/"tracked.txt").read_bytes()) for p in fixtures] + [untracked.read_bytes()]
        snapshot = on_disk()
        head = snapshot[0][0]
        assert git("branch","--show-current")=="fixture"
        browser = pw.chromium.launch(executable_path=args.chromium,headless=True,
                                    chromium_sandbox=True,env=env,
                                    args=["--disable-background-networking"])
        try:
            with service(args, root) as (origin, code):
                page=browser.new_page()
                page.on("pageerror",lambda e:faults.append(e.name))
                connect(page,origin,code)
                posts=[]
                page.on("request",lambda r:posts.append(urlparse(r.url).path) if r.method=="POST" else None)
                page.locator("nav [data-action=profiles]").click()
                modal=page.locator("#profile-editor")
                tree=modal.locator("#worktree")
                add=page.locator('aside [data-action="profile.create"]')
                known=[]
                def view(trigger=add, expected="none"):
                    trigger.click()
                    expect(tree).to_be_enabled()
                    expect(tree).to_have_value(expected)
                    # Do not assert against the partial projection while a
                    # newly opened editor is still loading fresh local options.
                    expect(tree.locator("option").filter(has_text="qa-visible")).to_have_count(1)
                    known[:]=tree.locator("option:not([disabled])").all_text_contents()
                    assert "qa-visible" in known and str(root) not in tree.inner_html()
                    return modal.locator("#new-worktree summary")
                view()
                labels = [s for s in known if s.startswith(f"Detached {head[:8]} · ")]
                assert len(labels)==2 and len(set(labels))==2
                # Resolve sorted by fixture Git worktree listings, not text
                # position/arrival. The sibling is named "same pin other".
                label,sister = labels
                tree.select_option(label=label)
                pinned_first=tree.input_value()
                expect(modal.locator("#worktree-note")).to_contain_text("Profile only")
                tree.select_option(label=sister)
                pinned_other=tree.input_value()
                assert pinned_first!=pinned_other and git("rev-parse","HEAD",cwd=sibling)==head
                ids.append("git.worktrees.same-head-detached-identities-stay-distinct")
                tree.select_option(label=label)
                assert git("branch","--show-current")=="fixture" and on_disk()==snapshot
                ids.append("git.worktrees.detached-select-without-checkout")
                modal.locator("#new-id").fill("qa-custody")
                modal.locator("#profile-name").fill("Custody fixture")
                modal.locator("#profile-prompt").fill("Choose an existing worktree")
                modal.get_by_role("button",name="Save profile").click()
                profile=page.locator("aside article").filter(has_text="Custody fixture")
                edit=profile.locator('[data-action="profile.edit"]')
                expect(profile).to_contain_text("v1")
                git("worktree","lock",str(detached))
                view()
                # Git sorts these two baseline paths by creation order;
                # determine which checkout corresponds to this lock directly.
                retired = next(item for item in labels if item not in known)
                assert len([x for x in labels if x in known])==1
                if retired!=label:
                    page.keyboard.press("Escape")
                    git("worktree","unlock",str(detached))
                    git("worktree","lock",str(sibling))
                    view()
                assert label not in known and sister in known and on_disk()==snapshot
                ids.append("git.worktrees.locked-omitted-fresh-reopen")
                page.keyboard.press("Escape")
                view(edit,pinned_first)
                unavailable=tree.locator("option:checked")
                assert unavailable.evaluate("e => e.disabled && e.selected")
                expect(unavailable).to_contain_text("Saved, unavailable")
                assert sister in known and on_disk()==snapshot
                ids.append("git.worktrees.saved-locked-remains-unavailable")
                tree.select_option(label=sister)
                modal.get_by_role("button",name="Save profile").click()
                expect(profile).to_contain_text("v2")
                view(edit,pinned_other)
                assert tree.locator("option:checked").evaluate("e => !e.disabled && e.selected")
                assert tree.input_value()==pinned_other and on_disk()==snapshot
                ids.append("git.worktrees.explicit-reselection-updates-saved-binding")
                page.keyboard.press("Escape")
                git("config","--local","filter.invalid.required","true")
                disclosure = view()
                expect(disclosure).to_have_count(0)
                expect(modal.locator("#create-worktree")).to_have_count(0)
                tree.select_option(label="qa-visible")
                expect(modal.locator("#worktree-note")).to_contain_text("Profile only")
                assert on_disk()==snapshot
                ids.append("git.worktrees.filter-withholds-create-not-selection")
                page.keyboard.press("Escape")
                git("config","--local","--unset","filter.invalid.required")
                git("worktree","unlock",str(detached if retired==label else sibling))
                view()
                assert label in known and on_disk()==snapshot
                ids.append("git.worktrees.unlocked-reappears-on-fresh-reopen")
                page.keyboard.press("Escape")
                assert len(ids)==len(CASES)==7 and not faults
                assert set(posts)=={"/api/v1/profile-options","/api/v1/profile-detail","/api/v1/commands"}
                assert posts.count("/api/v1/commands")==2
                assert posts.count("/api/v1/profile-detail")==2
        finally:
            browser.close()
        build={"server":digest(args.server),"wasm":digest(args.dist/"dreaming_web_bg.wasm")}
        out=[]
        for key,(setup,action,expected) in CASES.items():
            assert key in ids
            out.append({"id":key,"workflow":"Git worktree choice","setup":setup,
                        "action":action,"expected":expected,"candidate":args.revision,
                        "build":build,"driver":"git_custody_ui.main",
                        "environment":f"Linux Chromium {browser.version}, REAL_GIT_DISPOSABLE",
                        "state":"PASS","observed":expected,"runs":1})
        (args.out/"coverage.json").write_text(json.dumps(out,ensure_ascii=False,indent=2)+"\n")
        print("PASS: seven Git UI custody and profile states; no checkout write")

if __name__=="__main__":
    main()
