"""D17: bound an unconfirmed Stop without inferring the state of the real local service."""
import json
from pathlib import Path
import tempfile
from time import monotonic

from browser import options, connect, isolated, service, digest
from stop_race import durable, settle
from playwright.sync_api import sync_playwright, expect


def check(page, origin, body):
    endpoint=origin+"/api/v1/commands"
    # Enough real rows to deliver the 200 headers well before the body can complete.
    for i in range(10 if body else 1):
        if i:
            page.keyboard.press("Alt+n")
        page.locator("#objective").fill(f"Ordinary mission {i}: "+("work "*80))
        page.locator("form.composer button").click()
        expect(page.locator("main .objective")).to_contain_text(f"Ordinary mission {i}:")
    stop=page.locator('button[data-action="stop"]')
    alert=page.locator('main [role=alert]')
    refresh=page.locator('header [data-action="refresh"]')
    current=page.locator("main .status").first
    busy=page.locator("#busy")
    before=durable(page)
    commands,reads,headers,failed,completed=[],[],[],[],[]
    def count(request):
        if request.url==endpoint:
            commands.append(True)
        elif request.url==origin+"/api/v1/workspace":
            reads.append(True)
    page.on("request",count)
    page.on("response",lambda r:headers.append(r.status) if r.url==endpoint else None)
    page.on("requestfailed",lambda r:failed.append(True) if r.url==endpoint else None)
    page.on("requestfinished",lambda r:completed.append(True) if r.url==endpoint else None)
    session=page.context.new_cdp_session(page)
    def bandwidth(rules):
        session.send("Network.emulateNetworkConditionsByRule",{"matchedNetworkConditions":rules})
    if body:
        bandwidth([dict(urlPattern=endpoint,latency=0,downloadThroughput=500,uploadThroughput=-1)])
    else:
        held=[]
        session.on("Fetch.requestPaused",lambda e:held.append(True))
        session.send("Fetch.enable",{"patterns":[{"urlPattern":endpoint,"requestStage":"Request"}]})
    try:
        start=monotonic()
        stop.click()
        settle(page,lambda:headers==[200] if body else len(held)==1)
        first_ms=round((monotonic()-start)*1000)
        expect(busy).to_have_text("Waiting for the server…")
        stop.click()
        expect(alert).to_contain_text("No confirmation for Stop",timeout=15000)
        elapsed=round((monotonic()-start)*1000)
        expect(alert).to_contain_text("last known state")
        expect(current).to_have_text("planning")
        expect(stop).to_be_enabled()
        expect(busy).to_be_empty()
        settle(page,lambda:len(failed)==1)
        assert elapsed>=9500 and not completed and len(commands)==1 and not reads
        assert headers==([200] if body else [])
    finally:
        if body:
            bandwidth([])
        else:
            session.send("Fetch.disable")
        session.detach()
    # No implicit POST, no state inferred from the timeout, no late result applied.
    page.wait_for_timeout(350)
    expect(alert).to_contain_text("last known state")
    expect(current).to_have_text("planning")
    assert len(commands)==1 and not reads
    refresh.click()
    expect(alert).to_have_count(0)
    expect(busy).to_be_empty()
    assert len(reads)==1 and len(commands)==1
    if body:
        expect(current).to_have_text("stopped")
        expect(stop).to_have_count(0)
    else:
        expect(current).to_have_text("planning")
        assert durable(page)==before
        stop.click()
        expect(current).to_have_text("stopped")
        assert len(commands)==2
    final=durable(page)
    assert before["revision"]+1==final["revision"]
    assert final["missions"][0][0]=="stopped"
    return dict(stall="after headers" if body else "before send",firstSignalMs=first_ms,
                waitMs=elapsed,timeoutHeader=200 if body else None,deliveryFailures=len(failed),
                postAttempts=len(commands),automaticRetry=False,readBeforeRefresh=False,
                explicitRetry=not body,revisionDelta=1,confirmed="stopped")


def run(args):
    with tempfile.TemporaryDirectory(prefix="dreaming-deadline-") as tmp, sync_playwright() as pw:
        root=Path(tmp)
        browser=pw.chromium.launch(executable_path=args.chromium,headless=True,chromium_sandbox=True,
                                  args=["--disable-background-networking"],env=isolated(root))
        try:
            report=dict(candidate=args.revision,browser=browser.version,probeSha256=digest(Path(__file__)),
                        serverSha256=digest(args.server),wasmSha256=digest(args.dist/"dreaming_web_bg.wasm"),
                        results=[])
            for body in (True,False):
                folder=root/("body" if body else "request")
                folder.mkdir()
                with service(args,folder) as (origin,code):
                    page=browser.new_page(viewport={"width":1440,"height":900})
                    connect(page,origin,code)
                    expect(page.locator("#updates")).to_have_attribute("data-channel","connected")
                    result=check(page,origin,body)
                    page.close()
                print(json.dumps(result),flush=True)
                report["results"].append(result)
                (args.out/"stop-deadline.json").write_text(json.dumps(report,indent=2)+"\n")
        finally:
            browser.close()


if __name__=="__main__":
    try:
        run(options())
    except Exception as exc:
        import traceback
        print("Deadline check failed",type(exc).__name__,[f.lineno for f in traceback.extract_tb(exc.__traceback__) if f.filename==__file__])
        raise SystemExit(1) from None
