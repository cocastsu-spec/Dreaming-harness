"""Archive/Restore over the real scoped Rust/WASM + a controlled CLI.

Capture original and reopened history, latency-independent UI and actual
bounded network races. No browser-mocked health/status or provider traffic.
"""
import json
import os
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from chat_title import read, rename, use_chat

ENDPOINT = "**/api/v1/chat/archive"
SEND = "**/api/v1/chat/send"


def record(report, name, **proof):
    report["cases"].append({"id":name,"result":"PASS",**proof})


def action(page, label):
    target = page.get_by_role("button",name=label+" chat",exact=True)
    expect(target).to_be_visible()
    expect(target).to_be_enabled()
    return target


def state(page, origin, title):
    snap = read(page, origin)
    return snap["projectId"], next(t for t in snap["threads"] if t["title"]==title)


def payload(project, row, archived=True):
    return {"projectId":project,"threadId":row["id"],"turnId":row["turnId"],
            "titleRevision":row["titleRevision"],"pinRevision":row["pinRevision"],
            "archiveRevision":row["archiveRevision"],"archived":archived}


def post(context, origin, path, body, source=None):
    return context.request.post(origin+"/api/v1/"+path, data=body,
                                headers={"Origin":source or origin}).status


def fresh(page, title, provider="claude", finish=True):
    page.locator('nav button[data-action="chat.new"]').click()
    page.locator("#chat-provider").select_option(provider)
    page.locator("#chat-model").fill("fixture")
    page.locator("#message").fill(title)
    page.get_by_role("button",name="Send message").click()
    if finish:
        expect(page.locator("#chat-controls .status")).to_have_text("completed")


