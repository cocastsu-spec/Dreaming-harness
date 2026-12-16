"""Real Chromium test of late accepted Mission Start versus owner navigation.

No real identity/provider, native renderer, external workspace or network.
Each run starts a fresh isolated Rust host and browser context. The test
pauses delivery via CDP only after a real HTTP 200; it never fabricates
a host's accepted command. Never log credentials or browser storage.
"""
from contextlib import contextmanager
import json
import re
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from stop_race import durable, settle

CASES = []


def check(workflow, id, setup, action, expected):
    def register(fn):
        CASES.append((workflow + "." + id, setup, action, expected, fn))
        return fn

    return register


def posts(page):
    seen = []
    page.on("request", lambda r: seen.append(r) if
            r.method == "POST" and r.url.endswith("/commands") else None)
    return seen


def start(page, title):
    page.locator("#objective").fill(title)
    page.locator("form.composer button.primary").click()
    expect(page.locator("main .status").first).to_have_text("planning")


def new_mission(page):
    page.locator("nav [data-action=new]").click()
    expect(page.locator("#objective")).to_be_visible()


A = 'First local Mission α'
B = 'Second local Mission β'

@contextmanager
def hold(p, trigger):
    c = p.context.new_cdp_session(p)
    ready = []
    c.on('Fetch.requestPaused', lambda ev: ready.append((ev['requestId'], ev.get('responseStatusCode'))))
    c.send('Fetch.enable', {'patterns': [{'urlPattern': p.url.rstrip('/') + '/api/v1/commands', 'requestStage': 'Response'}]})
    try:
        trigger.click()
        settle(p, lambda: len(ready) == 1)
        key, code = ready[0]
        assert code == 200
        yield (c, key)
    finally:
        c.send('Fetch.disable')
        c.detach()

def mark(p, label):
    return p.locator('nav .row').filter(has_text=label)

def initial(p):
    start(p, A)
    new_mission(p)
    p.locator('#objective').fill(B)
    return posts(p)

def after_creation(p, seen):
    expect(p.locator('#busy')).to_be_empty()
    expect(mark(p, B)).to_be_visible()
    assert len(seen) == 1
    assert len(durable(p)['missions']) == 2

@check('missions', 'focus.late-receipt-retains-older-row-focus-until-explicit-selection', 'Second Start committed server-side, its reply paused at HTTP 200', 'Open first saved Mission using pointer and receive second actual reply', 'First remains selected/focused. Second added exactly once and opens only after explicit row selection.')
def row_intent(p):
    seen = initial(p)
    with hold(p, p.locator('form.composer button.primary')) as (cdp, id):
        mark(p, A).click()
        expect(p.locator('#feed')).to_be_focused()
        cdp.send('Fetch.continueResponse', {'requestId': id})
        after_creation(p, seen)
        expect(p.locator('main .objective')).to_have_text(A)
        expect(p.locator('#feed')).to_be_focused()
        expect(mark(p, A)).to_have_attribute('aria-current', 'true')
        expect(mark(p, B)).to_have_attribute('aria-current', 'false')
        mark(p, B).click()
        expect(p.locator('main .objective')).to_have_text(B)
        expect(mark(p, B)).to_have_attribute('aria-current', 'true')
        assert len(seen) == 1
    return 'Older reply updated rail and history, not the user-selected A; explicit B works'

@check('missions', 'focus.late-receipt-respects-quick-palette-navigation', 'Actual Start for B paused while older saved Mission A can be located', 'Use Ctrl+K, find A and Enter before unpausing B', 'The palette-selected A remains current; exact accepted B is available afterwards')
def palette_intent(p):
    seen = initial(p)
    with hold(p, p.locator('form.composer button.primary')) as (cdp, id):
        p.keyboard.press('Control+k')
        p.locator('#search').fill(A)
        p.keyboard.press('Enter')
        expect(p.locator('main .objective')).to_have_text(A)
        cdp.send('Fetch.continueResponse', {'requestId': id})
        after_creation(p, seen)
        expect(mark(p, A)).to_have_attribute('aria-current', 'true')
        expect(p.locator('#feed')).to_be_focused()
    return 'Keyboard selection superseded response focus by same behavior as pointer'

