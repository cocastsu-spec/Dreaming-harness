"""Read-only release-browser evidence against the isolated controlled-edit host.

Use DREAMING_CONTROLLED_EDIT=.../controlled_edit-* and normal browser.py args.
Set DREAMING_EVIDENCE_BASELINE=1 on the exact parent UI to record the missing
route. The actor runs fixed local checks; a live model or Windows is not used.
"""
import json
import os
from pathlib import Path
import platform
import subprocess
import tempfile

from playwright.sync_api import expect, sync_playwright

from browser import digest, isolated, options, service
from core_journey import record, require, visible


def run(page, origin, case):
    baseline = os.environ.get("DREAMING_EVIDENCE_BASELINE") == "1"
    writes = []
    page.on("request", lambda req: writes.append(req.method) if req.method != "GET" else None)
    page.goto(origin, wait_until="domcontentloaded")
    page.locator("#chat-list .row").click()
    network = origin.rstrip("/") + "/api/v1/chat"
    threads = page.context.request.get(network).json()["threads"]
    require(len(threads) == 1 and threads[0]["status"] == "completed", "Wrong fixture")
    feed = page.locator("#feed")
    draft = page.locator("#message")
    copy = "Nháp β: xem thêm nhưng không gửi"
    selection = [2, 8, "backward"]
    draft.fill(copy)
    draft.evaluate("e=>e.setSelectionRange(2,8,'backward')")
    failure = page.locator("#chat-failure")
    results = page.locator("#chat-history > details[data-kind=result]")
    diff = page.locator("#chat-history > details[data-kind=diff]")
    summary = diff.locator(":scope > summary")
    tray = page.locator("#failure-evidence")
    toggle = tray.get_by_role("button", name="Evidence for this turn", exact=True)
    body = tray.locator("#failure-evidence-body")
    expect(results).to_have_count(2)
    expect(results.nth(1).locator(":scope > summary")).to_contain_text("completed · exit 0")
    expect(page.locator(".chat-access")).to_contain_text("only in the desktop app")
    expect(page.locator(".chat-composer button.primary")).to_be_disabled()

    def verify_draft():
        expect(draft).to_have_value(copy)
        require(draft.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]") == selection,
                "Draft selection changed")

    def start_failure():
        # Capture the reader's own scroll units, not CSS viewport pixels.
        feed.focus()
        feed.evaluate("e=>e.scrollTop=Math.min(e.scrollHeight-e.clientHeight, 55)")
        before = feed.evaluate("e=>e.scrollTop")
        failure.focus()
        page.keyboard.press("Enter")
        expect(results.first.locator(":scope > summary")).to_be_focused()
        expect(results.first.locator(":scope > summary")).to_contain_text("failed · exit 1")
        expect(results.first.locator("code")).to_contain_text("FAIL bulk.json")
        return before

    start_failure()
    if baseline:
        expect(tray).to_have_count(0)
        page.wait_for_timeout(650)
        case("red-deck-absent", "Open the exact failed receipt in the parent build",
             "Failure is visible, but there is no same-turn evidence route in the receipt.",
             baseline=True, tray=False)
        page.keyboard.press("Escape")
        expect(failure).to_be_focused()
        verify_draft()
        require(not writes, "Reading unexpectedly wrote a request")
        return

    expect(tray).to_be_visible()
    toggle.click()
    expect(tray).to_contain_text("Independent test verification not shown")
    expect(tray).to_contain_text("does not establish what this command changed")
    show_diff = tray.get_by_role("button", name="Open this turn’s reported diff", exact=True)
    path = tray.get_by_role("button", name="Open reported file pricing.py", exact=True)
    expect(toggle).to_have_attribute("aria-expanded", "true")
    expect(body.get_by_role("button")).to_have_count(4)
    verify_draft()
    page.wait_for_timeout(650)
    show_diff.focus()
    page.keyboard.press("Enter")
    expect(summary).to_be_focused()
    expect(summary).to_contain_text("Reported diff")
    expect(diff).to_have_attribute("open", "")
    expect(tray).to_have_count(0)
    expect(diff.locator(":scope > .diff-file")).to_have_count(3)
    page.wait_for_timeout(650)
    page.keyboard.press("Escape")
    expect(failure).to_be_focused()
    expect(diff).not_to_have_attribute("open", "")
    verify_draft()
    case("green-exact-turn", "Open the exact same-turn reported diff and return by keyboard",
         "Report remains unverified, exact transcript disclosure opens, focus and draft return.",
         files=3, writes=len(writes))

    # Deliberate DOM-only witness mismatch. The host/readback remains real.
    # Neither the displayed path nor the stale copied row can authorize a jump.
    start_failure()
    toggle.click()
    token = show_diff.get_attribute("data-id")
    toggle.click()
    expect(toggle).to_have_attribute("aria-expanded", "false")
    expect(body).to_be_hidden()
    # A detached caller cannot follow a token after its deck was closed.
    page.evaluate("""id => {
        const button=document.createElement('button');
        button.type='button'; button.dataset.action='chat.patch'; button.dataset.id=id;
        document.body.append(button); button.click(); button.remove();
    }""", token)
    expect(diff).not_to_have_attribute("open", "")
    toggle.click()
    src = diff.locator("code").first
    src.evaluate("e=>{window.savedProof=e.innerHTML; e.textContent += ' changed'}")
    show_diff.click()
    expect(tray).to_be_visible()
    expect(diff).not_to_have_attribute("open", "")
    src.evaluate("e=>e.innerHTML=window.savedProof")
    page.wait_for_timeout(450)
    page.keyboard.press("Escape")
    expect(failure).to_be_focused()
    verify_draft()
    case("green-stale-witness", "Attempt a jump while the DOM patch body differs from readback",
         "The stale row is not followed; backing out leaves the draft untouched.", writes=len(writes))

    page.set_viewport_size({"width": 390, "height": 740})
    section = diff.locator(":scope > .diff-file").filter(has=page.locator("summary bdi", has_text="pricing.py"))
    expect(section).to_have_count(1)
    for zoom in ("0.8", "1", "1.5"):
        page.evaluate("z=>document.documentElement.style.zoom=z", zoom)
        page.wait_for_timeout(200)
        before = start_failure()
        toggle.click()
        path.click()
        expect(section.locator("summary")).to_be_focused()
        expect(section).to_have_attribute("open", "")
        expect(section.locator("code")).to_contain_text("+    cents = Decimal(price) * 100 * quantity")
        expect(tray).to_have_count(0)
        visible(section.locator("summary"))
        page.wait_for_timeout(500)
        page.keyboard.press("Escape")
        expect(failure).to_be_focused()
        expect(diff).not_to_have_attribute("open", "")
        expect(section).not_to_have_attribute("open", "")
        verify_draft()
        after = feed.evaluate("e=>e.scrollTop")
        require(abs(after-before) <= 1, "Reader moved in its own scroll units")
        case("green-file-zoom-" + zoom, "Open pricing.py in the precise reported diff; Escape",
             "Exact file summary visible; original position, draft and reverse selection restored.",
             cssZoom=zoom, scrollBefore=before, scrollAfter=after, writes=len(writes))
    require(not writes and page.context.request.get(network).json()["threads"] == threads,
            "Evidence navigation wrote or mutated the transcript")