def run(page, peer, origin, report, out):
    events = []
    page.context.on("request",lambda r: events.append(urlsplit(r.url).path) if r.method=="POST" else None)
    first, second = "Keep this conversation", "Another conversation"
    named = "Tên đã lưu 💡"
    fresh(page, first)
    action(page,"Pin").click()
    action(page,"Unpin")
    rename(page,named).click()
    expect(page.locator("#mission-title")).to_have_text(named)
    fresh(page, second)
    use_chat(page,named)
    peer.goto(origin,wait_until="domcontentloaded")
    use_chat(peer,named)
    peer_row = peer.locator("#chat-list button[data-pinned]")
    expect(peer_row).to_have_text(named)
    peer_row.focus()
    draft = page.locator("#message")
    text = "Giữ 💡 nội dung chưa gửi"
    draft.fill(text)
    draft.evaluate("e=>e.setSelectionRange(3,11,'backward')")
    page.locator("#feed").evaluate("e=>window.oldFeed=e")
    project, original = state(page, origin, named)
    assert original["pinned"] and original["archiveRevision"]==0
    with page.expect_response(ENDPOINT) as ack:
        action(page,"Archive").click()
    assert ack.value.status==200
    expect(action(page,"Restore")).to_be_focused()
    expect(page.locator("#mission-title")).to_have_text(named)
    expect(peer.locator("#chat-archive-toggle")).to_be_focused()
    expect(peer.locator("#chat-list button[data-pinned]")).to_have_count(0)
    expect(peer.locator("#mission-title")).to_have_text(named)
    expect(page.locator("#chat-archived-list")).to_be_hidden()
    expect(page.locator("#chat-draft-note")).to_contain_text("Restore before sending")
    expect(draft).to_have_value(text)
    assert draft.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]")==[3,11,"backward"]
    assert page.evaluate("window.oldFeed === document.getElementById('feed')")
    expect(page.get_by_role("button",name="Send message")).to_have_count(0)
    expect(page.locator("#thread-pin,#thread-rename")).to_have_count(0)
    draft.press("Control+Enter")
    assert events==["/api/v1/chat/send","/api/v1/chat/pin","/api/v1/chat/title","/api/v1/chat/send",
                    "/api/v1/chat/archive"],events
    assert state(page,origin,named)[1]=={**original,"archived":True,"archiveRevision":1}
    record(report,"archive-keeps-open-history-draft-pin",postStatus=200,providerSends=2,peerFocus="archive disclosure")

    page.get_by_role("button",name="Quick switch: search chats and missions").click()
    page.locator("#search").fill(named)
    expect(page.locator("#no-matches")).to_have_text("No matches.")
    page.keyboard.press("Escape")
    group = page.locator("#chat-archive-toggle")
    group.click()
    expect(group).to_have_attribute("aria-expanded","true")
    archived = page.locator("#chat-archived-list button[data-archived]")
    expect(archived).to_have_text(named)
    expect(group).to_be_focused()
    use_chat(page,second)
    archived.click()
    expect(page.locator("#mission-title")).to_have_text(named)
    expect(draft).to_have_value(text)
    page.screenshot(path=out/"archived-history-and-draft.png")
    record(report,"archived-browse-no-palette-or-reopen",disclosure="Archived chats")

    held = []
    page.route(ENDPOINT,lambda route: held.append(route))
    with page.expect_request(ENDPOINT):
        action(page,"Restore").click()
    expect(page.locator("#thread-archive")).to_have_attribute("aria-disabled","true")
    page.locator("#thread-archive").evaluate("e=>e.click()")
    assert len(held)==1
    action(peer,"Restore").click()
    action(peer,"Archive")
    with page.expect_response(ENDPOINT) as late:
        held[0].continue_()
    assert late.value.status==409
    page.unroute(ENDPOINT)
    action(page,"Archive")
    expect(page.locator("#chat-list button[data-pinned]")).to_have_text(named)
    expect(page.locator("#chat-archived-list")).to_contain_text("No archived chats")
    expect(draft).to_have_value(text)
    restored = state(page,origin,named)[1]
    assert restored=={**original,"archiveRevision":2}
    assert [p for p in events if p.endswith("/send")]==["/api/v1/chat/send"]*2
    record(report,"competing-tabs-and-confirmed-restore",postStatus=409,automaticSends=0,originalPinRevision=restored["pinRevision"])

    # One actual user gesture made an existing Direct POST, captured before
    # delivery, not a mock response. Peer changes archive epoch twice.
    delayed = []
    page.route(SEND,lambda route: delayed.append(route))
    draft.fill("A delayed original continuation")
    with page.expect_request(SEND) as queued:
        page.get_by_role("button",name="Send message").click()
    ghost = queued.value.post_data_json
    assert ghost["expectedArchiveRevision"]==2
    action(peer,"Archive").click()
    action(peer,"Restore").click()
    action(peer,"Archive")
    with page.expect_response(SEND) as rejected:
        delayed[0].continue_()
    assert rejected.value.status==409
    page.unroute(SEND)
    expect(page.locator("#chat-error")).to_contain_text("Refresh chats")
    page.locator("#chat-error button[data-action='chat.refresh']").click()
    expect(page.get_by_role("button",name="Send message")).to_be_enabled()
    expect(draft).to_have_value("A delayed original continuation")
    after = state(page,origin,named)[1]
    assert after=={**restored,"archiveRevision":4}
    record(report,"stale-direct-delivery-crosses-archive-restore",postStatus=409,turnUnchanged=True,providerReplay=False)
    with page.expect_response(SEND) as explicit:
        page.get_by_role("button",name="Send message").click()
    assert explicit.value.ok
    expect(page.locator("#chat-history .answer p")).to_have_count(2)
    expect(page.locator("#chat-controls .status")).to_have_text("completed")
    current = state(page,origin,named)[1]
    assert current["turnId"]!=after["turnId"] and current["archiveRevision"]==4
    record(report,"explicit-send-after-restore",postStatus=200,autoSend=False)

    request = payload(project,current)
    failures = [
      (request,"https://unexpected.example",403),
      ({**request,"projectId":"another"},None,409),
      ({**request,"threadId":"missing"},None,409),
      ({**request,"turnId":original["turnId"]},None,409),
      ({**request,"titleRevision":0},None,409),
      ({**request,"pinRevision":0},None,409),
      ({**request,"archiveRevision":2},None,409),
      ({**request,"providerSession":"not-a-field"},None,422),
    ]
    for body,source,code in failures:
        got = post(page.context,origin,"chat/archive",body,source)
        assert got==code,(body,got,code)
    anon = page.context.browser.new_context()
    try:
        assert post(anon,origin,"chat/archive",request)==401
    finally:
        anon.close()
    assert state(page,origin,named)[1]==current
    fake_config = {"projectId":project,"requestId":"archive-test-link","threadId":current["id"],
        "provider":"codex","systemPrompt":"Observe disposable fixture","enabled":True,
        "observeTranscript":True,"observeTools":False,"observeFiles":False,
        "allowSend":True,"generation":0}
    assert post(page.context,origin,"supervisor/configure",fake_config)==200
    expect(page.locator("#thread-archive")).to_have_count(0)
    assert post(page.context,origin,"chat/archive",request)==409
    record(report,"authority-and-active-attachment-guard",status=[401,403,409,422],attachmentStatus=409)

    fresh(page,"stop-race",provider="codex",finish=False)
    expect(page.locator(".answer p")).to_have_text("Before Stop")
    expect(page.locator("#thread-archive")).to_have_count(0)
    live = state(page,origin,"stop-race")[1]
    assert post(page.context,origin,"chat/archive",payload(project,live))==409
    page.get_by_role("button",name="Stop turn").click()
    expect(page.locator("#chat-controls .status")).to_have_text("completed")
    record(report,"active-turn-cannot-be-archived",postStatus=409,stopKeptUsable=True)

    use_chat(page,second)
    action(page,"Archive").click()
    action(page,"Restore")
    expected = state(page,origin,second)[1]
    peer_target={"projectId":project,"requestId":"archive-test-exchange",
       "senderThreadId":current["id"],"recipientThreadId":expected["id"],
       "prompt":"Is the archived conversation available?"}
    # The legacy no-epoch intent is blocked at the restored sender first.
    # With fresh epochs on both participants, the actively archived target
    # still rejects before any provider start.
    assert post(page.context,origin,"messages/send",peer_target)==409
    peer_target["expectedArchiveV1"]={"senderRevision":current["archiveRevision"],
                                      "recipientRevision":expected["archiveRevision"]}
    got=post(page.context,origin,"messages/send",peer_target)
    assert got==422,got
    assert post(page.context,origin,"supervisor/configure",
        {**fake_config,"requestId":"archive-test-link-archived","threadId":expected["id"]})==409
    assert state(page,origin,second)[1]==expected
    assert state(page,origin,named)[1]["turnId"]==current["turnId"]
    record(report,"direct-relay-does-not-target-archived-chat",legacySenderStatus=409,recipientStatus=422,attachmentStatus=409)
    return second,expected


