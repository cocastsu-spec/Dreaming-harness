"""Real release/diagnostic GUI check. No mock HTTP, provider credentials or live home."""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import platform
import queue
import re
import shutil
import subprocess
import tempfile
import threading
from urllib.parse import urlparse

from playwright.sync_api import sync_playwright, expect


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def isolated(home):
    env = {k: os.environ[k] for k in ("PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT") if k in os.environ}
    env.update(HOME=str(home), USERPROFILE=str(home), APPDATA=str(home / "appdata"),
               LOCALAPPDATA=str(home / "local"), TEMP=str(home), TMP=str(home), TMPDIR=str(home),
               XDG_CACHE_HOME=str(home / "cache"), XDG_CONFIG_HOME=str(home / "config"),
               LANG="C.UTF-8", TZ="UTC")
    return env


@contextlib.contextmanager
def service(args, root, *, process_fixture=None, terminal=None, cockpit=None, peer=None,
            catalog_case=None):
    data, project = root / "data", root / "Dreaming demo β"
    project.mkdir(exist_ok=True)
    assets = root / "assets"
    if not assets.exists():
        shutil.copytree(args.dist, assets)
    env = isolated(root)
    if process_fixture:
        env.update(DREAMING_CODEX_BIN=str(process_fixture), DREAMING_CLAUDE_BIN=str(process_fixture))
        if Path(process_fixture).stem.replace("-", "_").startswith("process_loopback_"):
            # Only the isolated browser fixture uses empty per-turn markers.
            # They never enter the project or the application's store.
            history = root / "codex-loopback-history"
            history.mkdir(exist_ok=True)
            env.update(CODEX_HOME=str(history))
        elif Path(process_fixture).stem.replace("-", "_").startswith("supervisor_loopback_"):
            # This fixture records its own completed turns for later resume.
            history = root / "supervisor-loopback-history"
            history.mkdir(exist_ok=True)
            env.update(CODEX_HOME=str(history))
    if catalog_case is not None:
        assert process_fixture is not None and process_fixture.stem.replace("-", "_").startswith("catalog_loopback_")
        assert catalog_case in ("ok", "empty", "signed-out", "wrong-id")
        home = root / "isolated-fixture" / catalog_case
        home.mkdir(parents=True)
        env.update(CODEX_HOME=str(home))
    if terminal:
        env.update(DREAMING_TERMINAL_BIN=str(terminal))
    if cockpit:
        env.update(DREAMING_COCKPIT_GRANT=json.dumps(cockpit), DREAMING_COCKPIT_KEY_TEST="synthetic-grant-marker")
    if peer:
        env.update(DREAMING_PEER_BIN=str(peer), DREAMING_PEER_ID="trusted-test-harness",
                   DREAMING_PEER_SESSION="peer%3A1", DREAMING_PEER_PROVIDER="claude")
    if not (project / ".git").is_dir():
        subprocess.run(["git", "init", "-q", str(project)], check=True, env=env)
    proc = subprocess.Popen([str(args.server), str(data), str(project), str(assets)],
                            env=env, cwd=root, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                            encoding="utf-8")
    try:
        lines = queue.Queue()
        threading.Thread(target=lambda: lines.put(proc.stdout.readline()), daemon=True).start()
        try:
            startup = json.loads(lines.get(timeout=10))
        except (ValueError, queue.Empty):
            raise RuntimeError(f"No service startup record, exit code {proc.poll()}") from None
        url = startup["url"]
        parsed = urlparse(url)
        if (parsed.scheme, parsed.hostname) != ("http", "127.0.0.1") or not parsed.port:
            raise RuntimeError("Expected an explicit local service origin")
        if parsed.username or parsed.password or parsed.query or parsed.fragment or parsed.path not in ("", "/"):
            raise RuntimeError("Unexpected service origin")
        yield url, startup["token"]
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(5)
        proc.stdout.close()


def connect(page, origin, code):
    page.goto(origin, wait_until="domcontentloaded")
    page.locator("#token").wait_for(timeout=8000)
    # No test traces, request bodies, screenshots or unredacted errors while pairing.
    try:
        page.locator("#token").fill(code)
        page.get_by_role("button", name="Connect", exact=True).click()
        page.locator("nav").wait_for(timeout=8000)
    except Exception:
        raise AssertionError("Pairing did not result in a visible workspace") from None


def stale_readback(tab):
    # Another tab changed the workspace. Let the actual Rust revision check
    # respond, then verify no new Start request until a fresh readback arrives.
    draft = "Keep this draft β"
    tab.locator("#objective").fill(draft)
    tab.locator("#objective").evaluate("(el) => {window.draft = el; el.setSelectionRange(2,5)}")
    sent = []

    def is_command(event):
        return urlparse(event.url).path == "/api/v1/commands"

    tab.on("request", lambda request: sent.append(True) if is_command(request) else None)
    with tab.expect_response(is_command) as reply:
        tab.keyboard.press("Control+Enter")
    assert reply.value.status == 409
    expect(tab.locator(".composer button.primary")).to_be_disabled()
    expect(tab.locator("#start-info")).to_contain_text("Refresh the workspace")
    expect(tab.locator("#objective")).to_have_value(draft)
    tab.locator("#objective").focus()
    tab.keyboard.press("Control+Enter")
    expect(tab.locator("main [role=alert]")).to_contain_text("Refresh the workspace")
    expect(tab.locator("#notices [role=alert]")).to_contain_text("The workspace changed.")
    assert tab.locator("#objective").evaluate("(el) => el === window.draft && el.selectionStart === 2 && el.selectionEnd === 5")
    tab.locator('header [data-action="refresh"]').click()
    expect(tab.locator(".composer button.primary")).to_be_enabled()
    expect(tab.locator("#objective")).to_have_value(draft)
    expect(tab.locator("nav .row")).to_have_count(0)
    assert len(sent) == 1
    tab.close()


def check_lead(page, profile, version):
    draft = page.locator("#objective")
    saved = draft.input_value()
    draft.evaluate("(e) => e.setSelectionRange(1,7,'backward')")
    diagnostics = page.locator("#lead-check")
    check = diagnostics.get_by_role("button", name="Check Lead setup")
    expect(check).to_be_enabled()
    expect(diagnostics.locator(".check-log")).to_have_count(0)
    with page.expect_request(lambda r: urlparse(r.url).path == "/api/v1/commands") as request:
        check.click()
    command = request.value.post_data_json
    assert command["action"] == "profile.preflight"
    assert command["payload"] == {"profileId":profile,"profileVersion":version}
    assert set(command) == {"action","projectId","expectedRevision","requestId","payload"}
    log = diagnostics.locator(".check-log")
    expect(log.locator("summary")).to_contain_text(f"Blocked · v{version}")
    expect(check).to_be_focused()
    log.locator("summary").click()
    expect(log).to_contain_text("No trusted operator binding")
    expect(log).to_contain_text("Scope: operator_unbound")
    expect(log).to_contain_text(re.compile("Transport: not_(detected|approved)"))
    expect(log).to_contain_text("Effective grants: Unknown")
    expect(log).to_contain_text("Skills resolved: Unknown")
    expect(log).to_contain_text("No mission, permission grant or model delivery")
    expect(log.locator("p").first).to_have_text(f"Last check · workspace revision {command['expectedRevision']+1}")
    expect(log).to_contain_text(profile)
    expect(log).to_contain_text("requested%3A-model")
    expect(page.locator("#lead")).to_have_value(profile)
    expect(page.locator(".composer button.primary")).to_be_disabled()
    expect(page.locator("nav .row")).to_have_count(0)
    expect(draft).to_have_value(saved)
    assert draft.evaluate("(e) => e.selectionStart===1 && e.selectionEnd===7 && e.selectionDirection==='backward'")
    return log.locator("p").first.text_content()


