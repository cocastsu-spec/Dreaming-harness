"""Browser regression for a session-local, unsent Mission objective.

Runs real Chromium and a temporary real Rust host. No model, tool fixture,
external workspace, saved credentials or native/WebView2 claim. A fresh
project and a new browser context isolate each behavioral case.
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


def check(workflow, name, setup, action, expected):
    def register(run):
        CASES.append((workflow + "." + name, setup, action, expected, run))
        return run

    return register


def new_mission(page):
    page.locator("nav [data-action=new]").click()
    expect(page.locator("#objective")).to_be_visible()


def posts(page):
    observed = []
    page.on(
        "request",
        lambda request: observed.append(request.method)
        if request.method == "POST" and request.url.endswith("/commands")
        else None,
    )
    return observed


def prepare(page):
    page.locator("#objective").fill("Safety review β")
    page.locator("form.composer button.primary").click()
    expect(page.locator("main .status").first).to_have_text("planning")
    page.locator("main [data-action=stop]").click()
    expect(page.locator("main .status").first).to_have_text("stopped")
    new_mission(page)
    return page.locator("#objective")

def roundtrip(p):
    expect(p.locator('nav .row')).to_have_count(1)
    p.locator('nav .row').first.click()
    expect(p.locator('main .status').first).to_have_text('stopped')
    expect(p.locator('#objective')).to_have_count(0)
    new_mission(p)
    return p.locator('#objective')

@check('missions', 'draft.remount-keyboard-selection', 'Stopped real local plan and filled unsent objective', 'Select range backward, inspect old plan, return', 'Exact whitespace and selection restored; no replay; focus current objective')
def remount(p):
    obj = prepare(p)
    seen = posts(p)
    val = '  Inspect draft β\nKeep this private 🧪  '
    obj.fill(val)
    obj.evaluate("e=>e.setSelectionRange(2,15,'backward')")
    got = roundtrip(p)
    expect(got).to_have_value(val)
    expect(got).to_be_focused()
    assert got.evaluate('e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]') == [2, 15, 'backward']
    assert not seen
    return 'Text and backward range exact; no write'

@check('missions', 'draft.explicit-clear-retained', 'Unsaved objective remounted from an old Mission', 'Clear the field, inspect old Mission and return', 'No hidden copy can resurrect discarded text')
def explicit_clear(p):
    val = 'Discard me for real'
    obj = prepare(p)
    obj.fill(val)
    obj = roundtrip(p)
    expect(obj).to_have_value(val)
    seen = posts(p)
    obj.press('Control+a')
    obj.press('Backspace')
    expect(roundtrip(p)).to_have_value('')
    assert not seen
    return 'Cleared draft stayed clear after remount'

@check('missions', 'draft.remount-overlay-fallback', 'Inspector open at compact viewport with unsaved objective initially hidden by overlay', 'Close overlay from keyboard, switch via Ctrl+K, return with Alt+N', 'Draft remains editable and exact despite full draw and focus routing')
def narrow(p):
    obj = prepare(p)
    obj.fill('Compact path β')
    p.set_viewport_size({'width': 420, 'height': 760})
    p.locator('header [data-action=supervisor]').click()
    expect(p.locator('#mission-workspace')).to_have_attribute('inert', '')
    p.keyboard.press('Escape')
    obj.focus()
    p.keyboard.press('Control+k')
    p.locator('#search').fill('Safety review')
    p.keyboard.press('ArrowDown')
    p.keyboard.press('Enter')
    expect(p.locator('main .status').first).to_have_text('stopped')
    p.keyboard.press('Alt+n')
    expect(p.locator('#objective')).to_have_value('Compact path β')
    return 'Compact palette + overlay full draw preserves exact objective'

@check('missions', 'draft.direct-chat-roundtrip', 'New unsent Mission objective before any direct chat', 'Switch via Alt+C to direct composer then Alt+N', 'Mission draft reappears; new direct draft was independent')
def chat_roundtrip(p):
    obj = prepare(p)
    obj.fill('Next local mission only')
    seen = posts(p)
    p.keyboard.press('Alt+c')
    expect(p.locator('#message')).to_have_value('')
    p.locator('#message').fill('A separate direct chat 🧪')
    p.keyboard.press('Alt+n')
    expect(p.locator('#objective')).to_have_value('Next local mission only')
    p.keyboard.press('Alt+c')
    expect(p.locator('#message')).to_have_value('A separate direct chat 🧪')
    assert not seen
    return 'Both disconnected composers kept own data and no submission'

@check('missions', 'draft.confirmed-start-consumes-exact-draft', 'Fresh objective remounted from another Mission', 'Submit it, observe new planning record, then open New Mission', 'Exactly one submitted effect and no resurrected draft')
def confirmed(p):
    obj = prepare(p)
    obj.fill('Acknowledge my exact next objective')
    obj = roundtrip(p)
    expect(obj).to_have_value('Acknowledge my exact next objective')
    seen = posts(p)
    p.locator('form.composer button.primary').click()
    expect(p.locator('main .status').first).to_have_text('planning')
    expect(p.locator('main .objective')).to_have_text('Acknowledge my exact next objective')
    new_mission(p)
    expect(p.locator('#objective')).to_have_value('')
    assert len(seen) == 1
    return 'Matched acknowledgement consumed this value only'

@contextmanager
def hold_start(p):
    endpoint = p.url.rstrip('/') + '/api/v1/commands'
    held = []
    c = p.context.new_cdp_session(p)
    c.on('Fetch.requestPaused', lambda ev: held.append((ev['requestId'], ev.get('responseStatusCode'))))
    c.send('Fetch.enable', {'patterns': [{'urlPattern': endpoint, 'requestStage': 'Response'}]})
    try:
        p.locator('form.composer button.primary').click()
        settle(p, lambda: len(held) == 1)
        rid, status = held[0]
        assert status == 200
        yield (c, rid)
    finally:
        c.send('Fetch.disable')
        c.detach()

@check('missions', 'draft.confirmed-start-keeps-later-edit', 'Start request committed, reply withheld by Chromium CDP', 'Replace editor text before releasing the actual HTTP 200', 'Acknowledged objective is separate and unsent later edit stays')
def later_edit(p):
    obj = prepare(p)
    obj.fill('Committed first objectively')
    seen = posts(p)
    with hold_start(p) as (cdp, rid):
        obj.fill('Only second draft 🧪\n  Keep trailing whitespace ')
        cdp.send('Fetch.continueResponse', {'requestId': rid})
        expect(p.locator('main .status').first).to_have_text('planning')
    new_mission(p)
    expect(p.locator('#objective')).to_have_value('Only second draft 🧪\n  Keep trailing whitespace ')
    assert len(seen) == 1
    return 'New draft survived older successful receipt'

@check('missions', 'draft.lost-start-response-never-consumes', 'Actual local plan accepted behind held delivery', 'Drop the browser reply; do not resend', 'Visible uncertainty; original objective still editable; exactly one Start')
def lost_reply(p):
    obj = prepare(p)
    obj.fill('Only an unconfirmed draft')
    seen = posts(p)
    with hold_start(p) as (cdp, rid):
        cdp.send('Fetch.failRequest', {'requestId': rid, 'errorReason': 'Aborted'})
        expect(p.locator('main [role=alert],#notices [role=alert]').first).to_contain_text('No confirmation')
        expect(obj).to_have_value('Only an unconfirmed draft')
    assert len(seen) == 1 and len(durable(p)['missions']) == 2
    return 'No inferred receipt or duplicate Start after lost delivery'

@check('missions', 'draft.unpaired-projection-cleared', 'Suspend objective behind an earlier Mission, same loopback paired browser', 'Clear session cookie and refresh', 'Workspace and suspended composer hidden; prompt not rendered on connect screen')
def revoked(p):
    obj = prepare(p)
    obj.fill('UNSENT_PRIVATE_β')
    p.locator('nav .row').first.click()
    p.context.clear_cookies()
    p.locator('header [data-action=refresh]').click()
    expect(p.locator('#token')).to_be_visible()
    expect(p.locator('#workspace')).to_have_count(0)
    expect(p.locator('body')).not_to_contain_text('UNSENT_PRIVATE_β')
    return 'Expired projection omits private objective'

@check('missions', 'draft.suspended-not-sent-on-refresh', 'Local draft is hidden while old stopped Mission visible', 'Refresh workspace readback and then open New Mission', 'Read committed old Mission first; hidden draft restored only upon returning; no automatic Start')
def refresh_suspended(p):
    obj = prepare(p)
    obj.fill('Do not save during readback')
    p.locator('nav .row').first.click()
    seen = posts(p)
    p.locator('header [data-action=refresh]').click()
    expect(p.locator('#busy')).to_be_empty()
    expect(p.locator('main .status').first).to_have_text('stopped')
    expect(obj).to_have_count(0)
    new_mission(p)
    expect(obj).to_have_value('Do not save during readback')
    assert not seen
    return 'Readback did not promote or clear a suspended draft'

def main():
    args = options()
    assert re.fullmatch("[0-9a-f]{40}", args.revision)
    results = []
    with tempfile.TemporaryDirectory(prefix="mission-draft-browser-") as folder, sync_playwright() as pw:
        launch_home = Path(folder)
        browser = pw.chromium.launch(
            executable_path=args.chromium,
            headless=True,
            chromium_sandbox=True,
            env=isolated(launch_home),
            args=["--disable-background-networking"],
        )
        version = browser.version
        try:
            for case_id, setup, action, expected, run in CASES:
                with tempfile.TemporaryDirectory(prefix="mission-draft-case-") as project_home:
                    with service(args, Path(project_home)) as (origin, code):
                        context = browser.new_context(viewport={"width": 1440, "height": 900})
                        page = context.new_page()
                        errors = []
                        page.on("pageerror", lambda error: errors.append(error.name))
                        try:
                            connect(page, origin, code)
                            observed = run(page)
                            assert not errors, errors
                            results.append(dict(id=case_id, setup=setup, action=action,
                                                expected=expected, observed=observed, verdict="PASS"))
                        except Exception:
                            # The console keeps the assertion failure. The bounded report
                            # must not expose arbitrary request, project or DOM content.
                            results.append(dict(id=case_id, setup=setup, action=action,
                                                expected=expected, verdict="FAIL"))
                            raise
                        finally:
                            context.close()
        finally:
            browser.close()
            assets = {name: digest(args.dist / name) for name in (
                "index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm"
            )}
            args.out.joinpath("cases.json").write_text(json.dumps(dict(
                candidate=args.revision, profile=args.profile, browser=version,
                server=digest(args.server), driver=digest(Path(__file__)), assets=assets,
                mode="Chromium + Rust/WASM, local planning only, no provider or native WebView",
                cases=results,
                complete=len(results) == len(CASES) and all(x["verdict"] == "PASS" for x in results),
            ), indent=2) + "\n", encoding="utf-8")
    print("Real browser draft custody:", len(results), "PASS")


if __name__ == "__main__":
    main()
