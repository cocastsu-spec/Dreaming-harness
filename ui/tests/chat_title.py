"""An owner changes a host-persisted label, never sends a provider turn.

Use the process_loopback args and fixture from core_journey.py. Exercise two
paired tabs and restart the Rust process on the same disposable project.
"""
import json
import os
from pathlib import Path
import tempfile
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def use_chat(page, title):
    page.locator("#chat-list button").filter(has_text=title).click()
    expect(page.locator("#mission-title")).to_have_text(title)


def drafts(page):
    textarea = page.locator("#message")
    text = "Giữ 💡 nội dung chưa gửi"
    textarea.fill(text)
    textarea.evaluate("x=>x.setSelectionRange(3,11,'backward')")
    return text


def rename(page, title):
    page.get_by_role("button", name="Rename chat", exact=True).click()
    field = page.get_by_role("textbox", name="Chat name")
    expect(field).to_be_focused()
    field.fill(title)
    return page.get_by_role("button", name="Save name")


def read(page, origin):
    r = page.context.request.get(origin + "/api/v1/chat")
    assert r.status == 200
    return r.json()


def post(page, origin, body, use_origin=None):
    return page.context.request.post(
        origin + "/api/v1/chat/title",
        headers={"Origin": use_origin or origin}, data=body,
    )


def run(page, peer, origin, report, out):
    page.set_default_timeout(8000)
    peer.set_default_timeout(8000)
    long_title = "Đối chiếu 💡 <đúng>"
    latest = "Kiểm tra tên tại host β"
    changes = []
    page.on("request", lambda r: changes.append(urlsplit(r.url).path) if r.method == "POST" else None)
    send = page.get_by_role("button", name="Send message")
    page.locator('nav button[data-action="chat.new"]').click()
    page.locator("#chat-provider").select_option("claude")
    page.locator("#chat-model").fill("fixture")
    expect(page.locator("#thread-rename")).to_have_count(0)
    page.locator("#message").fill("Original title")
    send.click()
    expect(page.locator("#chat-controls .status")).to_have_text("completed")
    state = read(page, origin)
    old = state["threads"][0]
    exact = {"projectId": state["projectId"], "threadId": old["id"],
             "turnId": old["turnId"], "titleRevision": 0}
    assert old["titleRevision"] == 0
    def passed(name, **obs):
        report["cases"].append({"id":name,"result":"PASS",**obs})

    note = drafts(page)
    rename(page, "Canceled title")
    page.get_by_role("button", name="Cancel").click()
    expect(page.locator("#thread-rename")).to_be_focused()
    rename(page, "")
    page.get_by_role("button", name="Save name").click()
    expect(page.locator("#thread-name-status")).to_have_text("Enter a name.")
    page.keyboard.press("Escape")
    assert changes == ["/api/v1/chat/send"]
    passed("rename-cancel-blank", saved=False)

    # The browser rerenders labels, not the prior transcript or textarea.
    feed = page.locator("#feed")
    feed.evaluate("e => { window.originalFeed = e; window.originalDraft = document.getElementById('message'); }")
    page.locator("#thread-find").click()
    page.locator("#thread-query").fill("OK")
    rename(page, "  " + long_title + "  ").click()
    expect(page.locator("#thread-name-dialog")).to_have_count(0)
    expect(page.locator("#mission-title")).to_have_text(long_title)
    expect(page.locator("#chat-list .row")).to_have_text(long_title)
    expect(page.locator("#thread-hit")).to_have_text("OK")
    expect(page.locator("#message")).to_have_value(note)
    assert page.evaluate("""window.originalFeed === document.getElementById('feed') &&
                             window.originalDraft === document.getElementById('message')""")
    assert page.locator("#message").evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]") == [3,11,"backward"]
    assert read(page, origin)["threads"][0]["messages"] == old["messages"]
    page.locator('[data-action="chat.close-find"]').click()
    page.locator('nav [data-action="palette"]').click()
    q = page.locator("#search")
    q.fill(long_title)
    expect(page.locator("#matches button:visible")).to_have_count(1)
    expect(page.locator("#matches button:visible")).to_have_attribute("title", long_title)
    page.keyboard.press("Escape")
    passed("persist-label-preserve-reader", noTranscriptReplace=True, revision=1)

    # Simulate a slow response without inventing one: older owner's save is
    # still in flight when the peer saves an independently opened dialog.
    peer.goto(origin, wait_until="domcontentloaded")
    use_chat(peer, long_title)
    expect(page.locator("#mission-title")).to_have_text(long_title)
    first = rename(page, "Do not overwrite the other tab")
    endpoint = "**/api/v1/chat/title"
    delayed = []
    page.route(endpoint, lambda route: delayed.append(route))
    with page.expect_request(endpoint):
        first.click()
    assert len(delayed) == 1
    expect(page.locator("#thread-name-status")).to_have_text("Saving name…")
    expect(first).to_be_disabled()
    rename(peer, latest).click()
    expect(peer.locator("#mission-title")).to_have_text(latest)
    with page.expect_response(endpoint) as reply:
        delayed[0].continue_()
    assert reply.value.status == 409
    expect(page.locator("#thread-name-status")).to_contain_text("Chat changed")
    expect(first).to_be_disabled()
    page.unroute(endpoint)
    page.get_by_role("button", name="Cancel").click()
    expect(page.locator("#mission-title")).to_have_text(latest)
    assert len(changes) == 3, changes
    passed("peer-wins-stale-write", expectedHttp=409, actualHttp=reply.value.status, retried=False)

    # Host-side validity and same-origin rules are asserted with the actual
    # fixture API. None of these requests may be persisted.
    for body, http, source in [
        ({**exact, "titleRevision":2, "title":"two\nlines"}, 422, None),
        ({**exact, "titleRevision":2, "title":"untrusted", "turnId":"different-turn"}, 409, None),
        ({**exact, "titleRevision":2, "title":"untrusted", "projectId":"different-project"}, 409, None),
        ({**exact, "titleRevision":2, "title":"foreign site"}, 403, "https://foreign.example"),
    ]:
        assert post(page, origin, body, source).status == http
    anonymous = page.context.browser.new_context()
    try:
        assert anonymous.request.post(
            origin+"/api/v1/chat/title", headers={"Origin":origin},
            data={**exact, "titleRevision":2,"title":"anon"},
        ).status == 401
    finally:
        anonymous.close()
    result = read(page, origin)["threads"][0]
    expected = {**old, "title":latest, "titleRevision":2}
    assert result == expected
    passed("same-origin-scope-validation", invalid=[422,409,409,403,401], preservedAllOtherFields=True)

    rename(page, latest)
    page.screenshot(path=out/"rename-open.png")
    page.get_by_role("button", name="Cancel").click()
    page.screenshot(path=out/"rename-result.png")

    # Another thread retains its own label while the late provider completion
    # is read back. Stop is real; only its dispatch waits for a visible switch.
    page.locator('nav button[data-action="chat.new"]').click()
    page.locator("#chat-provider").select_option("codex")
    page.locator("#chat-model").fill("fixture")
    page.locator("#message").fill("allow")
    send.click()
    page.locator('[data-action="chat.allow"]').click()
    expect(page.locator("#chat-controls .status")).to_have_text("completed")
    subject = "Tên vẫn giữ khi dừng"
    rename(page, subject).click()
    expect(page.locator("#mission-title")).to_have_text(subject)
    page.locator("#message").fill("stop-race")
    send.click()
    expect(page.locator(".answer p").last).to_have_text("Before Stop")
    expect(page.locator("#thread-rename")).to_have_count(0)
    stop = "**/api/v1/chat/interrupt"
    delayed = []
    page.route(stop, lambda route: delayed.append(route))
    with page.expect_request(stop):
        page.locator('[data-action="chat.interrupt"]').click()
    use_chat(page, latest)
    delayed[0].continue_()
    page.unroute(stop)
    status, result = None, None
    for _ in range(80):
        result = read(page, origin)["threads"]
        status = result[0]["status"]
        if status == "completed":
            break
        page.wait_for_timeout(50)
    assert status == "completed"
    expect(page.locator("#mission-title")).to_have_text(latest)
    expect(page.locator("#message")).to_have_value(note)
    use_chat(page, subject)
    expect(page.locator(".context-note")).to_contain_text("Cancellation was not confirmed.")
    assert result[0]["title"] == subject and result[0]["titleRevision"] == 1
    assert result[1] == expected
    mismatch ={**exact,"turnId":result[0]["turnId"],"titleRevision":2,"title":"Not this chat"}
    assert post(page,origin,mismatch).status == 409
    assert changes[3:] == ["/api/v1/chat/send", "/api/v1/chat/approval", "/api/v1/chat/title",
                           "/api/v1/chat/send", "/api/v1/chat/interrupt"]
    passed("rename-survives-stop-late-completion", currentDuringReceipt=latest, renamedThread=subject)
    return latest, result