def existing_native_request(page):
    """Set up a legacy *request* in this isolated test database, never a grant.

    There is no catalog in the stock server. The browser must preserve saved
    identifiers, but a user cannot type these values into a new profile.
    Use the authenticated, version-checked API and return only the status.
    """
    status = page.evaluate("""async () => {
        const post = (route, body) => fetch('/api/v1/' + route, {
            method: 'POST', headers: {'Content-Type':'application/json'},
            credentials:'same-origin', mode:'same-origin', redirect:'error', body:JSON.stringify(body)
        });
        const {projectId, revision, profiles} = await (await fetch('/api/v1/workspace')).json();
        const row = profiles.find(p => p.id === 'qa-copy');
        if (row?.version !== 1) throw Error('Unexpected test profile version');
        const detail = await post('profile-detail', {projectId, id:row.id,
            profileVersion:row.version, expectedRevision:revision});
        if (!detail.ok) return detail.status;
        const profile = await detail.json();
        Object.assign(profile, {runtime:'codex', model:'requested%3A-model',
                                provider_instance:'qa-unbound'});
        const reply = await post('commands', {projectId, action:'profile.edit',
            expectedRevision:revision, requestId:crypto.randomUUID(),
            payload:{id:row.id, profileVersion:row.version, name:row.name, profile}});
        return reply.status;
    }""")
    assert status == 200
    assert refresh_readback(page) == 200


def preflight(page, args, failures):
    observer = page.context.new_page()
    observer.on("pageerror", lambda exc: failures.append(exc.name))
    observer.goto(page.url, wait_until="domcontentloaded")
    expect(observer.locator("#updates")).to_have_attribute("data-channel","connected")
    observer.locator("#lead").select_option("qa-copy")
    peer_check = observer.get_by_role("button",name="Check Lead setup")
    expect(peer_check).to_be_enabled()
    initial = check_lead(page, "qa-copy", 3)
    expect(peer_check).to_be_disabled()
    expect(observer.locator("#lead-check .check-log")).to_have_count(0)
    observer.locator("#updates button").click()
    expect(observer.locator("#lead-check .check-log p").first).to_have_text(initial)
    expect(peer_check).to_be_enabled()
    observer.close()
    # A duplicate gets no diagnostic until explicitly checked itself.
    copy = page.locator("aside article").filter(has_text="QA Copy")
    copy.get_by_text("Duplicate", exact=True).click()
    modal = page.locator("#profile-editor")
    modal.locator("#new-id").fill("qa-native")
    modal.locator("#profile-name").fill("Native launch diagnostic")
    modal.locator('button[type="submit"]').click()
    native = page.locator("aside article").filter(has_text="Native launch diagnostic")
    expect(native).to_contain_text("v1")
    expect(native.locator(".check-log")).to_have_count(0)
    page.locator("#lead").select_option("qa-native")
    checked = check_lead(page, "qa-native", 1)
    assert checked != initial
    page.screenshot(path=args.out / "lead-check.png")
    page.locator('aside [data-action="inspect"]').click()
    page.set_viewport_size({"width":390,"height":844})
    unobscured(page.get_by_role("button", name="Check Lead setup"))
    assert page.locator("#lead-check").evaluate("(el) => el.scrollWidth <= el.clientWidth")
    page.screenshot(path=args.out / "lead-check-narrow.png")
    page.set_viewport_size({"width":1440,"height":900})
    page.locator("#lead").select_option("qa-copy")
    page.locator('nav [data-action="profiles"]').click()
    expect(copy.locator(".check-log p").first).to_have_text(initial)
    return checked


