"""Held actual old Start readback while actively reading the selected Direct chat."""
import json, sys, tempfile
from pathlib import Path
import os
from urllib.parse import urlsplit
from playwright.sync_api import expect, sync_playwright
from browser import connect, digest, isolated, options, service
from core_p20 import send
from p20_provider import install_fixture
A='alpha'
B='Late authorized mission'
C='Concurrent newer mission'
def observation(page):
    return page.evaluate("""() => ({
       active: document.activeElement?.id,
       query: document.getElementById('thread-query')?.value??null,
       match: document.getElementById('thread-hit')?.textContent??null,
       paletteQuery: document.getElementById('search')?.value??null,
       paletteChoice: document.getElementById(document.getElementById('search')?.getAttribute('aria-activedescendant'))?.title??null,
       openTool: !!document.querySelector('details.tool[open]'),
       opened: document.getElementById('mission-title')?.textContent??null,
       chat: document.querySelector('#chat-list [aria-current=true]')?.title??null,
       connected: !!document.getElementById('workspace')
    })""")
def run(case,args,browser,root):
    src=install_fixture(root)
    with service(args,root,process_fixture=src) as (origin,token):
        ctx=browser.new_context(viewport={'width':1200,'height':850})
        page=ctx.new_page()
        try:
            connect(page,origin,token)
            expect(page.locator('#updates')).to_have_attribute('data-channel','connected')
            page.keyboard.press('Alt+c')
            page.locator('#chat-model').fill('fixture')
            send(page,A)
            expect(page.locator('#chat-controls .status')).to_have_attribute('data-state','completed')
            expect(page.locator('#chat-history .answer p')).to_contain_text(A)
            page.locator('nav [data-action=new]').click()
            page.locator('#objective').fill(B)
            seen=[]
            page.on('request',lambda r:seen.append(urlsplit(r.url).path) if r.method=='POST' else None)
            cdp=page.context.new_cdp_session(page)
            held=[]
            cdp.on('Fetch.requestPaused',lambda ev:held.append((ev['requestId'],ev.get('responseStatusCode'))))
            cdp.send('Fetch.enable',{'patterns':[{'urlPattern':origin.rstrip('/')+'/api/v1/commands','requestStage':'Response'}]})
            try:
                page.locator('form.composer button.primary').click()
                for _ in range(100):
                    if held: break
                    page.wait_for_timeout(20)
                assert len(held)==1 and held[0][1]==200, "No single real accepted Start"
                page.locator('#chat-list button[title="'+A+'"]').click()
                expect(page.locator('#mission-title')).to_have_text(A)
                if case in ('find','newer-revision'):
                    page.locator('#thread-find').click()
                    page.locator('#thread-query').fill('transcript')
                    expect(page.locator('#thread-hit')).to_have_text('transcript')
                    expect(page.locator('#thread-query')).to_be_focused()
                elif case=='palette':
                    page.keyboard.press('Control+k')
                    query=page.locator('#search')
                    expect(query).to_be_focused()
                    query.fill(A)
                    expect(page.locator('#matches button[aria-selected=true]')).to_have_attribute('title',A)
                else:
                    page.locator('#chat-history details.tool').first.locator('summary').click()
                    expect(page.locator('#chat-history details.tool[open] code').first).to_be_visible()
                newest=None
                if case=='newer-revision':
                    peer=page.context.new_page()
                    try:
                        peer.goto(origin,wait_until='domcontentloaded')
                        expect(peer.locator('nav .row').filter(has_text=B)).to_be_visible()
                        peer.locator('nav [data-action=new]').click()
                        peer.locator('#objective').fill(C)
                        with peer.expect_response(lambda r:r.url.endswith('/commands')) as receipt:
                            peer.locator('form.composer button.primary').click()
                        assert receipt.value.status==200
                        newer=peer.context.request.get(origin.rstrip('/')+'/api/v1/workspace').json()
                        newest=int(newer['revision'])
                        assert any(m['objective']==C for m in newer['missions'])
                        expect(page.locator('#updates')).to_have_attribute('data-pending',str(newest))
                    finally:
                        peer.close()
                old=observation(page)
                page.evaluate("() => {window.qaOriginalFeed = document.getElementById('feed');}")

                page.screenshot(path=str(args.out/(case+'-before.png')))
                cdp.send('Fetch.continueResponse',{'requestId':held[0][0]})
                expect(page.locator('#busy')).to_be_empty()
                expect(page.locator('nav .row').filter(has_text=B)).to_be_visible()
                new=observation(page)
                same_node=page.evaluate("window.qaOriginalFeed === document.getElementById('feed')")

                page.screenshot(path=str(args.out/(case+'-after.png')))
                assert seen==['/api/v1/commands'], seen
                if case=='newer-revision':
                    pending_ok=page.locator('#updates').get_attribute('data-pending')==str(newest)
                    not_reported=page.locator('nav .row').filter(has_text=C).count()==0
                    page.locator('header [data-action=refresh]').click()
                    expect(page.locator('#busy')).to_be_empty()
                    expect(page.locator('nav .row').filter(has_text=C)).to_be_visible()
                    expect(page.locator('#updates')).not_to_have_attribute('data-pending',str(newest))
                    expect(page.locator('#mission-title')).to_have_text(A)
                    outcome=pending_ok and not_reported and not same_node and old['chat']==new['chat']
                    return {'id':case,'expected':'Do not use narrow DOM shortcut for older receipt while newer SSE is pending; authorized Refresh clears it.',
                            'before':old,'after':new,'newest': newest,'pendingRetained':pending_ok,'newerMissionOnlyAfterRefresh':not_reported,
                            'sameFeedNode':same_node,'receiptStatus':held[0][1],'postCount':len(seen),'result':'PASS' if outcome else 'FAIL'}
                return {'id':case,'expected':'selected chat and already visible reader context retained','before':old,'after':new,
                         'sameFeedNode':same_node,'receiptStatus':held[0][1],'postCount':len(seen),
                         'result':'PASS' if old==new and same_node else 'FAIL'}
            finally:
                cdp.send('Fetch.disable');cdp.detach()
        finally: ctx.close()
def main():
    args=options()
    rows=[]
    available = ('find','open-tool','palette','newer-revision')
    selected = os.environ.get('READER_CASES',','.join(available)).split(',')
    if not selected or len(set(selected)) != len(selected) or set(selected) - set(available):
        raise ValueError('Unknown or repeated scenario')
    with sync_playwright() as pw, tempfile.TemporaryDirectory() as temp:
        browser=pw.chromium.launch(executable_path=args.chromium,headless=True,chromium_sandbox=True,env=isolated(Path(temp)),args=['--disable-background-networking'])
        for case in selected:
            try:
                with tempfile.TemporaryDirectory() as scratch:
                    row=run(case,args,browser,Path(scratch))
            except Exception as err:
                row={'id':case,'result':'SETUP_OR_ORACLE_FAILURE','detail':str(err)[:500]}
            rows.append(row)
            print(case,row['result'],flush=True)
        browser.close()
    final={'candidate':args.revision,'environment':'Chromium sandboxed; real WASM/server, controlled provider, one accepted Start delayed after server commit.',
           'artifacts':{p.name:digest(p) for p in (args.server,*args.dist.iterdir()) if p.is_file()},
           'rows':rows}
    (args.out/'results.json').write_text(json.dumps(final,indent=2,ensure_ascii=False)+'\n')
    return not all(r['result']=='PASS' for r in rows)
if __name__=='__main__':sys.exit(main())
