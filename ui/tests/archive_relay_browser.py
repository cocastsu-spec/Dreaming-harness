"""Actual ordinary Relay button meets the archive epoch of its current rows.

Use the A/B paired Chromium + control fixture. Hold one real, authorized
POST before it reaches Rust; Archive and Restore the other chat via its
visible controls, then deliver the original body to the actual host.
"""
import json
import os
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from chat_archive import action
from chat_title import read, use_chat
from stop_reconnect import until


def new_chat(page,title,provider):
    page.locator('nav button[data-action="chat.new"]').click()
    page.locator("#chat-provider").select_option(provider)
    page.locator("#chat-model").fill("fixture")
    page.locator("#message").fill(title)
    page.get_by_role("button",name="Send message",exact=True).click()


def run(page, peer, origin, evidence, root):
    def starts():
        return len((root/"supervisor-loopback-history"/"fixture-started-turns.log").read_text().splitlines())
    page.set_default_timeout(6000)
    peer.set_default_timeout(6000)
    recipient, sender = "Live target for archive relay", "Live sender for archive relay"
    for provider, title in (("codex",recipient),("claude",sender)):
        new_chat(page,title,provider)
        expect(page.locator("#chat-controls .status")).to_have_text("completed")
    initial=read(page,origin)
    count=starts()
    assert count==1,count
    target=next(t for t in initial["threads"] if t["title"]==recipient)
    source=next(t for t in initial["threads"] if t["title"]==sender)
    assert target["archiveRevision"]==source["archiveRevision"]==0
    peer.goto(origin,wait_until="domcontentloaded")
    use_chat(peer,recipient)
    page.bring_to_front()
    page.get_by_role("button",name="Supervisor",exact=True).click()
    panel=page.locator("#relay-peers")
    form=page.locator('form[data-action="relay.peer"]')

    def pointer(prompt):
        expect(panel).to_be_visible()
        if panel.get_attribute("open") is None:
            panel.locator("summary").click()
        form.locator("#peer-recipient").select_option(target["id"])
        form.locator("#peer-request").fill(prompt)
        return form.get_by_role("button",name="Send one exchange",exact=True)

    endpoint="**/api/v1/messages/send"
    held=[]
    page.route(endpoint,lambda route:held.append(route))
    with page.expect_request(endpoint) as attempt:
        pointer("A queued user click, not a live provider run").click()
    old=attempt.value.post_data_json
    assert old["senderThreadId"]==source["id"] and old["recipientThreadId"]==target["id"]
    assert old["expectedArchiveV1"]=={"senderRevision":0,"recipientRevision":0}
    assert len(held)==1
    action(peer,"Archive").click()
    action(peer,"Restore")
    action(peer,"Restore").click()
    action(peer,"Archive")
    page.bring_to_front()
    with page.expect_response(endpoint) as denied:
        held[0].continue_()
    assert denied.value.status==409
    page.unroute(endpoint)
    after=read(page,origin)
    assert after["inbox"]==initial["inbox"]==[] and starts()==count
    assert next(t for t in after["threads"] if t["id"]==source["id"])==source
    assert next(t for t in after["threads"] if t["id"]==target["id"])=={**target,"archiveRevision":2}
    evidence["cases"].append(dict(id="browser-held-ordinary-relay-rejected-after-restore",status="PASS",
                                   hostHttp=409,providerRowsUnchanged=True,newCodexStarts=0))

    page.get_by_role("button",name="Refresh activity",exact=True).click()
    with page.expect_request(endpoint) as fresh, page.expect_response(endpoint) as accepted:
        pointer("Only this fresh deliberate click may resume").click()
    nxt=fresh.value.post_data_json
    assert nxt["expectedArchiveV1"]=={"senderRevision":0,"recipientRevision":2}
    assert nxt["requestId"]!=old["requestId"] and accepted.value.status==200
    until(page,lambda: sorted(x["stage"] for x in read(page,origin)["inbox"])==["consumed","replied"],
          "Exactly one explicit exchange did not finish")
    assert len(read(page,origin)["inbox"])==2 and starts()==count+1
    evidence["cases"].append(dict(id="browser-fresh-relay-uses-current-epochs",status="PASS",
                                   hostHttp=200,receiptStages=["consumed","replied"],newCodexStarts=1))


if __name__=="__main__":
    args=options()
    fixture=Path(os.environ["DREAMING_SUPERVISOR_FIXTURE"]).resolve(strict=True)
    report={"revision":args.revision,"host":digest(args.server),
            "wasm":digest(args.dist/"dreaming_web_bg.wasm"),"fixture":digest(fixture),
            "cases":[],"complete":False}
    with tempfile.TemporaryDirectory(prefix="dreaming-archive-relay-browser-") as tmp, sync_playwright() as pw:
        root=Path(tmp)
        browser=pw.chromium.launch(executable_path=args.chromium,headless=True,
                chromium_sandbox=True,args=["--disable-background-networking"],env=isolated(root))
        report["browser"]=browser.version
        try:
            with service(args,root,process_fixture=fixture) as (origin,token):
                context=browser.new_context(viewport={"width":1280,"height":850})
                try:
                    page=context.new_page()
                    connect(page,origin,token)
                    run(page,context.new_page(),origin,report,root)
                finally:
                    context.close()
            report["complete"]=True
        finally:
            browser.close()
            (args.out/"cases.json").write_text(json.dumps(report,indent=2)+"\n")