def profiles(page, args, failures):
    checked = None
    panel = page.locator("aside")
    modal = page.locator("#profile-editor")
    primary = modal.locator('button[type="submit"]')
    panel.get_by_role("button", name="+ New profile").click()
    for key in ("model", "reasoning", "worktree"):
        expect(modal.locator("select#" + key)).to_be_visible()
    expect(modal.locator('input[type=radio][name=runtime][value=planning]')).to_be_checked()
    expect(modal.locator("#model")).to_have_value("unavailable")
    expect(modal.locator("#reasoning")).to_have_value("")
    expect(modal.locator("#worktree")).to_have_value("none")
    modal.locator("#new-id").fill("qa-engineer")
    modal.locator("#profile-name").fill("QA Engineer β")
    modal.locator("[data-field=profile-role]").select_option("engineer")
    modal.locator("#profile-prompt").fill("\nPlan only.\nReview <safe>.")
    modal.locator("[data-field=profile-mode]").select_option("ask")
    modal.locator('[data-action="add-grant"]').click()
    expect(modal.locator('[data-field="grant-type"]')).to_be_focused()
    modal.locator('[data-field="resource"]').fill("project-brief")
    modal.locator('[data-action="add-skill"]').click()
    expect(modal.locator('[data-field="id"]')).to_be_focused()
    modal.locator('[data-field="id"]').fill("review")
    modal.locator('[data-field="version"]').fill("1.0")
    digest_field = modal.locator('[data-field="digest"]')
    digest_field.fill("sha256:" + "1" * 63)
    primary.click()
    expect(digest_field).to_be_focused()
    assert digest_field.evaluate("(el) => el.validity.patternMismatch")
    digest_field.fill("1" * 64)
    assert digest_field.evaluate("(el) => el.validity.valid")
    digest_field.fill("sha256:" + "1" * 64)
    modal.locator('[data-field="required"]').check()
    primary.click()
    row = panel.locator("article").filter(has_text="QA Engineer β")
    expect(row).to_contain_text("v1")
    expect(page.locator("#lead")).not_to_contain_text("QA Engineer")
    row.get_by_text("Edit", exact=True).click()
    expect(modal.locator("#profile-prompt")).to_have_value("\nPlan only.\nReview <safe>.")
    expect(modal.locator("[data-field=resource]")).to_have_value("project-brief")
    expect(modal.locator("[data-field=required]")).to_be_checked()
    modal.locator("#profile-prompt").fill("\nUpdated instructions β\nLine two <safe>.")
    modal.get_by_text("Remove permission", exact=True).click()
    expect(modal.locator('[data-action="add-grant"]')).to_be_focused()
    primary.click()
    expect(row).to_contain_text("v2")
    row.get_by_text("Duplicate", exact=True).click()
    modal.locator("#new-id").fill("qa-copy")
    modal.locator("#profile-name").fill("QA Copy")
    primary.click()
    copy = panel.locator("article").filter(has_text="QA Copy")
    expect(copy).to_contain_text("v1")
    if args.eligibility:
        existing_native_request(page)
        expect(copy).to_contain_text("v2")
    # Role-only edits must retain prompt bytes and recompute the active Lead.
    copy.get_by_text("Edit", exact=True).click()
    modal.locator("[data-field=profile-role]").select_option("lead")
    if args.eligibility:
        expect(modal.locator('input[type=radio][name=runtime][value=codex]')).to_be_checked()
        expect(modal.locator("#model")).to_have_value("requested%3A-model")
        expect(modal.locator("#provider_instance")).to_have_value("qa-unbound")
    primary.click()
    expect(copy).to_contain_text("v3" if args.eligibility else "v2")
    page.locator("#lead").select_option("qa-copy")
    if args.eligibility:
        expect(page.locator("#start-info")).to_contain_text("No native runtime is connected")
        expect(page.locator("#start-info")).to_contain_text("Permissions: 0 · Skills: 1")
        expect(page.locator(".composer button.primary")).to_be_disabled()
        # Count only command requests. Never inspect request bodies, cookies or pairing.
        sent = []
        def count_command(request):
            if urlparse(request.url).path == "/api/v1/commands":
                sent.append(True)
        page.on("request", count_command)
        page.locator("#objective").focus()
        page.keyboard.press("Control+Enter")
        expect(page.locator("main [role=alert]")).to_contain_text("No native runtime is connected")
        expect(page.locator("#lead")).to_have_value("qa-copy")
        expect(page.locator("nav .row")).to_have_count(0)
        # A rejected shortcut announces only the current eligibility. It cannot
        # leave a duplicate warning behind after switching to an eligible Lead.
        page.screenshot(path=args.out / "start-blocked.png")
        page.locator("#lead").select_option("local-planning")
        expect(page.locator(".composer button.primary")).to_be_enabled()
        expect(page.locator("main [role=alert]")).to_have_count(0)
        page.keyboard.press("Alt+n")
        expect(page.locator("#objective")).to_be_focused()
        expect(page.locator("main [role=alert]")).to_have_count(0)
        page.locator("#lead").select_option("qa-copy")
        expect(page.locator(".composer button.primary")).to_be_disabled()
        expect(page.locator("main [role=alert]")).to_have_count(0)
        page.remove_listener("request", count_command)
        assert not sent
        if args.preflight:
            checked = preflight(page, args, failures)
    copy.get_by_text("Edit", exact=True).click()
    expect(modal.locator("#profile-prompt")).to_have_value("\nUpdated instructions β\nLine two <safe>.")
    modal.locator("[data-field=profile-role]").select_option("engineer")
    primary.click()
    expect(copy).to_contain_text("v4" if args.eligibility else "v3")
    # The provider and model may wrap, but the bounded role must stay legible.
    viewport = page.viewport_size
    page.set_viewport_size({"width": 320, "height": 568})
    assert copy.locator(".profile-identity").evaluate("""el => {
        const range = document.createRange();
        range.selectNodeContents(el.firstElementChild);
        return new Set(Array.from(range.getClientRects(), r => r.top)).size === 1 &&
               el.scrollWidth <= el.clientWidth;
    }"""), "Split role badge or clipped model"
    page.set_viewport_size(viewport)
    if args.preflight:
        expect(copy.locator(".check-log")).to_have_count(0)
        expect(page.locator("#lead-check")).to_have_count(0)
    expect(page.locator("#lead")).to_have_value("local-planning")
    copy.get_by_text("Archive", exact=True).click()
    primary.click()
    expect(copy).to_have_count(0)
    row.get_by_text("Edit", exact=True).click()
    expect(modal.locator("#profile-prompt")).to_have_value("\nUpdated instructions β\nLine two <safe>.")
    expect(modal.locator("[data-field=resource]")).to_have_count(0)
    page.keyboard.press("Escape")
    expect(modal).to_have_count(0)
    expect(row.get_by_text("Edit", exact=True)).to_be_focused()
    if args.eligibility:
        planning = panel.locator("article").filter(has_text="Local planning (no native execution)")
        planning.get_by_text("Duplicate", exact=True).click()
        modal.locator("#new-id").fill("qa-plan")
        modal.locator("#profile-name").fill("QA Local Plan")
        primary.click()
        expect(panel.locator("article").filter(has_text="QA Local Plan")).to_contain_text("v1")
        expect(page.locator("#lead")).to_have_value("local-planning")
    return checked


def archived_pin(page, args, failures):
    panel = page.locator("aside")
    pin = page.locator("main .lead-pin")
    expect(pin.locator("summary")).to_contain_text("qa-plan · v1")
    pin.locator("summary").click()
    expect(pin).to_contain_text("Effective · Local planning only.")
    digest = pin.locator("code").text_content()
    assert digest.startswith("sha256:") and len(digest) == 71
    page.locator('nav [data-action="profiles"]').click()
    row = panel.locator("article").filter(has_text="QA Local Plan")
    row.get_by_text("Archive", exact=True).click()
    if args.events:
        observer = page.context.new_page()
        observer.on("pageerror", lambda exc: failures.append(exc.name))
        attempts = []
        observer.on("request", lambda req: attempts.append(req.method)
                    if urlparse(req.url).path == "/api/v1/events" else None)
        # Fail only the first handshake in the browser. Do not synthesize a
        # response or invoke Refresh: native EventSource must retry itself.
        observer.route("**/api/v1/events", lambda route: route.abort("internetdisconnected"), times=1)
        observer.goto(page.url, wait_until="domcontentloaded")
        expect(observer.locator("nav .row")).to_have_count(1)
        observer.keyboard.press("Alt+n")
        expect(observer.locator("#lead")).to_contain_text("QA Local Plan")
        observer.locator("#objective").fill("Draft while disconnected")
        expect(observer.locator("#updates")).to_have_attribute("data-channel","connecting")
    page.locator('#profile-editor button[type="submit"]').click()
    expect(row).to_have_count(0)
    if args.events:
        assert attempts == ["GET"], "Archive must commit while the stream is disconnected"
        channel = observer.locator("#updates")
        expect(channel).to_have_attribute("data-channel","connected",timeout=9000)
        expect(channel).to_have_attribute("data-pending", re.compile("[0-9]+"))
        expect(observer.locator("#lead")).to_contain_text("QA Local Plan")
        expect(observer.locator("#objective")).to_be_focused()
        expect(observer.locator(".composer button.primary")).to_be_disabled()
        assert attempts == ["GET","GET"]
        channel.get_by_role("button").click()
        expect(observer.locator("#lead")).not_to_contain_text("QA Local Plan")
        expect(observer.locator("#objective")).to_have_value("Draft while disconnected")
        expect(observer.locator(".composer button.primary")).to_be_enabled()
        observer.close()
    page.locator('aside [data-action="inspect"]').click()
    pin.locator("summary").click()
    expect(pin).to_contain_text("No longer selectable.")
    expect(pin.locator("code")).to_have_text(digest)
    page.screenshot(path=args.out / "pinned-archive.png")
    return digest


def unobscured(target):
    assert target.evaluate("""(el) => {
      const b = el.getBoundingClientRect();
      const hit = document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2);
      return hit !== null && el.contains(hit);
    }"""), "Target center covered by an overlay"


def current_conversation(page, state):
    pane = page.locator("#inspector article")
    expect(pane).to_have_count(1)
    expect(pane).to_contain_text(state)
    expect(page.locator("#question")).to_have_count(0)
    expect(page.locator("#inspector")).to_contain_text("No live observation")
    key = pane.locator(".title strong").text_content()
    assert key and key != "Unknown"
    return key


