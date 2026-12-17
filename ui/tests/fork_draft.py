"""Browser/WASM through real Linux Embedded adapter; not native Windows.

Only transport conversion and the final test provider are controlled. Local
project, authorization, persisted turns, and readbacks are actual Rust.
"""
import argparse
import hashlib
import json
import re
import select
import subprocess
from pathlib import Path
from urllib.parse import urlsplit
from playwright.sync_api import expect, sync_playwright

ORIGIN = "https://dreaming.localhost"
FORK = "/api/v1/chat/fork-draft"
SEND = "/api/v1/chat/send"
ORIGINAL = "Source draft fixture"
SELECTED = "Rewrite this second request 🦀"
QUOTED = (
    "Earlier dialogue (quoted reference):\n\n> Earlier user:\n> First request\n\n"
    "> Earlier assistant:\n> Prior literal <b>quoted context</b>\n> "
    + "Q" * 920 + "\n\nDraft request:\n" + SELECTED
)
ASSETS = {
    "/": ("index.html", "text/html; charset=utf-8"),
    "/app.css": ("app.css", "text/css; charset=utf-8"),
    "/boot.js": ("boot.js", "text/javascript; charset=utf-8"),
    "/dreaming_web.js": ("dreaming_web.js", "text/javascript; charset=utf-8"),
    "/dreaming_web_bg.wasm": ("dreaming_web_bg.wasm", "application/wasm"),
}
ALLOW = {
    "x-dreaming-view", "origin", "host", "content-type", "sec-fetch-site",
    "cookie", "authorization", "proxy-authorization",
}


def command(child, data):
    child.stdin.write((json.dumps(data, ensure_ascii=False) + "\n").encode())
    child.stdin.flush()
    assert select.select([child.stdout], [], [], 12)[0]
    line = child.stdout.readline()
    assert line, "Embedded fixture exited"
    return json.loads(line)