def same_title_scope(page, origin, report, out):
    title="Two chats · Same title β"
    archive=page.get_by_role("button",name="Archive chat",exact=True)
    posts=[]
    page.on("request",lambda r: posts.append(urlsplit(r.url).path) if r.method=="POST" else None)
    for seq in range(2):
        page.locator('nav button[data-action="chat.new"]').click()
        page.locator("#chat-provider").select_option("claude")
        page.locator("#chat-model").fill("fixture")
        page.locator("#message").fill(title)
        page.get_by_role("button",name="Send message",exact=True).click()
        expect(page.locator("#chat-controls .status")).to_have_text("completed")
        if seq==0:
            archived_id=read(page,origin)["threads"][0]["id"]
            archive.click()
            action(page,"Restore")
    threads=read(page,origin)["threads"]
    ordinary_id=next(t["id"] for t in threads if not t["archived"])
    assert ordinary_id!=archived_id
    group=page.get_by_role("group",name="Archived chats",exact=True)
    archived=group.get_by_role("button",name=f"Archived chat: {title}",exact=True)
    current=page.locator("#chat-list").get_by_role("button",name=title,exact=True)
    expect(current).to_have_attribute("data-id",ordinary_id)
    expect(group).to_be_hidden()
    page.get_by_role("button",name="Archived chats",exact=True).click()
    expect(group).to_be_visible()
    expect(archived).to_have_attribute("data-id",archived_id)
    expect(archived).to_contain_text(title)
    expect(current).to_be_visible()
    page.screenshot(path=out/"same-title-archived-group.png")
    archived.click()
    expect(archived).to_have_attribute("aria-current","true")
    expect(current).to_have_attribute("aria-current","false")
    expect(page.get_by_role("button",name="Send message",exact=True)).to_have_count(0)
    page.get_by_role("button",name="Quick switch: search chats and missions").click()
    page.locator("#search").fill(title)
    options=page.locator('#matches [data-action="palette.chat"]:not([hidden])')
    expect(options).to_have_count(1)
    expect(options).to_have_attribute("data-id",ordinary_id)
    page.keyboard.press("Escape")
    action(page,"Restore").click()
    action(page,"Archive")
    page.get_by_role("button",name="Quick switch: search chats and missions").click()
    page.locator("#search").fill(title)
    expect(options).to_have_count(2)
    expect(options.locator(".palette-chat-caption")).to_have_count(2)
    assert sorted(options.evaluate_all("rows=>rows.map(r=>r.dataset.id)"))==sorted([ordinary_id,archived_id])
    assert posts==["/api/v1/chat/send","/api/v1/chat/archive","/api/v1/chat/send","/api/v1/chat/archive"]
    report["cases"].append({"id":"same-title-sight-and-ax-archive-separation","result":"PASS",
                            "archivedNamedGroup":True,"ordinaryOnlyUntilRestore":True,"automaticSends":0})