def attach_mission(page, args, objective, profile):
    page.locator("#scope-mission").click()
    expect(page.locator("#scope-mission")).to_be_focused()
    expect(page.locator(".scope-title")).to_have_text(objective)
    page.locator("#adviser").select_option(profile)
    page.get_by_role("button", name="Attach Supervisor").click()
    attached = current_conversation(page, "Enabled")
    expect(page.locator("aside article")).to_contain_text(profile)
    page.get_by_role("button", name="Turn off").click()
    assert current_conversation(page, "Disabled") == attached
    page.get_by_role("button", name="Turn on").click()
    assert current_conversation(page, "Enabled") == attached
    if profile == "local-supervisor":
        expect(page.locator("main .status").first).to_have_text("planning")
        page.screenshot(path=args.out / "mission-advisor.png")
    return attached


def switch_mission(page, objective, primary):
    page.locator("nav .row").filter(has_text=objective).click()
    expect(page.locator("main .objective")).to_have_text(objective)
    page.locator('header [data-action="supervisor"]').click()
    expect(page.locator("#scope-primary")).to_have_attribute("aria-pressed", "true")
    assert current_conversation(page, "Enabled") == primary
    expect(page.locator("main .status").first).to_have_text("stopped")


def second_advisor(page, args, objective, second, primary, first):
    page.set_viewport_size({"width": 1440, "height": 900})
    switch_mission(page, objective, primary)
    page.locator("#scope-mission").click()
    assert current_conversation(page, "Enabled") == first
    # Give only the second attachment a disposable local profile.
    page.locator('aside [data-action="profiles"]').click()
    page.locator("aside article").filter(has_text="Local advisory (no native execution)").get_by_text("Duplicate", exact=True).click()
    modal = page.locator("#profile-editor")
    modal.locator("#new-id").fill("qa-advisor")
    modal.locator("#profile-name").fill("Backup adviser")
    modal.locator('button[type="submit"]').click()
    row = page.locator("aside article").filter(has_text="Backup adviser")
    expect(row).to_contain_text("v1")
    switch_mission(page, second, primary)
    other = attach_mission(page, args, second, "qa-advisor")
    assert len({primary, first, other}) == 3
    if args.observe_mission:
        page.get_by_role("button", name="Allow status updates").click()
        expect(page.locator(".mission-watch .observation")).to_have_count(1)
    expect(page.locator("main .status").first).to_have_text("stopped")
    page.locator('aside [data-action="profiles"]').click()
    row.get_by_text("Archive", exact=True).click()
    modal.locator('button[type="submit"]').click()
    expect(row).to_have_count(0)
    page.locator('aside [data-action="supervisor"]').click()
    assert current_conversation(page, "Disabled") == other
    expect(page.get_by_role("button", name="Turn on")).to_be_disabled()
    expect(page.locator("aside article")).to_contain_text("no longer available")
    page.set_viewport_size({"width": 390, "height": 844})
    for target in ("#scope-mission", "#scope-primary"):
        unobscured(page.locator(target))
    assert page.locator(".detail").evaluate("(e) => e.scrollWidth <= e.clientWidth")
    page.screenshot(path=args.out / "mission-revoked-narrow.png")
    page.locator("#scope-primary").click()
    assert current_conversation(page, "Enabled") == primary
    return other


def keyboard(page, args, objective):
    # Add a second real persisted mission. Never mutate a test snapshot in JS.
    page.locator('header [data-action="supervisor"]').click()
    page.keyboard.press("Alt+n")
    # At wide widths the inspector stays docked beside the composer.
    expect(page.locator("#inspector")).to_be_visible()
    unobscured(page.locator("#objective"))
    second = "Compare interfaces · thứ hai"
    page.locator("#objective").fill(second)
    page.keyboard.press("Control+Enter")
    expect(page.locator("main .objective")).to_have_text(second)
    page.locator('button[data-action="stop"]').click()
    expect(page.locator("main .status").first).to_have_text("stopped")
    page.keyboard.press("Control+k")
    search = page.locator("#search")
    result = page.locator('#matches [aria-selected="true"]')
    expect(search).to_be_focused()
    options = page.get_by_role("option")
    expect(options).to_have_count(2)
    expect(result).to_have_text(options.nth(0).text_content())
    page.keyboard.press("ArrowUp")
    expect(result).to_have_text(options.nth(1).text_content())
    expect(search).to_be_focused()
    page.keyboard.press("ArrowDown")
    expect(result).to_have_text(options.nth(0).text_content())
    search.fill("no such objective")
    expect(result).to_have_count(0)
    expect(page.locator("#no-matches")).to_be_visible()
    page.keyboard.press("Enter")
    expect(search).to_be_focused()
    search.fill(" DỰ ÁN ")
    expect(result).to_have_text(objective)
    page.keyboard.press("ArrowUp")
    expect(result).to_have_text(objective)
    page.set_viewport_size({"width": 390, "height": 844})
    assert page.locator("#mission-search").evaluate("(e) => e.scrollWidth <= e.clientWidth")
    page.screenshot(path=args.out / "search-narrow.png")
    page.keyboard.press("Enter")
    expect(page.locator("#mission-search")).to_have_count(0)
    expect(page.locator("main .objective")).to_have_text(objective)
    expect(page.locator("#feed")).to_be_focused()
    expect(page.locator("#inspector")).to_have_count(0)
    unobscured(page.locator("main .objective"))
    page.screenshot(path=args.out / "selected-narrow.png")
    page.locator('header [data-action="supervisor"]').click()
    expect(page.locator("#inspector")).to_be_visible()
    page.keyboard.press("Control+k")
    page.keyboard.press("Escape")
    unobscured(page.locator(":focus"))
    page.keyboard.press("Alt+n")
    expect(page.locator("#objective")).to_be_focused()
    expect(page.locator("#inspector")).to_have_count(0)
    unobscured(page.locator("#objective"))
    return second


def watch_changes(context, origin, failures):
    tab = context.new_page()
    tab.on("pageerror", lambda exc: failures.append(exc.name))
    streams, reads, commands = [], [], []

    def count(req):
        path = urlparse(req.url)
        if path.path == "/api/v1/events":
            assert req.url == origin.rstrip("/") + "/api/v1/events"
            streams.append(req.method)
        if path.path == "/api/v1/workspace":
            reads.append(req.method)
        if path.path == "/api/v1/commands":
            commands.append(req.method)

    tab.on("request", count)
    tab.goto(origin, wait_until="domcontentloaded")
    expect(tab.locator("#updates")).to_have_attribute("data-channel", "connected")
    expect(tab.locator(".composer button.primary")).to_be_enabled()
    tab.locator("#objective").fill("Keep this separate draft β")
    tab.locator("#objective").evaluate("(e) => {window.draft = e; e.setSelectionRange(1,7,'backward')}")
    assert streams == reads == ["GET"]
    return tab, streams, reads, commands


