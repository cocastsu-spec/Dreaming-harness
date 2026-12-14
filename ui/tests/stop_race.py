"""D17 isolated local Stop regression. Only delay browser delivery of the real response."""
import json
from pathlib import Path
import tempfile
from time import monotonic

from browser import options, connect, isolated, service, digest
from playwright.sync_api import sync_playwright, expect


def durable(page):
    return page.evaluate("""async () => {
        const reply=await fetch('/api/v1/workspace',{credentials:'same-origin',cache:'no-store'});
        if(reply.status!==200)throw Error('Expected authenticated readback');
        const w=await reply.json();
        return {revision:w.revision,missions:w.missions.map(m=>[m.status,m.generation,m.revision])};
    }""")


def settle(page, test):
    end=monotonic()+5
    while not test() and monotonic()<end:
        page.wait_for_timeout(25)
    assert test(), "Timed out waiting for the real response"


def stopped_status(page):
    # innerText includes the capitalization used for the visible heading.
    # The machine state and DOM text remain canonical across a restart.
    label = page.locator("main .run-heading .status")
    expect(label).to_be_visible()
    expect(label).to_have_attribute("data-state", "stopped")
    expect(label).to_have_text("Stopped", use_inner_text=True)
    return label.text_content()


def duplicate(page, origin):
    paused=[]
    commands = []
    endpoint = origin + "/api/v1/commands"
    page.on("request", lambda req: commands.append(req.method) if req.url == endpoint else None)
    c=page.context.new_cdp_session(page)
    c.on("Fetch.requestPaused",lambda event:paused.append((event["requestId"],event["responseStatusCode"])))
    c.send("Fetch.enable",{"patterns":[{"urlPattern":endpoint,"requestStage":"Response"}]})
    stop=page.locator('button[data-action="stop"]')
    page.evaluate("""() => {
        window.stopClicks=0;
        addEventListener('click',e=>{if(e.isTrusted && e.target.closest('button[data-action=stop]'))window.stopClicks++},true);
    }""")
    try:
        before=durable(page)
        stop.click()
        settle(page,lambda:len(paused)==1)
        assert paused[0][1]==200
        expect(page.locator("#busy")).to_have_text("Waiting for the server…")
        expect(page.locator("main .status").first).to_have_text("planning")
        expect(stop).to_be_enabled()
        stop.click()
        page.wait_for_timeout(300)
        assert page.evaluate("window.stopClicks")==2
        if len(paused)>1:
            c.send("Fetch.continueRequest",{"requestId":paused[1][0]})
            expect(page.locator("#busy")).to_be_empty()
        c.send("Fetch.continueRequest",{"requestId":paused[0][0]})
        expect(page.locator("#busy")).to_be_empty()
        page.wait_for_timeout(150)
        stored=durable(page)
        return dict(before=before, trustedClicks=2, commands=commands, statuses=[t[1] for t in paused],
                    current=stopped_status(page),
                    stopButtons=stop.count(), staleAlerts=page.locator("main [role=alert]").count(),
                    pending=page.locator("#updates").get_attribute("data-pending") is not None,
                    durable=stored)
    finally:
        c.send("Fetch.disable")
        c.detach()


def test(args):
    with tempfile.TemporaryDirectory(prefix="dreaming-stop-") as tmp, sync_playwright() as pw:
        root=Path(tmp)
        browser=pw.chromium.launch(executable_path=args.chromium,headless=True,chromium_sandbox=True,
                                   args=["--disable-background-networking"],env=isolated(root))
        try:
            with service(args,root) as (origin,code):
                page=browser.new_page(viewport={"width":1440,"height":900})
                connect(page,origin,code)
                expect(page.locator("#updates")).to_have_attribute("data-channel","connected")
                page.locator("#objective").fill("Stop one ordinary mission")
                page.locator("form.composer button").click()
                expect(page.locator("main .status").first).to_have_text("planning")
                result=duplicate(page,origin)
                page.close()
            with service(args,root) as (origin,code):
                page=browser.new_page(viewport={"width":1440,"height":900})
                connect(page,origin,code)
                result["restart"]=durable(page)
                result["restartStatus"]=stopped_status(page)
            data=dict(candidate=args.revision,browser=browser.version,probeSha256=digest(Path(__file__)),
                      serverSha256=digest(args.server),wasmSha256=digest(args.dist/"dreaming_web_bg.wasm"),
                      result=result)
            (args.out/"duplicate-stop.json").write_text(json.dumps(data,indent=2)+"\n")
            print(json.dumps(data))
            assert result["commands"] == ["POST"]
            assert result["statuses"]==[200]
            assert result["before"]["revision"]+1==result["durable"]["revision"]
            assert result["durable"]==result["restart"] and result["durable"]["missions"][0][0]=="stopped"
            assert result["current"]==result["restartStatus"]=="stopped"
            assert not result["pending"] and not result["staleAlerts"] and result["stopButtons"]==0
        finally:
            browser.close()


if __name__=="__main__":
    try:
        test(options())
    except Exception as exc:
        import traceback
        print("Test stopped",type(exc).__name__,[f.lineno for f in traceback.extract_tb(exc.__traceback__) if f.filename==__file__])
        raise SystemExit(1) from None