def main():
    args = options()
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    report = {"candidate":args.revision,"server":digest(args.server),
              "wasm":digest(args.dist/"dreaming_web_bg.wasm"),"css":digest(args.dist/"app.css"),
              "fixture":digest(fixture),"cases":[],"complete":False}
    with tempfile.TemporaryDirectory(prefix="dreaming-archive-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium,headless=True,
            chromium_sandbox=True,args=["--disable-background-networking"],env=isolated(root))
        report["browser"]=browser.version
        try:
            with service(args,root,process_fixture=fixture) as (origin,token):
                auth=browser.new_page()
                connect(auth,origin,token)
                context=browser.new_context(viewport={"width":1280,"height":850},
                    record_video_dir=args.out/"video",record_video_size={"width":1280,"height":850})
                context.add_cookies(auth.context.cookies(origin+"/api/v1/chat"))
                auth.context.close()
                try:
                    page=context.new_page()
                    peer=context.new_page()
                    page.goto(origin,wait_until="domcontentloaded")
                    expect(page.locator("nav")).to_be_visible()
                    name, expected=run(page,peer,origin,report,args.out)
                finally:
                    context.close()
            with service(args,root,process_fixture=fixture) as (origin,token):
                page=browser.new_page(viewport={"width":1280,"height":850})
                connect(page,origin,token)
                assert state(page,origin,name)[1]==expected
                page.locator("#chat-archive-toggle").click()
                use_chat(page,name)
                page.set_viewport_size({"width":320,"height":650})
                restore=action(page,"Restore")
                expect(restore).to_be_in_viewport(ratio=.95)
                assert restore.evaluate("""el=>{
                    const r=el.getBoundingClientRect();
                    return el.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2));
                }""")
                page.screenshot(path=args.out/"archived-narrow.png")
                event = []
                page.on("request",lambda r: event.append(urlsplit(r.url).path) if r.method=="POST" else None)
                action(page,"Restore").click()
                archive=action(page,"Archive")
                expect(archive).to_be_focused()
                expect(archive).to_be_in_viewport(ratio=.95)
                assert archive.evaluate("""el=>{
                    const r=el.getBoundingClientRect();
                    return el.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2));
                }""")
                expect(page.locator("#chat-archived-list button")).to_have_count(0)
                assert event == ["/api/v1/chat/archive"],event
                assert page.evaluate("document.documentElement.scrollWidth<=innerWidth")
                assert state(page,origin,name)[1]=={**expected,"archived":False,"archiveRevision":2}
                record(report,"restart-and-320px-restore-no-resume",viewport=[320,650],pointerCenterHit=True,focusRestored=True)
                page.context.close()
            twins=root/"same-title"
            twins.mkdir()
            with service(args,twins,process_fixture=fixture) as (origin,token):
                page=browser.new_page(viewport={"width":1280,"height":850})
                connect(page,origin,token)
                try:
                    same_title_scope(page,origin,report,args.out)
                finally:
                    page.context.close()
            report["complete"]=True
        finally:
            browser.close()
            (args.out/"cases.json").write_text(json.dumps(report,indent=2)+"\n")
    print("Chat archive cases:",len(report["cases"]))


if __name__=="__main__":
    main()