def live_change(args, state, objective):
    tab, streams, reads, commands = state
    status = tab.locator("#updates")
    expect(status).to_have_attribute("data-pending", re.compile("[0-9]+"))
    expect(status).to_contain_text("Workspace changed")
    pending = int(status.get_attribute("data-pending"))
    draft = tab.locator("#objective")
    expect(draft).to_be_focused()
    expect(draft).to_have_value("Keep this separate draft β")
    expect(tab.locator(".composer button.primary")).to_be_disabled()
    tab.keyboard.press("Control+Enter")
    expect(tab.locator("main [role=alert]")).to_contain_text("Refresh the workspace")
    expect(tab.locator("#notices [role=alert]")).to_have_count(0)
    expect(tab.locator("#start-info")).to_contain_text("Refresh the workspace")
    assert draft.evaluate("""(e) => e===window.draft && e===document.activeElement &&
        e.selectionStart===1 && e.selectionEnd===7 && e.selectionDirection==='backward'""")
    expect(tab.locator("nav .row")).to_have_count(0)
    assert streams == reads == ["GET"] and not commands
    tab.set_viewport_size({"width":390, "height":844})
    unobscured(status.get_by_role("button"))
    assert tab.locator(".composer").evaluate("(form) => form.scrollWidth <= form.clientWidth")
    assert tab.locator(".composer button.primary").evaluate("(btn) => btn.getBoundingClientRect().right < innerWidth")
    tab.screenshot(path=args.out / "update-narrow.png")
    status.get_by_role("button").click()
    expect(tab.locator(".composer button.primary")).to_be_enabled()
    expect(draft).to_have_value("Keep this separate draft β")
    assert draft.evaluate("(e) => e.selectionStart===1 && e.selectionEnd===7 && e.selectionDirection==='backward'")
    expect(status).to_be_empty()
    tab.set_viewport_size({"width":1440,"height":900})
    tab.locator("nav .row").filter(has_text=objective).click()
    expect(tab.locator("main .status").first).to_have_text("planning")
    assert reads == ["GET","GET"] and not commands
    return pending


def refresh_readback(page):
    """Wait for the product's completed GET mark, not a spinner disappearing."""
    previous = page.evaluate_handle("performance.getEntriesByName('dreaming:readback-dom').at(-1)")
    try:
        with page.expect_response(lambda r: urlparse(r.url).path == "/api/v1/workspace") as reply:
            page.get_by_role("button", name="Refresh workspace", exact=True).click()
        page.wait_for_function("""previous => {
            const latest = performance.getEntriesByName('dreaming:readback-dom').at(-1);
            return !!latest && latest !== previous;
        }""", arg=previous)
    finally:
        previous.dispose()
    assert page.evaluate("performance.getEntriesByName('dreaming:readback-dom').length") == 1
    assert reply.value.request.method == "GET"
    return reply.value.status


def unchanged_refresh(page):
    pin = page.locator("main .lead-pin")
    pin.locator("summary").click()
    expect(pin.locator("code")).to_be_visible()
    page.evaluate("""() => {
        window.openReceipt = document.querySelector("main .lead-pin");
        window.openDetails = document.querySelector("#inspector");
        window.refreshControl = document.querySelector("header [data-action=refresh]");
    }""")
    assert refresh_readback(page) == 200
    expect(page.locator("#busy")).to_be_empty()
    expect(pin.locator("code")).to_be_visible()
    assert page.evaluate("""() => window.openReceipt === document.querySelector("main .lead-pin") &&
        window.openDetails === document.querySelector("#inspector") && !!window.openDetails &&
        window.refreshControl === document.querySelector("header [data-action=refresh]") &&
        window.refreshControl === document.activeElement""")
    page.evaluate("() => { delete window.openReceipt; delete window.openDetails; delete window.refreshControl; }")
    pin.locator("summary").click()
    expect(pin.locator("code")).not_to_be_visible()


def watch_mission(page):
    watch = page.locator(".mission-watch")
    grant = watch.get_by_role("button", name="Allow status updates")
    revoke = watch.get_by_role("button", name="Revoke status access")
    rows = watch.locator("details.observation")
    expect(rows).to_have_count(0)
    grant.click()
    expect(rows).to_have_count(1)
    expect(rows.first.locator("summary")).to_contain_text("planning")
    page.get_by_role("button", name="Turn off").click()
    expect(watch).to_contain_text("Paused")
    revoke.click()
    expect(rows).to_have_count(0)
    expect(grant).to_be_disabled()
    page.get_by_role("button", name="Turn on").click()
    grant.click()
    expect(rows).to_have_count(1)
    page.get_by_role("button", name="Turn off").click()
    expect(watch).to_contain_text("Paused")
    page.locator("#scope-primary").click()
    expect(watch).to_have_count(0)
    page.locator("#scope-mission").click()
    expect(watch).to_contain_text("Paused")


def resume_status(page, args):
    page.locator('header [data-action="supervisor"]').click()
    page.locator("#scope-mission").click()
    watch = page.locator(".mission-watch")
    rows = watch.locator("details.observation")
    expect(watch).to_contain_text("Paused")
    expect(rows).to_have_count(1)
    expect(rows.first.locator("summary")).to_contain_text("planning")
    page.get_by_role("button", name="Turn on").click()
    expect(rows).to_have_count(2)
    expect(rows.last.locator("summary")).to_contain_text("stopped")
    assert int(rows.last.get_attribute("data-revision")) > int(rows.first.get_attribute("data-revision"))
    rows.last.locator("summary").click()
    expect(rows.last).to_contain_text("Source · slp.local")
    expect(rows.last).to_contain_text("Observed ·")
    source = rows.last.locator("code").first.inner_text()
    assert source.startswith("slp/") and source.endswith("/stopped")
    page.set_viewport_size({"width":390,"height":844})
    rows.last.scroll_into_view_if_needed()
    assert page.locator(".detail").evaluate("(e) => e.scrollWidth <= e.clientWidth")
    page.screenshot(path=args.out / "mission-status-narrow.png")
    page.set_viewport_size({"width":1440,"height":900})
    page.locator('aside [data-action="inspect"]').click()
    return source


def check_revoked_status(page, args, objective, primary, failures):
    """A real cross-tab revoke must remove the previous projection, not just hide it."""
    watch = page.locator(".mission-watch")
    rows = watch.locator("details.observation")
    expect(rows).to_have_count(2)
    rows.first.locator("summary").click()
    expect(rows.first.locator("code").first).to_be_visible()
    sources = [rows.nth(i).locator("code").first.text_content() for i in (0, 1)]
    assert sources[0].endswith("/planning") and sources[1].endswith("/stopped")
    expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
    peer = page.context.new_page()
    peer.on("pageerror", lambda exc: failures.append(exc.name))
    peer.goto(page.url, wait_until="domcontentloaded")
    expect(peer.locator("nav .row")).to_have_count(2)
    switch_mission(peer, objective, primary)
    peer.locator("#scope-mission").click()
    expect(peer.locator(".mission-watch .observation")).to_have_count(2)
    requests = []
    page.on("request", lambda req: requests.append(req.method) if urlparse(req.url).path
            in ("/api/v1/commands", "/api/v1/workspace") else None)

    def masked():
        expect(rows).to_have_count(0)
        expect(watch).to_contain_text("Refresh to confirm status access.")
        markup = page.locator("#inspector").inner_html()
        assert "Recording local" not in markup and all(source not in markup for source in sources)
        expect(watch.locator('[data-id="allow"]')).to_have_count(0)

    page.keyboard.press("Control+k")
    search = page.locator("#search")
    search.fill("separate search β")
    search.evaluate("(el) => { window.originalSearch = el; }")
    peer.get_by_role("button", name="Revoke status access").click()
    expect(peer.locator(".mission-watch .observation")).to_have_count(0)
    expect(page.locator("#updates")).to_have_attribute("data-pending", re.compile("[0-9]+"))
    masked()
    expect(search).to_have_value("separate search β")
    expect(search).to_be_focused()
    assert search.evaluate("(el) => el === window.originalSearch")
    page.evaluate("delete window.originalSearch")
    page.keyboard.press("Escape")
    page.locator("#scope-primary").click()
    expect(watch).to_have_count(0)
    page.locator("#scope-mission").click()
    masked()
    assert not requests, "A revision hint must not trigger commands or a readback"
    watch.scroll_into_view_if_needed()
    page.screenshot(path=args.out / "mission-status-pending.png")
    with page.expect_response(lambda r: urlparse(r.url).path == "/api/v1/commands") as reply:
        watch.get_by_role("button", name="Revoke status access").click()
    assert reply.value.status == 409
    expect(page.locator("#notices [role=alert]")).to_contain_text("Refresh before trying again")
    masked()
    assert requests == ["POST"]
    assert refresh_readback(page) == 200
    expect(rows).to_have_count(0)
    allow = watch.get_by_role("button", name="Allow status updates")
    expect(allow).to_be_enabled()
    assert all(source not in watch.inner_html() for source in sources)
    allow.click()
    expect(rows).to_have_count(1)
    expect(rows.first.locator("code").first).to_have_text(sources[1])
    assert sources[0] not in watch.inner_html() and requests == ["POST", "GET", "POST"]
    peer.close()


