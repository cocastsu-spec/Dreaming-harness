"""Show a controlled edit's real results after private host restart.

This is a paired readback of a fixed local task, not a Windows session and
not an autonomous provider. The actor, task and test runner are fixed by the
controlled_edit Rust target. The browser never receives a workspace grant.
"""
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import tempfile

from playwright.sync_api import expect, sync_playwright

from browser import digest, isolated, options, service
from core_journey import record, require, visible

TASK = "Fix the invoice total and add a regression."


def exercise(page, origin, case):
    calls = []
    page.on("request", lambda req: calls.append(req.method) if req.method != "GET" else None)
    page.goto(origin, wait_until="domcontentloaded")
    row = page.locator("#chat-list .row")
    expect(row).to_have_count(1)
    expect(row).to_have_attribute("title", TASK)
    row.click()
    history = page.locator("#chat-history")
    request = history.locator(".objective")
    expect(request).to_have_text(TASK)
    # A restored transcript opens at the latest message. Reveal its beginning for review.
    request.scroll_into_view_if_needed()
    expect(page.locator(".chat-access")).to_contain_text("only in the desktop app")
    expect(page.locator("#chat-mode")).to_have_count(0)
    expect(page.locator(".chat-composer button.primary")).to_be_disabled()
    api = origin.rstrip("/") + "/api/v1/chat"
    state = page.context.request.get(api).json()
    thread, = state["threads"]
    require(not state["workspaceWriteAvailable"] and thread["mode"] == "workspace-write",
            "Wrong owner scope")
    require(thread["profile"]["id"] == "builder" and thread["profile"]["version"] == 1,
            "Wrong profile pin")
    page.wait_for_timeout(850)
    visible(request)
    case("edit-restored", "Open the controlled task after a private host restart",
         "Saved question and profile v1; no edit grant, no automatic send",
         authorized=state["workspaceWriteAvailable"], profile=thread["profile"]["version"])

    def inspect(kind, index, phrase):
        tool = history.locator(f'.tool[data-kind="{kind}"]').nth(index)
        top = tool.locator(":scope > summary")
        top.click()
        code = tool.locator("code")
        expect(code).to_have_count(1)
        expect(code).to_contain_text(phrase)
        code.scroll_into_view_if_needed()
        page.wait_for_timeout(975)
        expect(code).to_be_in_viewport(ratio=0.98)
        content = code.text_content()
        top.click()
        return content

    command = "/usr/bin/python3 -I -B -S check.py"
    inspect("command", 0, command)
    red = inspect("result", 0, "FAIL bulk.json: expected 8 cents, got 6")
    require("failed · exit 1" in red, "No actual failed command")
    case("edit-red", "Inspect the first command and failing assertion",
         "Actual nonzero test result and incorrect line total persisted", result=red)

    files = inspect("files", -1, "tie.json")
    require("pricing.py\nsuite.json\ntie.json" in files, "Missing modified files")
    diff = history.locator('.tool[data-kind="diff"]')
    diff.locator(":scope > summary").click()
    code = diff.locator("code")
    expected, = [m["text"][5:] for m in thread["messages"]
                 if m["role"] == "tool" and m["text"].startswith("Diff\n")]
    require("".join(code.all_text_contents()) == expected, "Reported patch differs from transcript")
    sections = diff.locator(".diff-file")
    if sections.count():
        expect(sections).to_have_count(3)
    for i, phrase in enumerate(("+    cents = Decimal(price) * 100 * quantity",
                                '+["basic.json", "bulk.json", "tie.json"]', '+["0.125", 5, 62]')):
        if sections.count():
            summary = sections.nth(i).locator("summary")
            summary.click()
            current = sections.nth(i).locator("code")
        else:
            current = code
        line = current.locator(".add").filter(has_text=phrase)
        line.scroll_into_view_if_needed()
        page.wait_for_timeout(950)
        expect(line).to_be_in_viewport(ratio=0.95)
        if sections.count():
            summary.click()
    diff.locator(":scope > summary").click()
    case("edit-diff", "Review source, manifest and the new tie-even regression",
         "Three reported changes match this disposable repo, including the new file",
         files=files, patchSha256=hashlib.sha256(expected.encode()).hexdigest())

    inspect("command", 1, command)
    green = inspect("result", 1, "PASS tie.json: 62 cents")
    require("completed · exit 0" in green and "PASS bulk.json: 8 cents" in green,
            "Original regression was not rerun")
    final = history.locator(".answer p")
    expect(final).to_have_text("Controlled run: one failing line fixed. All three checks now pass.")
    final.scroll_into_view_if_needed()
    page.wait_for_timeout(850)
    visible(final)
    require(not calls and page.context.request.get(api).json()["threads"] == [thread],
            "Review modified the transcript or attempted a write")
    case("edit-green", "Inspect second command and final result",
         "Both previous checks and the new regression pass without replay", result=green, writes=len(calls))


def main():
    args = options()
    require(re.fullmatch("[0-9a-f]{40}", args.revision), "Use full product revision")
    fixture = Path(os.environ["DREAMING_CONTROLLED_EDIT"]).resolve(strict=True)
    require(fixture.name.startswith("controlled_edit-"), "Expected controlled_edit test executable")
    report = dict(candidate=args.revision, profile=args.profile, platform=platform.platform(),
                  requirement="CORE_A controlled edit through Embedded host, paired review only",
                  setup="New Git project, profile v1, explicit test-host grant, no Mission, host restart",
                  mode="Controlled stdio actor with actual disposable edits. No model, OS sandbox or WebView2.",
                  server=digest(args.server), fixture=digest(fixture), driver=digest(Path(__file__)),
                  assets={name: digest(args.dist / name) for name in
                          ["index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm"]},
                  cases=[], complete=False)
    with tempfile.TemporaryDirectory(prefix="controlled-") as folder, sync_playwright() as pw:
        owner = Path(folder).resolve()
        completed = subprocess.run([fixture, "--review-fixture"], cwd=owner, env=isolated(owner),
                                   check=True, capture_output=True, timeout=30)
        witness = json.loads(completed.stdout.splitlines()[-1])
        root = Path(witness.pop("review")).resolve(strict=True)
        require(root.parent == owner and witness["nativeModel"] is False and
                witness["exitCodes"] == [1, 0] and witness["grants"] == [False, True, False] and
                witness["beforeGrant"] == witness["afterRestart"] == 422,
                "Wrong controlled host or authority")
        require(witness["localObservation"] == dict(reported=3, before=3, after=4, omitted=1,
                                                    statusOnlySend=422, staleScope=409, attribution="unknown"),
                "Local status and reported changes must remain distinct")
        project = root / "Dreaming demo β"
        files = ("pricing.py", "suite.json", "tie.json")
        require(witness["edited"] == {f: "sha256:" + digest(project / f) for f in files},
                "Changed file digests do not match the observed host")
        report["controlled"] = witness
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        report["browser"] = browser.version
        try:
            with service(args, root) as (origin, token):
                record(args, browser, origin, token, root, report, exercise)
            report["complete"] = True
        finally:
            browser.close()
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
