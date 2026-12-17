"""Durable desktop/browser chat organization without new provider actions.

Paired Chromium, real local Rust host plus a controlled stdio fixture.
The second tab, delayed requests, restart and denied scopes are actual.
"""
import json
import os
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from chat_title import read, use_chat


def run(page, peer, origin, report, out):
    page.set_default_timeout(8000)
    peer.set_default_timeout(8000)
    posts = []
    endpoint = "**/api/v1/chat/pin"
    page.on("request", lambda r: posts.append(urlsplit(r.url).path) if r.method == "POST" else None)
    draft = page.locator("#message")
    action = page.locator("#thread-pin")
    results = page.locator("#chat-list .row")
    pinned = page.locator("#chat-list .row[data-pinned]")

    def record(name, **values):
        report["cases"].append({"id":name,"result":"PASS",**values})

    def select(title):
        use_chat(page, title)
        expect(page.locator("#chat-list button[aria-current=true]")).to_have_text(title)

    def chat(title):
        page.locator('nav button[data-action="chat.new"]').click()
        expect(action).to_have_count(0)
        page.locator("#chat-provider").select_option("claude")
        page.locator("#chat-model").fill("fixture")
        draft.fill(title)
        page.get_by_role("button", name="Send message").click()
        expect(page.locator("#chat-controls .status")).to_have_text("completed")

    for name in ["First conversation", "Second conversation", "Third conversation"]:
        chat(name)
    originals = read(page, origin)["threads"]
    first, second, third = ("First conversation", "Second conversation", "Third conversation")
    assert [t["title"] for t in originals]==[third,second,first]
    assert [t["pinned"] for t in originals]==[False]*3
    assert all(t["pinRevision"]==0 for t in originals)
    assert posts==["/api/v1/chat/send"]*3
    peer.goto(origin,wait_until="domcontentloaded")
    use_chat(peer, third)
    focused_peer_row = peer.locator("#chat-list .row").filter(has_text=second)
    focused_peer_row.focus()
    expect(focused_peer_row).to_be_focused()
    select(first)
    note = "Giữ nguyên 💡 bản nháp"
    draft.fill(note)
    draft.evaluate("e=>e.setSelectionRange(3,10,'backward')")
    page.locator("#thread-find").click()
    page.locator("#thread-query").fill("OK")
    expect(page.locator("#thread-hit")).to_have_text("OK")
    draft.evaluate("e=>{window.pinDraft=e; window.pinFeed=document.getElementById('feed');}")
    expect(action).to_have_text("Pin")
    with page.expect_response(endpoint) as one:
        action.click()
    assert one.value.status==200
    expect(action).to_have_text("Unpin")
    expect(action).to_be_focused()
    expect(page.locator("#thread-hit")).to_have_text("OK")
    expect(draft).to_have_value(note)
    assert page.evaluate("""window.pinDraft===document.getElementById('message') &&
                             window.pinFeed===document.getElementById('feed')""")
    assert draft.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]")==[3,10,"backward"]
    expect(pinned).to_have_text([first])
    expect(results).to_have_text([first,third,second])
    expect(peer.locator("#chat-list .row[data-pinned]")).to_have_text([first])
    expect(focused_peer_row).to_be_focused()
    expect(peer.locator("#mission-title")).to_have_text(third)
    expect(page.locator(".chat-group-pinned")).to_have_text("Pinned chats")
    first_pinned = read(page,origin)["threads"]
    assert [t["id"] for t in first_pinned] == [t["id"] for t in originals]
    assert first_pinned[-1] == {**originals[-1],"pinned":True,"pinRevision":1}
    record("pin-preserves-reader", order=[first,third,second], providerTransactions=3)

    select(third)
    expect(action).to_have_text("Pin")
    action.click()
    expect(action).to_have_text("Unpin")
    expect(pinned).to_have_text([first,third])
    expect(results).to_have_text([first,third,second])
    baseline = read(page,origin)
    old = baseline["threads"][0]
    assert old["title"]==third and old["pinRevision"]==2
    assert [t["id"] for t in baseline["threads"]] == [t["id"] for t in originals]
    record("stable-pin-group", pinned=[first,third], nativeOrder=[third,second,first])
    page.screenshot(path=out/"pin-order.png")

    peer.goto(origin,wait_until="domcontentloaded")
    use_chat(peer,f"{third}")
    peer_action = peer.locator("#thread-pin")
    expect(peer_action).to_have_text("Unpin")
    held = []
    page.route(endpoint, lambda route:held.append(route))
    with page.expect_request(endpoint):
        action.click()
    expect(action).to_have_attribute("aria-disabled","true")
    # The stale button cannot issue a duplicate request while this operation waits.
    action.evaluate("e=>e.click()")
    assert len(held)==1
    peer_action.click()
    expect(peer_action).to_have_text("Pin")
    with page.expect_response(endpoint) as loser:
        held[0].continue_()
    assert loser.value.status==409
    page.unroute(endpoint)
    expect(action).to_have_text("Pin")
    expect(action).to_be_enabled()
    expect(pinned).to_have_text([first])
    assert posts==["/api/v1/chat/send"]*3+["/api/v1/chat/pin"]*3
    record("delayed-stale-pin", expectedHttp=409, actualHttp=loser.value.status, duplicate=False)

    accepted = {"projectId":baseline["projectId"],"threadId":old["id"],"turnId":old["turnId"],
                "pinRevision":3,"pinned":True}
    for payload, source, status in [
        ({**accepted,"projectId":"wrong-project"}, origin, 409),
        ({**accepted,"turnId":originals[-1]["turnId"]}, origin, 409),
        (accepted, "https://outside.example", 403),
    ]:
        reply = page.context.request.post(origin+"/api/v1/chat/pin",data=payload,headers={"Origin":source})
        assert reply.status==status, reply.status
    anon = page.context.browser.new_context()
    try:
        assert anon.request.post(origin+"/api/v1/chat/pin",data=accepted,headers={"Origin":origin}).status==401
    finally:
        anon.close()
    assert read(page,origin)["threads"][0] == {**old,"pinned":False,"pinRevision":3}
    record("pin-authority", unauthorized=[409,409,403,401])

    select(first)
    expect(action).to_have_text("Unpin")
    expect(draft).to_have_value(note)
    rename = page.get_by_role("button",name="Rename chat",exact=True)
    rename.click()
    renamed = "Tên đã ghim 💡"
    page.get_by_role("textbox",name="Chat name").fill(renamed)
    page.get_by_role("button",name="Save name").click()
    expect(pinned).to_have_text([renamed])
    expect(action).to_have_text("Unpin")
    draft.fill("Explicit continuation")
    page.get_by_role("button",name="Send message").click()
    expect(page.locator("#chat-history .answer p")).to_have_count(2)
    expect(page.locator("#chat-controls .status")).to_have_text("completed")
    expect(pinned).to_have_text([renamed])
    fresh = read(page,origin)["threads"]
    assert next(t for t in fresh if t["title"]==renamed)["pinRevision"]==1
    record("pin-survives-rename-and-continuation", displayName=renamed, pinRevision=1)
    return renamed, fresh