def stop_from_peer(page, state, previous):
    tab, streams, reads, commands = state
    status = tab.locator("#updates")
    expect(status).to_have_attribute("data-pending", re.compile("[0-9]+"))
    # The attachment changed only the workspace. Stale Stop still targets the exact Mission.
    tab.wait_for_function("prior => Number(document.querySelector('#updates').dataset.pending) > prior", arg=previous)
    assert streams == ["GET"] and reads == ["GET","GET"] and not commands
    stop = tab.locator('button[data-action="stop"]')
    expect(stop).to_be_enabled()
    stop.click()
    expect(tab.locator("main .status").first).to_have_text("stopped")
    expect(page.locator("#updates")).to_have_attribute("data-pending", re.compile("[0-9]+"))
    expect(page.locator("main .status").first).to_have_text("planning")
    page.locator('#updates button').click()
    expect(page.locator("main .status").first).to_have_text("stopped")
    assert commands == ["POST"]
    tab.close()


def check_sidebar(page):
    # Both modes keep the live composer and its selection. A narrow overlay
    # does not silently undo a desktop preference or stay open over a draft.
    rail = page.locator("#toggle-rail")
    mobile = page.locator("#toggle-nav")
    project = page.locator("#project-nav")
    draft = page.locator("#objective")
    draft.fill("Keep this draft · β")
    draft.evaluate("el => { window.railDraft = el; el.setSelectionRange(2,5) }")
    rail.click()
    expect(rail).to_have_attribute("aria-expanded", "false")
    expect(project).not_to_be_visible()
    page.set_viewport_size({"width": 390, "height": 844})
    mobile.click()
    expect(project).to_be_visible()
    expect(mobile).to_have_attribute("aria-expanded", "true")
    close = page.locator("#close-nav")
    expect(close).to_be_focused()
    page.keyboard.press("Shift+Tab")
    expect(page.locator("#nav-cockpit")).to_be_focused()
    page.keyboard.press("Tab")
    expect(close).to_be_focused()
    # Clicking on the scrim above the inspector button only dismisses the drawer.
    page.mouse.click(370, 25)
    expect(project).not_to_be_visible()
    expect(page.locator("aside")).to_have_count(0)
    expect(mobile).to_be_focused()
    mobile.click()
    page.keyboard.press("Escape")
    expect(mobile).to_be_focused()
    expect(mobile).to_have_attribute("aria-expanded", "false")
    mobile.click()
    page.locator("#close-nav").click()
    expect(project).not_to_be_visible()
    expect(mobile).to_be_focused()
    mobile.click()
    page.set_viewport_size({"width": 1440, "height": 900})
    expect(rail).to_be_focused()
    expect(page.locator("main[inert]")).to_have_count(0)
    expect(project).not_to_be_visible()
    rail.click()
    expect(project).to_be_visible()
    expect(rail).to_have_attribute("aria-expanded", "true")
    # Docked Details must shield the retained draft as soon as it becomes
    # an overlay, even when the previous keyboard focus was in that draft.
    page.locator("header [data-action=supervisor]").click()
    tab = page.locator("aside [data-action=supervisor]")
    draft.focus()
    expect(draft).to_be_focused()
    page.set_viewport_size({"width": 980, "height": 700})
    expect(page.locator("main[inert], nav[inert]")).to_have_count(2)
    expect(tab).to_be_focused()
    page.keyboard.press("Control+k")
    expect(page.locator("#search")).to_be_focused()
    page.keyboard.press("Escape")
    expect(tab).to_be_focused()
    page.set_viewport_size({"width": 981, "height": 700})
    expect(page.locator("main[inert], nav[inert]")).to_have_count(0)
    expect(tab).to_be_visible()
    draft.focus()
    expect(draft).to_be_focused()
    page.keyboard.press("Escape")
    expect(page.locator("#toggle-inspector")).to_be_focused()
    page.set_viewport_size({"width": 1440, "height": 900})
    expect(draft).to_have_value("Keep this draft · β")
    assert draft.evaluate("el => el === window.railDraft && el.selectionStart === 2 && el.selectionEnd === 5")
    draft.fill("")
    page.evaluate("delete window.railDraft")