def main():
    args = options()
    fixture = Path(os.environ["DREAMING_CONTROLLED_EDIT"]).resolve(strict=True)
    require(fixture.name.startswith("controlled_edit-"), "Expected controlled_edit fixture")
    report = dict(candidate=args.revision, profile=args.profile, platform=platform.platform(),
                  baseline=os.environ.get("DREAMING_EVIDENCE_BASELINE") == "1",
                  requirement="Workbench exact failure/turn evidence, paired Chromium",
                  mode="Rust/WASM + fixed local edit and actual scripted tests in temporary Git repo; no live model, native WebView or OS scaling",
                  server=digest(args.server), fixture=digest(fixture), driver=digest(Path(__file__)),
                  assets={n:digest(args.dist/n) for n in
                          ["index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm"]},
                  cases=[], complete=False)
    with tempfile.TemporaryDirectory(prefix="dreaming-evidence-") as folder, sync_playwright() as pw:
        owner = Path(folder).resolve()
        result = subprocess.run([fixture, "--review-fixture"], cwd=owner, env=isolated(owner),
                                check=True, capture_output=True, timeout=35)
        witness = json.loads(result.stdout.splitlines()[-1])
        root = Path(witness["review"]).resolve(strict=True)
        require(root.parent == owner and witness["exitCodes"] == [1, 0] and
                witness["nativeModel"] is False, "Unexpected controlled fixture")
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        report["browser"] = browser.version
        try:
            with service(args, root) as (origin, token):
                record(args, browser, origin, token, root, report, run)
            report["complete"] = True
        finally:
            browser.close()
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