def main():
    args = options()
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    report = {"candidate":args.revision,"server":digest(args.server),
              "wasm":digest(args.dist/"dreaming_web_bg.wasm"),"css":digest(args.dist/"app.css"),
              "fixture":digest(fixture),"cases":[],"complete":False}
    with tempfile.TemporaryDirectory(prefix="dreaming-pin-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                     chromium_sandbox=True, args=["--disable-background-networking"],
                                     env=isolated(root))
        report["browser"]=browser.version
        try:
            with service(args,root,process_fixture=fixture) as (origin,token):
                context = browser.new_context(viewport={"width":1280,"height":850})
                page=context.new_page()
                connect(page,origin,token)
                name, expected=run(page,context.new_page(),origin,report,args.out)
                context.close()
            with service(args,root,process_fixture=fixture) as (origin,token):
                page=browser.new_page(viewport={"width":1280,"height":850})
                connect(page,origin,token)
                use_chat(page,name)
                expect(page.locator("#chat-list button[data-pinned]")).to_have_text([name])
                assert read(page,origin)["threads"] == expected
                page.set_viewport_size({"width":320,"height":650})
                expect(page.locator("#thread-pin")).to_be_in_viewport(ratio=.95)
                page.screenshot(path=args.out/"pin-narrow.png")
                page.get_by_role("button",name="Unpin chat",exact=True).click()
                expect(page.get_by_role("button",name="Pin chat",exact=True)).to_be_focused()
                expect(page.locator("#chat-list button[data-pinned]")).to_have_count(0)
                expect(page.locator("#mission-title")).to_have_text(name)
                assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
                report["cases"].append({"id":"persist-restart-unpin-at-320","result":"PASS"})
                page.context.close()
            report["complete"]=True
        finally:
            browser.close()
            (args.out/"cases.json").write_text(json.dumps(report,indent=2)+"\n")
    print("Chat-pin cases:", len(report["cases"]))


if __name__ == "__main__":
    main()