def check(args, browser, root):
    context = browser.new_context(viewport={"width": 1440, "height": 900},
                                  color_scheme="dark", reduced_motion="reduce")
    page = context.new_page()
    failures, steps = [], []
    page.on("pageerror", lambda exc: failures.append(exc.name))
    objective = "Use the project brief to plan a change · Dự án β <safe>"
    with service(args, root) as (origin, code):
        connect(page, origin, code)
        expect(page.locator("#objective")).to_be_editable()
        expect(page.locator("header")).to_contain_text("Dreaming demo β")
        assert not page.evaluate("document.cookie"), "Session must be HttpOnly"
        steps.append("pair → authenticated empty workspace")
        for theme in ("dark", "light"):
            page.emulate_media(color_scheme=theme)
            page.screenshot(path=args.out / f"workspace-{theme}.png")
        if args.incremental:
            check_sidebar(page)
            steps.append("desktop collapse and mobile dismiss preserve the live draft, selection and return focus")
        page.locator("#objective").fill(objective)
        if args.keyboard:
            page.locator("#objective").evaluate("(el) => {window.searchOrigin = el; el.setSelectionRange(2,5)}")
        page.keyboard.press("Control+k")
        expect(page.locator("#search")).to_be_focused()
        page.keyboard.press("Escape")
        expect(page.locator("#objective")).to_have_value(objective)
        if args.keyboard:
            expect(page.locator("#objective")).to_be_focused()
            assert page.locator("#objective").evaluate("(el) => el === window.searchOrigin && el.selectionStart === 2 && el.selectionEnd === 5")
        if args.incremental:
            page.locator("#objective").evaluate("(el) => {window.originalComposer = el; el.setSelectionRange(2,5)}")
        page.locator('nav [data-action="profiles"]').click()
        expect(page.locator("aside article")).not_to_have_count(0)
        if args.profiles:
            if args.eligibility:
                peer_tab = context.new_page()
                # Hold only this tab's event request so the original HTTP
                # conflict path is exercised even on a server with live hints.
                peer_tab.route("**/api/v1/events", lambda route: route.abort("blockedbyclient"))
                peer_tab.goto(origin, wait_until="domcontentloaded")
                expect(peer_tab.locator(".composer button.primary")).to_be_enabled()
            diagnostic = profiles(page, args, failures)
            if args.preflight:
                steps.append("saved native Lead check only: exact version, operator unbound, no mission; stale peer blocked, duplicate starts unchecked, edited version clears result")
            if args.eligibility:
                stale_readback(peer_tab)
                steps.append("two-tab HTTP 409 blocks Start and keyboard resubmit until refreshed; draft retained")
            # A server mutation correctly replaced the old workspace. Test only
            # the local transitions that follow this new authoritative snapshot.
            if args.incremental:
                page.locator("#objective").evaluate("(el) => {window.originalComposer = el; el.setSelectionRange(2,5)}")
            steps.append("real profile create/read/edit/duplicate/archive; scoped permissions and pinned skill fields")
        page.locator('aside [data-action="router"]').click()
        expect(page.locator("aside h2")).to_have_text("Cockpit")
        page.locator('aside [data-action="supervisor"]').click()
        expect(page.locator("aside h2")).to_have_text("Supervisor")
        if args.incremental:
            expect(page.locator('aside [data-action="supervisor"]')).to_be_focused()
            page.keyboard.press("Escape")
            expect(page.locator("aside")).to_have_count(0)
            expect(page.locator("#toggle-inspector")).to_be_focused()
            assert page.locator("#objective").evaluate("(el) => el === window.originalComposer && el.selectionStart === 2 && el.selectionEnd === 5")
            page.locator('header [data-action="supervisor"]').click()
            steps.append("panel-only transitions preserve composer identity and selection; Escape returns focus")
        if args.advisor:
            expect(page.locator("#adviser")).to_have_value("local-supervisor")
            expect(page.locator("#lead")).to_have_value("local-planning")
            page.get_by_role("button", name="Attach Supervisor").click()
            pane = page.locator("aside article")
            expect(pane).to_contain_text("Enabled")
            expect(page.locator("#question")).to_have_count(0)
            expect(page.locator("nav .row")).to_have_count(0)
            page.get_by_role("button", name="Turn off").click()
            expect(pane).to_contain_text("Disabled")
            page.get_by_role("button", name="Turn on").click()
            expect(pane).to_contain_text("Enabled")
            page.screenshot(path=args.out / "advisory.png")
            if args.profiles:
                for width,height in ((390,844),(1440,900)):
                    page.set_viewport_size({"width":width,"height":height})
                    toggle=page.get_by_role("button", name="Turn off")
                    assert toggle.evaluate("(el) => el.offsetHeight <= 40 && el.scrollWidth <= el.clientWidth")
                    if width==390:
                        page.screenshot(path=args.out / "advisory-narrow.png")
            if args.mission_advisor:
                expect(page.locator("#scope-mission")).to_be_disabled()
                primary_chat = current_conversation(page, "Enabled")
            steps.append("primary chat: attach → disable → re-enable; no mission or fabricated messages")
        page.locator('aside [data-action="inspect"]').click()
        expect(page.locator("#objective")).to_have_value(objective)
        steps.append("keyboard search, profiles, router and Supervisor preserve draft")
        if args.eligibility:
            page.locator("#lead").select_option("qa-plan")
            expect(page.locator(".composer button.primary")).to_be_enabled()
            expect(page.locator("#start-info")).to_contain_text("Local planning only")
            steps.append("unbound native Lead blocks Start and keyboard submission; explicit planning Lead enabled")
        if args.events:
            watcher = watch_changes(context, origin, failures)
        page.locator("#objective").focus()
        page.keyboard.press("Control+Enter")
        expect(page.locator("main .objective")).to_have_text(objective)
        expect(page.locator("main .status").first).to_have_text("planning")
        page.screenshot(path=args.out / "planning.png")
        if args.events:
            first_revision = live_change(args, watcher, objective)
            steps.append("live revision hint blocks stale Start, preserves focused draft and reverse range; explicit refresh discovers first Mission")
        if args.mission_advisor:
            page.locator('header [data-action="supervisor"]').click()
            assert current_conversation(page, "Enabled") == primary_chat
            if args.events:
                unchanged_refresh(page)
                steps.append("unchanged authenticated Refresh retains expanded Lead pin, inspector and keyboard focus")
            first_chat = attach_mission(page, args, objective, "local-supervisor")
            assert first_chat != primary_chat
            if args.observe_mission:
                watch_mission(page)
                steps.append("explicit status access, pause, revoke while paused and regrant; primary stays independent")
            page.locator('aside [data-action="inspect"]').click()
            steps.append("primary and planning Mission use distinct local Supervisor conversations; toggling does not stop the Mission")
        page.keyboard.press("Alt+n")
        expect(page.locator("#objective")).to_be_focused()
        page.keyboard.press("Control+k")
        page.locator("#search").fill("dự án")
        page.locator("#matches button").click()
        expect(page.locator("main .objective")).to_have_text(objective)
        if args.events:
            stop_from_peer(page, watcher, first_revision)
            steps.append("other tab stops active Mission while workspace hint is pending; explicit readback confirms Stop in original tab")
        else:
            page.locator('button[data-action="stop"]').click()
        expect(page.locator("main .status").first).to_have_text("stopped")
        if args.observe_mission:
            stopped_source = resume_status(page, args)
            steps.append("paused through real Stop; resume records current local status once with source, revision and observation time")
        page.reload(wait_until="domcontentloaded")
        expect(page.locator("main .status").first).to_have_text("stopped")
        expect(page.locator('button[data-action="stop"]')).to_have_count(0)
        steps.append("start → planning; select through search; stop → stopped; reload")
        if args.eligibility:
            archived_digest = archived_pin(page, args, failures)
            if args.events:
                steps.append("browser rejects first SSE handshake; automatic reconnect receives a missed archival; explicit readback preserves unfinished objective")
        page.set_viewport_size({"width": 390, "height": 844})
        page.locator("header .mobile").click()
        expect(page.locator("nav")).to_be_visible()
        page.locator("nav .row").click()
        expect(page.locator("nav")).not_to_be_visible()
        assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth")
        page.screenshot(path=args.out / "narrow-stopped.png")
        steps.append("narrow layout, project list, no viewport overflow")
    context.close()
    # New process, new pairing, same data root. No browser cache can reconstruct the mission.
    page = browser.new_page(viewport={"width": 1440, "height": 900}, color_scheme="dark")
    page.on("pageerror", lambda exc: failures.append(exc.name))
    with service(args, root) as (origin, code):
        connect(page, origin, code)
        expect(page.locator("main .objective")).to_have_text(objective)
        expect(page.locator("main .status").first).to_have_text("stopped")
        steps.append("fresh browser session and service restart retain stopped mission")
        page.screenshot(path=args.out / "restart.png")
        if args.eligibility:
            pin = page.locator("main .lead-pin")
            expect(pin.locator("summary")).to_contain_text("qa-plan · v1")
            pin.locator("summary").click()
            expect(pin).to_contain_text("No longer selectable.")
            expect(pin.locator("code")).to_have_text(archived_digest)
            steps.append("exact planning Lead ID, version and manifest survive profile archival and service restart")
        if args.profiles:
            page.locator('nav [data-action="profiles"]').click()
            if args.preflight:
                row = page.locator("aside article").filter(has_text="Native launch diagnostic")
                log = row.locator(".check-log")
                expect(log.locator("summary")).to_contain_text("Blocked · v1")
                log.locator("summary").click()
                expect(log.locator("p").first).to_have_text(diagnostic)
                expect(log).to_contain_text("Scope: operator_unbound")
                expect(log).to_contain_text("qa-native")
                expect(page.locator("nav .row")).to_have_count(1)
                steps.append("fresh paired session restores the exact blocked check and revision without creating a native Mission")
            row = page.locator("aside article").filter(has_text="QA Engineer β")
            expect(row).to_contain_text("v2")
            row.get_by_text("Edit", exact=True).click()
            expect(page.locator("#profile-prompt")).to_have_value("\nUpdated instructions β\nLine two <safe>.")
            expect(page.locator("#skill-items [data-field=id]")).to_have_value("review")
            expect(page.locator("#skill-items [data-field=version]")).to_have_value("1.0")
            expect(page.locator("#skill-items [data-field=digest]")).to_have_value("sha256:" + "1" * 64)
            expect(page.locator("#skill-items [data-field=required]")).to_be_checked()
            expect(page.locator("#grant-items fieldset")).to_have_count(0)
            page.screenshot(path=args.out / "profile-editor.png")
            page.keyboard.press("Escape")
            steps.append("restart restores edited owner profile, exact skill and narrowed grants")
        if args.advisor:
            page.locator('header [data-action="supervisor"]').click()
            expect(page.locator("aside article")).to_contain_text("Enabled")
            expect(page.locator("#question")).to_have_count(0)
            steps.append("restart restored local advisory attachment without native chat")
        if args.keyboard:
            second = keyboard(page, args, objective)
            if args.mission_advisor:
                other_chat = second_advisor(page, args, objective, second, primary_chat, first_chat)
                steps.append("Stop preserved first advisory; attaching to second stopped Mission and archiving its profile disables only that attachment")
            steps.append("modal search preserves selection; two persisted missions, arrow wrap and filtered Enter at narrow width")
    page.context.close()
    if args.mission_advisor:
        page = browser.new_context(viewport={"width":1440,"height":900}, color_scheme="dark").new_page()
        page.on("pageerror", lambda exc: failures.append(exc.name))
        with service(args, root) as (origin, code):
            connect(page, origin, code)
            expect(page.locator("nav .row")).to_have_count(2)
            for mission, expected, state in ((second, other_chat, "Disabled"), (objective, first_chat, "Enabled")):
                switch_mission(page, mission, primary_chat)
                page.locator("#scope-mission").click()
                expect(page.locator(".scope-title")).to_have_text(mission)
                assert current_conversation(page, state) == expected
                if args.observe_mission:
                    samples = page.locator(".mission-watch .observation")
                    expect(samples).to_have_count(2 if state == "Enabled" else 0)
                    if state == "Enabled":
                        expect(samples.last.locator("code").first).to_have_text(stopped_source)
                        steps.append("restart preserves recording for one Mission, clears revoked profile status history on the other")
                if state == "Disabled":
                    expect(page.get_by_role("button", name="Turn on")).to_be_disabled()
            steps.append("fresh browser and second service restart preserve primary and both Mission IDs, distinct controls and profile revocation")
            if args.observe_mission:
                check_revoked_status(page, args, objective, primary_chat, failures)
                steps.append("peer revoke masks status and sources on hint, scope switch and 409; explicit refresh and regrant restore only current status")
            if args.events:
                # Remove only this throwaway browser's synthetic test session.
                page.context.clear_cookies()
                assert refresh_readback(page) in (401, 403)
                expect(page.locator("#token")).to_be_visible()
                expect(page.locator("#workspace, #inspector, .lead-pin, nav .row")).to_have_count(0)
                steps.append("denied Refresh clears prior Mission and Supervisor, requires fresh pairing")
        page.context.close()
    assert not failures, failures
    return steps