def main():
    args = options()
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    report = {"candidate":args.revision, "server":digest(args.server),
              "wasm":digest(args.dist/"dreaming_web_bg.wasm"),"css":digest(args.dist/"app.css"),
              "fixture":digest(fixture), "cases":[], "complete":False}
    with tempfile.TemporaryDirectory(prefix="dreaming-title-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                     chromium_sandbox=True, args=["--disable-background-networking"],
                                     env=isolated(root))
        report["browser"] = browser.version
        try:
            with service(args, root, process_fixture=fixture) as (origin, token):
                context = browser.new_context(viewport={"width":1280,"height":850})
                page = context.new_page()
                connect(page, origin, token)
                latest, expected = run(page,context.new_page(),origin,report,args.out)
                context.close()
            with service(args,root,process_fixture=fixture) as (origin, token):
                page = browser.new_page(viewport={"width":800,"height":680})
                connect(page, origin, token)
                use_chat(page, latest)
                assert read(page,origin)["threads"] == expected
                expect(page.locator("#thread-rename")).to_be_visible()
                report["cases"].append({"id":"host-restart","result":"PASS"})
                page.context.close()
            report["complete"] = True
        finally:
            browser.close()
            (args.out/"cases.json").write_text(json.dumps(report, indent=2) + "\n")
    print("Chat-title cases:", len(report["cases"]))


if __name__ == "__main__":
    main()
