"""Ordinary tool-output line layout in the paired Rust/WASM renderer.

Only the disposable chat GET is supplied with synthetic transcript text.
No tool executes, no message is sent, and no diff or permission operation
is performed. This is an ordinary view-only regression.
"""
import json
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


TOKEN = "ordinary-find-token"
BODY = "column\t<β> & tail " + TOKEN + " " + ("long-column-" * 80) + "\nnext row\tvalue"
SECOND = "second\tcolumn " + ("another-field-" * 60)
PATCH = "--- a/example\n+++ b/example\n@@ -1 +1 @@\n-old\n+new\n"


def run(page, origin, pair):
    snapshot = None
    reads, posts = [], []
    endpoint = origin.rstrip("/") + "/api/v1/chat"

    def fixture(route):
        nonlocal snapshot
        assert route.request.method == "GET"
        if snapshot is None:
            reply = route.fetch()
            assert reply.ok
            snapshot = {"projectId":reply.json()["projectId"], "providers":[],
                "threads":[{"id":"ordinary", "provider":"codex", "title":"Tool layout fixture",
                            "turnId":"ordinary-turn", "mode":"read-only", "status":"completed",
                            "stopping":False, "messages":[
                    {"role":"user", "text":"Inspect synthetic text"},
                    {"role":"tool", "text":"Output\n"+BODY},
                    {"role":"tool", "text":"Result\n"+SECOND},
                    {"role":"tool", "text":"Diff\n"+PATCH},
                    {"role":"assistant", "text":TOKEN},
                ]}]}
        reads.append(True)
        route.fulfill(status=200, json=snapshot)

    page.route(endpoint, fixture)
    connect(page, origin, pair)
    row = page.get_by_role("button", name="Tool layout fixture", exact=True)
    expect(row).to_be_visible()
    page.wait_for_function("performance.getEntriesByName('dreaming:chat-readback').at(-1) !== undefined")
    page.on("request", lambda req: posts.append(True) if req.method=="POST" else None)
    # The app replaces its same-name mark, so its entry count stays one.
    before = page.evaluate("performance.getEntriesByName('dreaming:chat-readback').at(-1)?.startTime ?? -1")
    before_reads = len(reads)
    with page.expect_response(lambda reply: reply.url == endpoint
                              and reply.request.method == "GET") as received:
        row.click()
    assert received.value.status == 200
    assert len(reads) > before_reads, "Expected an ordinary fixture GET"
    page.wait_for_function(
        "t => (performance.getEntriesByName('dreaming:chat-readback').at(-1)?.startTime ?? -1) > t",
        arg=before,
    )
    history = page.locator("#chat-history")
    expect(history.locator(":scope > *")).to_have_count(5)
    first = history.locator(':scope > details.tool[data-kind="output"]')
    second = history.locator(':scope > details.tool[data-kind="result"]')
    diff = history.locator(':scope > details.tool[data-kind="diff"]')
    summary = first.locator(":scope > summary")
    checkbox = first.get_by_role("checkbox", name="No wrap", exact=True)
    code = first.locator(":scope > code")
    other_toggle = second.get_by_role("checkbox", name="No wrap", exact=True)
    other_code = second.locator(":scope > code")
    expect(diff).to_have_count(1)
    expect(diff.locator(".tool-line-layout")).to_have_count(0)
    expect(first.locator("input[type='checkbox']")).to_be_hidden()
    summary.focus()
    page.keyboard.press("Enter")
    expect(checkbox).to_be_visible()
    expect(checkbox).not_to_be_checked()
    expect(code).to_have_css("white-space", "pre-wrap")
    assert code.text_content() == BODY
    code.evaluate("e=>window.originalToolBody=e")
    reads_before_toggle = len(reads)

    checkbox.focus()
    page.keyboard.press("Space")
    expect(checkbox).to_be_checked()
    expect(checkbox).to_be_focused()
    expect(code).to_have_css("white-space", "pre")
    expect(code).to_have_css("overflow-wrap", "normal")
    assert code.text_content() == BODY
    assert code.evaluate("e=>e===window.originalToolBody")
    assert code.evaluate("e=>e.scrollWidth>e.clientWidth")

    # The same direct code region remains focusable to inspect long columns.
    code.focus()
    expect(code).to_be_focused()
    page.keyboard.press("ArrowRight")
    page.wait_for_function("document.querySelector('#chat-history > details[data-kind=output] > code').scrollLeft>0")
    second.locator(":scope > summary").click()
    expect(other_toggle).to_be_visible()
    expect(other_toggle).not_to_be_checked()
    expect(other_code).to_have_css("white-space", "pre-wrap")
    assert other_code.text_content() == SECOND
    expect(checkbox).to_be_checked()
    assert len(reads) == reads_before_toggle, "local display choices caused a chat readback"

    # The checkbox remains view-local while the same disclosure is mounted.
    summary.click()
    expect(first.locator("input[type='checkbox']")).to_be_hidden()
    summary.click()
    expect(checkbox).to_be_checked()
    page.set_viewport_size({"width":320, "height":650})
    checkbox.scroll_into_view_if_needed()
    expect(checkbox).to_be_visible()
    assert first.evaluate("e=>e.scrollWidth<=e.clientWidth+1")
    assert code.evaluate("e=>e.scrollWidth>e.clientWidth")
    first.locator(":scope > label.tool-line-layout").click()
    expect(checkbox).not_to_be_checked()
    expect(code).to_have_css("white-space", "pre-wrap")
    assert code.text_content() == BODY
    assert other_code.text_content() == SECOND

    # Local Find's existing admitted prose scope and direct code selectors
    # are unchanged. A word in both a tool result and an answer is one hit;
    # the new label is not added to transcript search or raw tool output.
    page.set_viewport_size({"width":1280, "height":850})
    expect(page.locator("#thread-find")).to_be_visible()
    page.locator("#thread-find").click()
    query = page.locator("#thread-query")
    query.fill(TOKEN)
    expect(page.locator("#thread-count")).to_have_text("1/1")
    expect(history.locator(".answer mark")).to_have_text(TOKEN)
    query.fill("No wrap")
    expect(page.locator("#thread-count")).to_have_text("0/0")
    page.keyboard.press("Escape")
    assert code.text_content() == BODY and other_code.text_content() == SECOND
    assert not posts, "a view-only tool row issued a POST"
    return ["default-wrap-and-native-keyboard-toggle", "direct-code-horizontal-inspection",
            "independent-row-and-disclosure-state", "narrow-no-layout-overflow-and-pointer-restore",
            "prose-find-and-exact-raw-output-unchanged"]


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-tool-line-layout-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
            chromium_sandbox=True, args=["--disable-background-networking"], env=isolated(root))
        try:
            with service(args, root) as (origin, pair):
                page = browser.new_page(viewport={"width":1280, "height":850})
                cases = run(page, origin, pair)
                (args.out/"cases.json").write_text(json.dumps({
                    "candidate":args.revision, "profile":args.profile, "browser":browser.version,
                    "server":digest(args.server), "wasm":digest(args.dist/"dreaming_web_bg.wasm"),
                    "css":digest(args.dist/"app.css"), "driverSha256":digest(Path(__file__)),
                    "scope":"synthetic ordinary transcript, view-only, no provider execution",
                    "cases":cases, "latencyClaim":False, "complete":True
                }, indent=2)+"\n", encoding="utf-8")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