def options():
    parser = argparse.ArgumentParser()
    for key in ("server", "dist", "chromium", "out"):
        parser.add_argument("--" + key, type=lambda s: Path(s).resolve(), required=True)
    parser.add_argument("--preflight", action="store_true", help="Require scoped native Lead diagnostics, not execution")
    parser.add_argument("--observe-mission", action="store_true", help="Require explicit local Mission lifecycle opt-in")
    parser.add_argument("--events", action="store_true", help="Require live events and draft-safe two-tab readback")
    parser.add_argument("--mission-advisor", action="store_true", help="Require primary + two Mission Supervisor scopes")
    parser.add_argument("--eligibility", action="store_true", help="Require paired eligibility and Lead pins")
    parser.add_argument("--keyboard", action="store_true", help="Require keyboard palette and focus return")
    parser.add_argument("--profiles", action="store_true", help="Require authenticated profile editor")
    parser.add_argument("--incremental", action="store_true", help="Require inspector-only DOM updates")
    parser.add_argument("--advisor", action="store_true", help="Require a local Supervisor control surface")
    parser.add_argument("--revision", required=True)
    parser.add_argument("--profile", choices=["debug", "release"], required=True)
    args = parser.parse_args()
    if args.mission_advisor and not (args.profiles and args.advisor and args.keyboard):
        parser.error("--mission-advisor requires --profiles --advisor --keyboard")
    if args.observe_mission and not args.events:
        parser.error("--observe-mission requires --events")
    if args.preflight and not args.events:
        parser.error("--preflight requires --events")
    if args.events and not (args.eligibility and args.mission_advisor):
        parser.error("--events requires --eligibility --mission-advisor")
    if args.eligibility and not args.profiles:
        parser.error("--eligibility requires --profiles")
    args.out.mkdir(parents=True, exist_ok=False)
    return args


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-gui-") as folder, sync_playwright() as p:
        root = Path(folder)
        browser = p.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                    args=["--disable-background-networking"], env=isolated(root))
        try:
            steps = check(args, browser, root)
            record = {"requirements": ["D02", "D19", "D22"] + (["D03"] if args.eligibility else []) + (["D10"] if args.mission_advisor else []) + (["D11"] if args.observe_mission else []), "spec": "2026-12-13",
                      "candidate": args.revision, "profile": args.profile, "os": platform.platform(),
                      "browser": browser.version, "serverSha256": digest(args.server),
                      "wasmSha256": digest(args.dist / "dreaming_web_bg.wasm"),
                      "service": "Rust, isolated local planning; no provider execution",
                      "stepsPassed": steps, "scope": "listed cases only, not full acceptance",
                      "screenshots": {path.name: digest(path) for path in sorted(args.out.glob("*.png"))}}
            (args.out / "cases.json").write_text(json.dumps(record, indent=2), encoding="utf-8")
            print(json.dumps(record, indent=2))
        finally:
            browser.close()


if __name__ == "__main__":
    main()