@check('missions', 'focus.late-receipt-keeps-new-direct-chat-draft-and-range', 'A Mission Start belongs to earlier composer; direct Chat is not yet sent', 'Open direct Chat, type and select backward while server reply paused', 'Direct composer value, focused input and backward range survive while Mission B appears once in rail')
def direct_intent(p):
    seen = initial(p)
    with hold(p, p.locator('form.composer button.primary')) as (cdp, id):
        p.keyboard.press('Alt+c')
        d = p.locator('#message')
        expect(d).to_be_focused()
        message = 'Direct chat draft β\nNot a Mission.'
        d.fill(message)
        d.evaluate("el=>el.setSelectionRange(2,13,'backward')")
        cdp.send('Fetch.continueResponse', {'requestId': id})
        after_creation(p, seen)
        expect(d).to_have_value(message)
        expect(d).to_be_focused()
        assert d.evaluate('el=>[el.selectionStart,el.selectionEnd,el.selectionDirection]') == [2, 13, 'backward']
    return 'Direct authoring remains selected with exact caret and text'

@check('missions', 'focus.repeat-new-is-explicit-newer-intent', 'Another Start already accepted but earlier submitting view deliberately abandoned', 'While B receipt held, select New Mission again and enter C', 'C stays in Mission composer, never submitted automatically; B appears in rail')
def new_intent(p):
    seen = initial(p)
    with hold(p, p.locator('form.composer button.primary')) as (cdp, id):
        p.keyboard.press('Alt+n')
        d = p.locator('#objective')
        d.fill('Current unsent C 🧪')
        d.focus()
        d.evaluate("e=>e.setSelectionRange(3,11,'backward')")
        cdp.send('Fetch.continueResponse', {'requestId': id})
        after_creation(p, seen)
        expect(d).to_have_value('Current unsent C 🧪')
        expect(d).to_be_focused()
        assert d.evaluate('el=>[el.selectionStart,el.selectionEnd,el.selectionDirection]') == [3, 11, 'backward']
    return 'A late reply did not change the deliberately reopened New Mission'

@check('missions', 'focus.same-unchanged-view-still-opens-accepted-mission', 'Real local Mission Start with current composer and no later navigation', 'Deliver exact held HTTP 200 on initiating view', 'New accepted Mission opens exactly as before; confirmed draft consumed once, not suppressed')
def unchanged(p):
    seen = initial(p)
    with hold(p, p.locator('form.composer button.primary')) as (cdp, id):
        cdp.send('Fetch.continueResponse', {'requestId': id})
        after_creation(p, seen)
        expect(p.locator('main .objective')).to_have_text(B)
        expect(mark(p, B)).to_have_attribute('aria-current', 'true')
        new_mission(p)
        expect(p.locator('#objective')).to_have_value('')
    return 'Same initiating view keeps normal acknowledged navigation and consumption'

@check('missions', 'focus.details-toggle-is-not-new-conversation-intent', 'Second accepted Start held in currently submitting Mission view', 'Open docked Supervisor Details without selecting another conversation and release actual response', 'New accepted Mission normally opens; a mere inspector interaction must not suppress navigation')
def panel_not_nav(p):
    seen = initial(p)
    with hold(p, p.locator('form.composer button.primary')) as (cdp, id):
        p.locator('header [data-action=supervisor]').click()
        expect(p.locator('#inspector')).to_be_visible()
        cdp.send('Fetch.continueResponse', {'requestId': id})
        after_creation(p, seen)
        expect(p.locator('main .objective')).to_have_text(B)
        expect(mark(p, B)).to_have_attribute('aria-current', 'true')
    return 'Docked view action did not impersonate conversation navigation'