def digest(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def test(args, child):
    assert all(p.is_file() for p in (args.bridge, args.chromium))
    assets = {path: ((args.dist / name).read_bytes(), mime) for path, (name,mime) in ASSETS.items()}
    brand=Path(__file__).resolve().parents[2] / "assets/dreaming-slp/icon-192x192.png"
    assets["/brand.png"]=(brand.read_bytes(),"image/png")
    statuses = []
    sends = []
    browser_errors = []
    outcomes = []
    retained = {}
    state = {"hold_preview": False}
    def checkpoint(passed):
        outcomes.append(passed)
        args.out.with_name("progress.json").write_text(json.dumps({
            "completedChecks":outcomes,"forkHTTP":statuses,"explicitSendCount":len(sends),
            "scope":"in-progress qualified partial checks only", "compact":args.compact,
        },indent=2,ensure_ascii=False)+"\n")
    with sync_playwright() as pw:
        browser = pw.chromium.launch(
            executable_path=str(args.chromium),headless=True,chromium_sandbox=True,
            args=["--disable-background-networking"]
        )
        context = browser.new_context(service_workers="block",
            viewport={"width": 320 if args.compact else 1160, "height": 640 if args.compact else 860},
            forced_colors="active" if args.compact else "none", reduced_motion="reduce")
        page = context.new_page()
        page.set_default_timeout(9000)
        page.on("pageerror",lambda error:browser_errors.append(type(error).__name__))

        def forward(route):
            req=route.request
            path=urlsplit(req.url).path
            assert req.url==ORIGIN+path
            if path in assets and req.method=="GET":
                payload, mime=assets[path]
                route.fulfill(status=200,body=payload,content_type=mime)
                return
            assert (req.method,path) in {
                ("GET","/api/v1/chat"),("GET","/api/v1/workspace"),
                ("GET","/api/v1/local-appearance"),("POST",FORK),("POST",SEND),
            }
            raw=req.post_data or ""
            result=command(child,{"op":"request","method":req.method,"path":path,
                "headers":{k:v for k,v in req.all_headers().items() if k in ALLOW},"body":raw})
            if path==SEND:
                sends.append(json.loads(raw))
            if path==FORK:
                q=json.loads(raw)
                statuses.append((q["phase"],result["status"]))
                if result["status"]!=200:
                    assert SELECTED not in result["body"] and "DO_NOT_LIST" not in result["body"]
                if state["hold_preview"] and q["phase"]=="preview":
                    state["hold_preview"]=False
                    retained["entry"]=(route,result)
                    return
            route.fulfill(status=result["status"],body=result["body"],
                content_type=result["type"] or "application/json",headers={"cache-control":"no-store"})

        page.route("**/*",forward)
        page.goto(ORIGIN,wait_until="domcontentloaded")
        opener=page.get_by_role("button",name="Draft from this message",exact=True)
        dialog=page.get_by_role("dialog",name="Draft from this message",exact=True)
        request=page.locator("#message")
        edit=page.get_by_role("button",name="Open unsent draft",exact=True)
        def open_rail():
            if not page.locator("#project-nav").is_visible():
                page.get_by_role("button", name="Toggle project list", exact=True).click()
            expect(page.locator("#project-nav")).to_be_visible()

        def source(title=ORIGINAL):
            open_rail()
            page.locator("#chat-list").get_by_role("button", name=title, exact=True).click()
            expect(opener).to_be_visible()

        def new_chat():
            open_rail()
            page.locator("#project-nav").get_by_role("button", name="New chat", exact=True).click()

        def hittable(locator):
            locator.scroll_into_view_if_needed()
            assert locator.evaluate("""el => {
                const b=el.getBoundingClientRect();
                const x=b.left+b.width/2, y=b.top+b.height/2;
                const hit=document.elementFromPoint(x,y);
                return b.width>0 && b.height>0 && x>0 && x<innerWidth && y>0 && y<innerHeight
                   && (hit===el || !!hit && el.contains(hit));
            }"""),"visible control center is clipped or covered"

        def choose():
            opener.click()
            expect(dialog).to_be_visible()
            select_message=dialog.get_by_label("Choose a recent user message")
            select_message.select_option("5")
            review=dialog.get_by_role("button",name="Review earlier dialogue")
            hittable(review)
            review.click()

        def preview():
            choose()
            expect(edit).to_be_visible()
            expect(dialog).to_contain_text(SELECTED)
            expect(dialog).to_contain_text("Prior literal <b>quoted context</b>")
            expect(dialog).to_contain_text("Q" * 920)
            hittable(edit)
            hittable(dialog.get_by_role("button",name="Cancel",exact=True))
            expect(dialog).to_contain_text("3 earlier items not included")
            expect(dialog).not_to_contain_text("DO_NOT_COPY")
            assert dialog.locator("b").count()==0  # literal syntax, never interpreted markup
            inner=dialog.bounding_box()
            assert inner and inner["width"]<=page.viewport_size["width"]
            assert inner["height"]<=page.viewport_size["height"]
            projected=command(child,{"op":"inspect"})
            assert projected["providerWitness"] is None and projected["databaseBytesUnchanged"]

        def cancel():
            dialog.get_by_role("button",name="Cancel",exact=True).click()
            expect(dialog).to_have_count(0)
            expect(opener).to_be_focused()

        for title in ("Unverified legacy fixture","Historical Relay fixture"):
            source(title)
            opener.click()
            expect(dialog.get_by_role("status")).to_contain_text("no verified direct-owner messages")
            assert statuses[-1]==("choices",422)
            expect(dialog.get_by_label("Choose a recent user message")).to_have_count(0)
            expect(dialog).not_to_contain_text("DO_NOT_LIST")
            cancel()
        checkpoint("unverified legacy and completed Relay source have no chooser or leaked excerpt")

        source()
        request.fill("Source-specific unsent draft")
        preview()
        cancel()
        expect(request).to_have_value("Source-specific unsent draft")
        checkpoint("review correct earlier ordered literal text, deny hidden receipt/tool/peer/later, cancel preserves source draft")

        # Existing draft in the same new-chat slot is never dislodged.
        new_chat()
        request.fill("An unrelated New chat draft")
        source()
        before_count=len(statuses)
        opener.click()
        expect(page.get_by_text("save or clear any existing New chat draft",exact=False)).to_be_visible()
        expect(dialog).to_have_count(0)
        assert len(statuses)==before_count
        new_chat()
        expect(request).to_have_value("An unrelated New chat draft")
        request.fill("")
        source()
        expect(request).to_have_value("Source-specific unsent draft")
        checkpoint("new-chat slot conflict leaves both existing drafts untouched and no fork request")

        # Delay only the real fixture reply. The old read must not reopen the
        # modal, replace text, or create a record when it finally arrives.
        state["hold_preview"]=True
        original_opener=opener.element_handle()
        original_composer=request.element_handle()
        choose()
        expect(dialog.get_by_role("status")).to_contain_text("Checking earlier dialogue")
        assert "entry" in retained
        cancel()
        pending,response=retained.pop("entry")
        pending.fulfill(status=response["status"],body=response["body"],content_type=response["type"])
        expect(dialog).to_have_count(0)
        expect(request).to_have_value("Source-specific unsent draft")
        assert original_opener.evaluate("(el) => el.isConnected && document.activeElement === el")
        assert original_composer.evaluate("(el) => el === document.getElementById('message')")
        checkpoint("late successful real readback after Cancel retired; same DOM focus and composer")

        opener.click()
        picker=dialog.get_by_label("Choose a recent user message")
        picker.select_option("5")
        command(child,{"op":"deny_next"})
        dialog.get_by_role("button",name="Review earlier dialogue").click()
        expect(dialog.get_by_role("status")).to_contain_text("authorized desktop workspace")
        assert statuses[-1]==("preview",403)
        cancel()
        checkpoint("foreign-window Embedded denial invisible to destination draft")

        preview()
        assert command(child,{"op":"restart"})=={"restarted":True}
        edit.click()
        expect(dialog.get_by_role("status")).to_contain_text("changed")
        assert statuses[-1]==("confirm",409)
        cancel()
        assert not sends
        assert command(child,{"op":"inspect"})["threads"]==3
        checkpoint("exact old preview rejects after real private host restart")

        page.reload(wait_until="domcontentloaded")
        source()
        preview()
        dialog.get_by_role("checkbox",name=re.compile("Include this quoted dialogue")).check()
        edit.click()
        expect(dialog).to_have_count(0)
        expect(request).to_have_value(QUOTED)
        assert statuses[-1]==("confirm",200)
        assert not sends
        unchanged=command(child,{"op":"inspect"})
        assert unchanged=={"threads":3,"persistedReadback":False,"unchangedSourceAndProject":True,
                           "databaseBytesUnchanged":True,"providerWitness":None}
        provider=page.locator("#chat-provider")
        expect(provider).to_have_value("")
        submit=page.get_by_role("button",name="Send message",exact=True)
        expect(submit).to_be_disabled()
        checkpoint("literal exact quoted draft is visibly unsent, no provider session or persisted chat")

        provider.select_option("codex")
        expect(submit).to_be_enabled()
        submit.click()
        expect(page.get_by_text("Controlled new-turn receipt",exact=True)).to_be_visible()
        assert len(sends)==1 and sends[0]["prompt"]==QUOTED
        assert all(field not in sends[0] for field in ("threadId","routerInstanceId","profile","expectedEditV1"))
        assert sends[0].get("mode") in (None,"read-only")
        expect(page.locator(".chat-state .status")).to_have_attribute("data-state","completed")
        proved=command(child,{"op":"inspect","durable":True})
        assert proved=={"threads":4,"persistedReadback":True,"unchangedSourceAndProject":True,
                        "databaseBytesUnchanged":False,
                        "providerWitness":{"freshReadOnly":True,"promptDigest":digest(QUOTED.encode())}}
        checkpoint("only intentional Send starts one fresh read-only fixture turn; no native resume or project effect")
        assert not browser_errors,browser_errors
        browser.close()
    return {
        "scope":"Linux assisted Chromium + actual Embedded; controlled native process only, NOT Windows",
        "compact":args.compact,"checks":outcomes,"ForkHTTP":statuses,"explicitSendCount":len(sends),
        "assetDigests":{name:digest(payload) for name,(payload,_) in assets.items()}
    }


def main():
    p=argparse.ArgumentParser()
    p.add_argument("--bridge",required=True,type=Path)
    p.add_argument("--dist",required=True,type=Path)
    p.add_argument("--chromium",required=True,type=Path)
    p.add_argument("--out",required=True,type=Path)
    p.add_argument("--compact",action="store_true")
    args=p.parse_args()
    args.out.parent.mkdir(parents=True,exist_ok=True)
    with (args.out.parent / "fork-draft-fixture-stderr.log").open("wb") as errors:
        child=subprocess.Popen([str(args.bridge.resolve(strict=True))],stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,stderr=errors,env={"PATH":"/usr/bin:/bin","LANG":"C.UTF-8"})
        try:
            result=test(args,child)
        finally:
            child.stdin.close()
            try:
                assert child.wait(timeout=10)==0
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
                raise
    args.out.write_text(json.dumps(result,indent=2,ensure_ascii=False)+"\n")
    print(json.dumps(result,ensure_ascii=False))


if __name__=="__main__":
    main()
