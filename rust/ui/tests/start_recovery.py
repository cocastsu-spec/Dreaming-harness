"""Actual local Start with throttled body. Never synthesize a response or grant."""
import json
from pathlib import Path
import tempfile
from time import monotonic

from browser import options, connect, isolated, service, digest
from stop_race import durable, settle
from playwright.sync_api import sync_playwright, expect


def exercise(page, peer, origin):
    command=origin+'/api/v1/commands'
    reads, posts, headers, completed, failed=[],[],[],[],[]
    def sent(r):
        if r.url==command:
            posts.append(True)
        if r.url==origin+'/api/v1/workspace':
            reads.append(True)
    page.on('request',sent)
    page.on('response',lambda r: headers.append(r.status) if r.url==command else None)
    page.on('requestfinished',lambda r: completed.append(True) if r.url==command else None)
    page.on('requestfailed',lambda r: failed.append(True) if r.url==command else None)
    page.evaluate("""() => {
        window.refreshClicks=0;
        addEventListener('click',e=>{if(e.isTrusted && e.target.closest('button[data-action=refresh]'))window.refreshClicks++},true)
    }""")
    objective='Check the local project. '+('Read "a", "b" and "c". '*174)
    assert len(objective.encode())<=4096
    field=page.locator('#objective')
    start=page.locator('form.composer button')
    stop=page.locator('button[data-action=stop]')
    busy=page.locator('#busy')
    alert=page.locator('main [role=alert]')
    rows=page.locator('nav .row')
    notice=page.locator('#updates[data-pending]')
    refresh=page.locator('header [data-action=refresh]')
    field.fill(objective)
    session=page.context.new_cdp_session(page)
    def throttle(rules):
        session.send('Network.emulateNetworkConditionsByRule',{'matchedNetworkConditions':rules})
    throttle([dict(urlPattern=command,latency=0,downloadThroughput=350,uploadThroughput=-1)])
    try:
        t=monotonic()
        start.click()
        expect(notice).to_have_count(1,timeout=8000)
        expect(busy).to_have_text('Waiting for the server…')
        expect(start).to_be_disabled()
        # The peer is a separate tab with its own authenticated request; nothing
        # is sent to the blocked tab to populate or change its mission list.
        truth=durable(peer)
        assert truth==dict(revision=1,missions=[['planning',1,1]])
        end=t+8
        while not headers and monotonic()<end:
            page.wait_for_timeout(40)
        assert headers==[200] and not completed and not failed
        header=round((monotonic()-t)*1000)
        draft='Next independent objective.'
        field.fill(draft)
        field.evaluate("e=>{e.focus();e.setSelectionRange(3,16,'backward')}")
        page.keyboard.press('Control+Enter')
        expect(busy).to_have_text('Waiting for the server…')
        expect(alert).to_contain_text('No confirmation for Start',timeout=15000)
        settle(page,lambda:len(failed)==1)
        pending=dict(lastKnownDraft=field.input_value()==draft,
                     focused=field.evaluate("e=>e===document.activeElement"),
                     selection=field.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]"),
                     notice=alert.count(),busy=bool(busy.text_content()),newHint=notice.count(),
                     staleStart=start.is_disabled(),availableStops=stop.count(),visibleMissions=rows.count(),
                     commandCount=len(posts),completed=len(completed),deliveryFailures=len(failed),workspaceReads=len(reads))
        page.keyboard.press('Control+Enter')
        page.wait_for_timeout(100)
        expect(alert).to_contain_text('No confirmation for Start')
        assert len(posts)==1 and not reads
        refresh.click()
        expect(rows).to_have_count(1)
        expect(busy).to_be_empty()
        expect(alert).to_have_count(0)
        result=dict(headerMs=header,sampleMs=round((monotonic()-t)*1000),
            peerRead=truth,beforeRefresh=pending,afterRefresh=dict(clicks=page.evaluate("window.refreshClicks"),
            reads=len(reads),commandCount=len(posts),availableStops=stop.count(),visibleMissions=rows.count(),
            stillWaiting=bool(busy.text_content())))
        print(json.dumps(result),flush=True)
    finally:
        throttle([])
        session.detach()
    expect(field).to_have_value(draft)
    assert field.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]")==[3,16,'backward']
    # Choose the actual server-originated row explicitly. The UI must not
    # infer a Mission from a matching objective or the arrival of an SSE.
    assert rows.get_attribute('title')==objective
    rows.click()
    expect(stop).to_be_enabled()
    stop.click()
    expect(page.locator('main .status').first).to_have_text('stopped')
    result['final']=durable(peer)
    result['commandsAfterExplicitStop']=len(posts)
    return result


def run(args):
    with tempfile.TemporaryDirectory(prefix='dreaming-start-') as tmp, sync_playwright() as pw:
        root=Path(tmp)
        browser=pw.chromium.launch(executable_path=args.chromium,headless=True,chromium_sandbox=True,
                                  args=['--disable-background-networking'],env=isolated(root))
        try:
            with service(args,root) as (origin,code):
                context=browser.new_context(viewport={'width':1440,'height':900})
                page=context.new_page()
                connect(page,origin,code)
                expect(page.locator('#updates')).to_have_attribute('data-channel','connected')
                peer=context.new_page()
                peer.goto(origin,wait_until='domcontentloaded')
                expect(peer.locator('#updates')).to_have_attribute('data-channel','connected')
                assert durable(peer)==dict(revision=0,missions=[])
                result=exercise(page,peer,origin)
                data=dict(candidate=args.revision,browser=browser.version,probeSha256=digest(Path(__file__)),
                          serverSha256=digest(args.server),wasmSha256=digest(args.dist/'dreaming_web_bg.wasm'),result=result)
                (args.out/'start-recovery.json').write_text(json.dumps(data,indent=2)+'\n')
                context.close()
                pending=result['beforeRefresh']
                assert pending['notice']==1 and not pending['busy'] and pending['newHint']==1
                assert pending['lastKnownDraft'] and pending['focused'] and pending['selection']==[3,16,'backward']
                assert pending['staleStart'] and pending['availableStops']==pending['visibleMissions']==0
                assert pending['commandCount']==pending['deliveryFailures']==1
                assert pending['workspaceReads']==pending['completed']==0
                explicit=result['afterRefresh']
                assert explicit['reads']==explicit['commandCount']==explicit['clicks']==1
                assert explicit['availableStops']==0 and explicit['visibleMissions']==1 and not explicit['stillWaiting']
                assert result['commandsAfterExplicitStop']==2 and result['final']==dict(revision=2,missions=[['stopped',2,3]])
        finally:
            browser.close()


if __name__=='__main__':
    try:
        run(options())
    except Exception as exc:
        import traceback
        print('Start check failed',type(exc).__name__,[f.lineno for f in traceback.extract_tb(exc.__traceback__) if f.filename==__file__])
        raise SystemExit(1) from None