@check('missions', 'focus.accepted-older-start-never-reveals-after-real-denial', 'A Start was admitted under one session but its real response held', 'Revoke the tested tab cookie and trigger actual denied Chat GET by opening New chat, then give old response', 'Pairing page stays clear of prior Mission, no replay and separate already-authorized observer sees precisely one successful B')
def authority_revoked(p):
    seen = initial(p)
    observer = p.context.browser.new_context(storage_state=p.context.storage_state())
    try:
        peer = observer.new_page()
        peer.goto(p.url, wait_until='domcontentloaded')
        with hold(p, p.locator('form.composer button.primary')) as (cdp, id):
            p.context.clear_cookies()
            with p.expect_response(lambda r: r.url.endswith('/api/v1/chat')) as response:
                p.keyboard.press('Alt+c')
            assert response.value.status == 401
            expect(p.locator('#token')).to_be_visible()
            cdp.send('Fetch.continueResponse', {'requestId': id})
            p.wait_for_timeout(300)
            expect(p.locator('#workspace')).to_have_count(0)
            expect(p.locator('body')).not_to_contain_text(B)
            assert len(seen) == 1
            assert len(durable(peer)['missions']) == 2
        return 'An earlier permitted receipt did not resurrect observed revoked authority'
    finally:
        observer.close()

@check('missions', 'focus.cross-project-navigation-retires-old-document-before-ack', 'Two actual disposable project instances; initial Start acknowledged by backend but response paused on old tab', 'Navigate same tab to different local origin, pair properly for second instance, and arrange old response delivery if still live', 'Real second project exposes only its own scopes; original operation persisted once in first independent observer, no data crossed')
def authority_cross_origin(p):
    first = p.url.rstrip('/')
    seen = initial(p)
    original = p.context.browser.new_context(storage_state=p.context.storage_state())
    try:
        peer = original.new_page()
        peer.goto(first, wait_until='domcontentloaded')
        root = p._test_fixture_root / 'different-scope'
        root.mkdir()
        with service(p._test_args, root) as (new_origin, new_code):
            with hold(p, p.locator('form.composer button.primary')) as (cdp, id):
                p.goto(new_origin, wait_until='domcontentloaded')
                connect(p, new_origin, new_code)
                try:
                    cdp.send('Fetch.continueResponse', {'requestId': id})
                except Exception as exc:
                    assert 'Invalid InterceptionId' in str(exc) or 'Invalid requestId' in str(exc) or 'Target closed' in str(exc), type(exc)
                expect(p.locator('#objective')).to_have_value('')
                expect(p.locator('nav .row')).to_have_count(0)
                expect(p.locator('body')).not_to_contain_text(B)
                assert len(seen) == 1 and len(durable(peer)['missions']) == 2
        return 'Document origin changed, old scope could not bind current UI'
    finally:
        original.close()

def main():
    args = options()
    assert re.fullmatch("[0-9a-f]{40}", args.revision)
    rows = []
    with tempfile.TemporaryDirectory(prefix="late-start-browser-") as home, sync_playwright() as pw:
        browser = pw.chromium.launch(
            executable_path=args.chromium, headless=True, chromium_sandbox=True,
            args=["--disable-background-networking"], env=isolated(Path(home)),
        )
        version = browser.version
        try:
            for ident, setup, action, expected, fn in CASES:
                facts = dict(id=ident, setup=setup, action=action, expected=expected)
                with tempfile.TemporaryDirectory(prefix="late-start-project-") as folder:
                    with service(args, Path(folder)) as (origin, code):
                        cx = browser.new_context(viewport={"width": 1440, "height": 900})
                        try:
                            p = cx.new_page()
                            p._test_args = args
                            p._test_fixture_root = Path(folder)
                            errors = []
                            p.on("pageerror", lambda err: errors.append(err.name))
                            connect(p, origin, code)
                            observed = fn(p)
                            assert not errors, errors
                            rows.append(dict(**facts, observed=observed, verdict="PASS"))
                        except Exception:
                            rows.append(dict(**facts, verdict="FAIL"))
                            raise
                        finally:
                            cx.close()
        finally:
            browser.close()
            args.out.joinpath("cases.json").write_text(json.dumps(dict(
                candidate=args.revision, profile=args.profile, browser=version,
                server=digest(args.server), driver=digest(Path(__file__)),
                wasm=digest(args.dist / "dreaming_web_bg.wasm"),
                scope="Linux Chromium + real Rust local planning. No native WebView or provider launch.",
                cases=rows, complete=len(rows) == len(CASES) and all(r["verdict"] == "PASS" for r in rows),
            ), indent=2) + "\n", encoding="utf-8")
    print("Real browser Start ownership:", len(rows), "PASS")


if __name__ == "__main__":
    main()
