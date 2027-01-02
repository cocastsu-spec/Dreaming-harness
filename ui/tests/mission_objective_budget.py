"""Real paired Rust/WASM Release UI: raw UTF-8 Mission objective budget.

The stock HTTP host and local-planning Lead are the only execution context.
No process fixture, native provider, approval, tool grant, simulated response,
synthetic action dispatch, real project, Windows/IME or latency claim.
Pairing is off-record; only controlled committed Unicode text is recorded.
Requires separately reviewed externally pinned matching Release source/build
kit before launch. The profile flag and recorded executable/asset file hashes
are not independent evidence of the build provenance.
"""
from collections import Counter
import hashlib
import json
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tempfile
import time
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service

VIEWPORT = {"width": 1370, "height": 900}
WORKSPACE = ("GET", "/api/v1/workspace")
CHAT = ("GET", "/api/v1/chat")
EVENTS = ("GET", "/api/v1/events")
COMMAND = ("POST", "/api/v1/commands")
SETUP = {WORKSPACE, CHAT, EVENTS} | {("GET", path) for path in (
    "/", "/index.html", "/favicon.ico", "/brand.png", "/app.css", "/boot.js",
    "/dreaming_web.js", "/dreaming_web_bg.wasm",
)}
ASSETS = ("index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm")
LEAD = "local-planning"
LOCAL_NOTICE = "Local planning only. No provider, tool grants or prompt delivery."
WARNING = "Mission objectives must be at most 4096 UTF-8 bytes. Shorten the objective and try again."
MARK = "dreaming:readback-dom"
CARET = [2, 12, "backward"]
CASES = (
    "mission-objective-utf8-over-keyboard",
    "mission-objective-utf8-over-pointer",
    "mission-objective-utf8-exact-corrected-start",
)
BASE = "ế" * 1365
EXACT = BASE + "a"
OVER_KEY = BASE + "ab"
OVER_POINTER = BASE + "ac"


class OracleError(Exception):
    """Only fixed oracle labels, never prompt, cookie or request-body dumps."""


def require(condition, label):
    if not condition:
        raise OracleError(label)


def hash_bytes(raw):
    return hashlib.sha256(raw).hexdigest()


def file_sha256(path):
    result = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(block)
    return result.hexdigest()


def json_digest(value):
    return hash_bytes(json.dumps(value, ensure_ascii=False, sort_keys=True,
                                 separators=(",", ":")).encode("utf-8"))


class Ledger:
    """Observe all actual page HTTP traffic; never subtract a background rate."""
    def __init__(self, page, origin):
        self.page, self.origin = page, urlsplit(origin)
        self.entries, self.responses = [], []
        self.pending = Counter()
        self.failed = []
        page.on("request", self.started)
        page.on("response", self.responded)
        page.on("requestfinished", self.finished)
        page.on("requestfailed", self.failed_request)

    def entry(self, request):
        url = urlsplit(request.url)
        if (url.scheme, url.netloc) != (self.origin.scheme, self.origin.netloc):
            return request.method, "<outside-disposable-origin>"
        return request.method, url.path + ("?<query>" if url.query else "")

    def started(self, request):
        entry = self.entry(request)
        self.entries.append(entry)
        if entry != EVENTS:
            self.pending[entry] += 1

    def responded(self, response):
        self.responses.append((*self.entry(response.request), response.status))

    def finished(self, request):
        entry = self.entry(request)
        if entry != EVENTS:
            if self.pending[entry] <= 0:
                self.failed.append(("error", "unmatched-finite-request-finish"))
                return
            self.pending[entry] -= 1
            if not self.pending[entry]:
                del self.pending[entry]

    def failed_request(self, request):
        self.failed.append(self.entry(request))
        self.finished(request)

    def quiet(self):
        deadline = time.monotonic() + 8
        prior, since = len(self.entries), None
        while time.monotonic() < deadline:
            now = time.monotonic()
            require(not self.failed, "unexpected-request-failure")
            if self.pending or len(self.entries) != prior:
                prior, since = len(self.entries), None
            elif since is None:
                since = now
            elif now - since >= 0.5:
                return len(self.entries), len(self.responses)
            self.page.wait_for_timeout(25)
        raise OracleError("no-naturally-quiet-settled-window")

    def verify(self, begin, expected):
        # Includes the entire action and observation interval. Extra GETs,
        # reconnects or failed dispatches cannot qualify as a clean reject.
        self.page.wait_for_timeout(500)
        sent, replies = self.entries[begin[0]:], self.responses[begin[1]:]
        require(sent == expected and not self.pending and not self.failed,
                "unexpected-actual-page-traffic")
        require(Counter(replies) == Counter((*entry, 200) for entry in expected),
                "unexpected-actual-page-responses")
        return dict(requests=[list(entry) for entry in sent],
                    responses=[list(reply) for reply in replies], observedWindowMs=500)


def local_only(context, origin, blocked):
    expected = urlsplit(origin)

    def guard(route):
        url = urlsplit(route.request.url)
        if (url.scheme, url.netloc) != (expected.scheme, expected.netloc):
            blocked.append("outside-disposable-origin")
            route.abort()
        else:
            route.continue_()

    context.route("**/*", guard)


def read_json(page, origin, endpoint):
    # Deliberate independent same-cookie authenticated read, outside the
    # page-action ledger. No fixture seed API or mocked HTTP response.
    reply = page.context.request.get(origin.rstrip("/") + endpoint[1])
    try:
        require(reply.status == 200, "authenticated-readback-not-200")
        value = reply.json()
        require(isinstance(value, dict), "malformed-readback")
        return value
    finally:
        reply.dispose()


def workspace_projection(value):
    # Persisted owner-visible domain state, not timer-derived connection
    # diagnostics. Rejected local Start cannot advance its revision or rows.
    return {key: value[key] for key in ("projectId", "revision", "profiles", "missions")}


def chat_projection(value, project):
    require(value.get("projectId") == project and value.get("threads") == [],
            "unexpected-chat-or-provider-thread")
    return {key: value.get(key) for key in ("projectId", "threads", "supervisors", "inbox")}


def select_profile(workspace):
    profiles = [p for p in workspace["profiles"] if p.get("id") == LEAD]
    require(len(profiles) == 1, "default-planning-profile-not-unique")
    profile = profiles[0]
    eligibility = profile.get("eligibility") or {}
    require(profile.get("role") == "lead" and profile.get("version") == 1
            and profile.get("provider") == "local"
            and eligibility.get("runtime") == "planning"
            and eligibility.get("canStart") is True
            and eligibility.get("requestedGrants") == 0
            and eligibility.get("requestedSkills") == 0,
            "stock-planning-profile-not-admissible")
    return profile


def ready_objective(page):
    field = page.locator('form[data-action="start"] #objective')
    button = page.get_by_role("button", name="Start mission", exact=True)
    expect(field).to_have_count(1)
    expect(field).to_be_visible()
    expect(field).to_be_editable()
    expect(button).to_be_enabled()
    expect(button).to_be_visible()
    expect(page.locator("#lead")).to_have_value(LEAD)
    expect(page.locator("#start-info")).to_contain_text(LOCAL_NOTICE)
    expect(page.locator("#busy")).to_be_empty()
    expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
    require(page.locator("#updates").get_attribute("data-pending") is None, "stale-workspace-hint")
    expect(page.locator('nav .row[data-action="mission"]')).to_have_count(0)
    expect(page.locator("#chat-list .row")).to_have_count(0)
    return field, button


def fill_exact(field, value):
    field.fill(value)
    field.focus()
    require(field.input_value().encode("utf-8") == value.encode("utf-8"),
            "committed-objective-not-exact")
    result = field.evaluate("""(e, caret) => {
        e.setSelectionRange(...caret);
        return [e.selectionStart,e.selectionEnd,e.selectionDirection];
    }""", CARET)
    require(result == CARET, "backward-selection-precondition")


def trusted_action(page, button, how):
    page.evaluate("window.__missionBudgetEvents=[]")
    if how == "keyboard":
        page.keyboard.press("Control+Enter")
    elif how == "pointer":
        button.click()
    else:
        raise OracleError("unknown-action")
    require(page.evaluate("window.__missionBudgetEvents.slice()") == [how],
            "exactly-one-trusted-start-interaction")


def latest_mark(page):
    return page.evaluate("name=>performance.getEntriesByName(name).at(-1)?.startTime ?? null", MARK)


def observe_warning(page, prior):
    # Typing may leave an earlier local Start warning visible in this
    # implementation. Do not count it as evidence for a new rejected click.
    alert = page.locator("#notices [role=alert]")
    expect(alert).to_have_count(1)
    expect(alert).to_have_text(WARNING)
    expect(alert).to_be_visible()
    expect(alert).to_be_in_viewport()
    if prior is not None:
        require(prior.evaluate("old=>!old.isConnected"), "old-warning-reused-without-new-veto")
    return alert


def verify_draft(field, mounted, value, how):
    require(field.input_value().encode("utf-8") == value.encode("utf-8"),
            "live-objective-truncated-or-changed")
    require(field.evaluate("""(e, args) => e===args.node && e.isConnected &&
        e.selectionStart===args.caret[0] && e.selectionEnd===args.caret[1] &&
        e.selectionDirection===args.caret[2]""", {"node": mounted, "caret": CARET}),
            "live-objective-or-backward-selection-changed")
    if how == "keyboard":
        expect(field).to_be_focused()


def mission_row(value, original, profile, request, objective):
    require(value.get("projectId") == original["projectId"]
            and value.get("revision") == original["revision"] + 1,
            "wrong-workspace-or-commit-revision")
    # The real stock service derives an opaque Mission ID from the exact
    # authenticated project and request ID; independently bind this receipt.
    identity = "sha256:" + hash_bytes(json.dumps(
        [request["projectId"], request["requestId"]],
        ensure_ascii=False, separators=(",", ":")).encode("utf-8"))
    rows = value.get("missions")
    require(isinstance(rows, list) and len(rows) == 1, "one-new-planning-mission-required")
    row = rows[0]
    pin = row.get("leadProfile") or {}
    require(row.get("id") == identity and row.get("objective") == objective
            and row.get("status") == "planning" and row.get("execution") is None
            and row.get("tasks") == [] and not row.get("reviews")
            and row.get("generation") == 1
            and pin.get("profileId") == LEAD and pin.get("profileVersion") == profile["version"]
            and pin.get("runtime") == "planning" and pin.get("provider") == profile["provider"]
            and pin.get("model") == profile["model"]
            and pin.get("permissionMode") == profile["permissionMode"]
            and pin.get("current") is True,
            "unexpected-mission-objective-pin-state-or-native-execution")
    require(value["profiles"] == original["profiles"], "planning-command-changed-profiles")
    return row


def selected_mission(page, row, objective):
    rail = page.locator('nav .row[data-action="mission"]')
    expect(rail).to_have_count(1)
    require(rail.get_attribute("data-id") == row["id"]
            and rail.get_attribute("aria-current") == "true"
            and rail.get_attribute("title") == objective,
            "selected-mission-not-bound-to-receipt")
    visible = page.locator("main .objective")
    expect(visible).to_have_count(1)
    expect(visible).to_be_visible()
    visible.scroll_into_view_if_needed()
    expect(visible).to_be_in_viewport()
    require(visible.text_content().encode("utf-8") == objective.encode("utf-8"),
            "mission-objective-projection-not-byte-exact")
    expect(page.locator("main .status").first).to_have_text("planning")
    expect(page.locator("#objective")).to_have_count(0)
    expect(page.locator("#busy")).to_be_empty()


def decode_start_command(raw, original, profile, objective):
    require(isinstance(raw, bytes), "actual-command-body-unavailable")
    request = json.loads(raw)
    require(isinstance(request, dict) and set(request) == {
        "requestId", "action", "projectId", "expectedRevision", "payload"
    } and request.get("action") == "start"
        and request.get("projectId") == original["projectId"]
        and request.get("expectedRevision") == original["revision"]
        and isinstance(request.get("requestId"), str) and bool(re.fullmatch(
            r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", request["requestId"]))
        and request.get("payload") == {"objective": objective, "profileId": LEAD,
                                       "profileVersion": profile["version"]},
        "actual-command-objective-destination-revision-or-authority-mismatch")
    return request


def held_start(page, origin, ledger, begin, field, button, original, profile, objective):
    # Hold the one *actual* response to prove that dispatch/host persistence
    # alone cannot consume the live editor. The renderer has not received
    # the acknowledgement until route.fulfill(response=the_real_response).
    # This is controlled delivery, not a production latency measurement.
    url = origin.rstrip("/") + COMMAND[1]
    mounted = field.element_handle()
    require(mounted is not None, "objective-node-not-mounted-for-positive-start")
    held, host_forwards, faults = [], [], []
    released = False
    installed = False
    prior_mark = latest_mark(page)

    def exact_command(req):
        return req.method == COMMAND[0] and req.url == url

    def hold(route):
        req = route.request
        if not exact_command(req) or host_forwards or held:
            faults.append("duplicate-or-wrong-start-route")
            route.abort()
            return
        try:
            raw = req.post_data_buffer
            request = decode_start_command(raw, original, profile, objective)
            host_forwards.append(hash_bytes(raw))
            # Use the original request method/body/headers unchanged. No
            # synthetic response, redirect-follow, retry or second dispatch.
            reply = route.fetch(timeout=4000, max_redirects=0, max_retries=0)
            held.append((route, req, raw, request, reply, time.monotonic()))
        except Exception:
            faults.append("real-start-forward-or-capture-failed")
            try:
                route.abort()
            except Exception:
                pass

    try:
        page.route(url, hold)
        installed = True
        started = time.monotonic()
        with page.expect_request(exact_command, timeout=8000) as dispatched:
            trusted_action(page, button, "keyboard")
        until = time.monotonic() + 4
        while not held and not faults and time.monotonic() < until:
            page.wait_for_timeout(25)
        require(len(held) == len(host_forwards) == 1 and not faults,
                "precondition-real-start-response-not-held")
        route, request_event, raw, request, host_reply, held_at = held[0]
        require(request_event == dispatched.value and dispatched.value.post_data_buffer == raw
                and host_forwards == [hash_bytes(raw)]
                and host_reply.url == url and host_reply.status == 200,
                "real-host-response-not-bound-to-original-start")
        host_bytes = host_reply.body()
        response = json.loads(host_bytes)
        row = mission_row(response, original, profile, request, objective)

        def verify_unacknowledged():
            # Independently distinguish an actual host receipt from a
            # delivered page reply. No stale empty draft or replaced field.
            require(ledger.entries[begin[0]:] == [COMMAND]
                    and ledger.responses[begin[1]:] == []
                    and ledger.pending == Counter({COMMAND: 1})
                    and not ledger.failed and not faults
                    and len(host_forwards) == len(held) == 1
                    and latest_mark(page) == prior_mark,
                    "precondition-page-start-response-was-already-delivered")
            expect(page.locator("#busy")).to_have_text("Waiting for the server…", timeout=1200)
            expect(page.locator('nav .row[data-action="mission"]')).to_have_count(0)
            expect(field).to_be_editable()
            verify_draft(field, mounted, objective, "keyboard")

        verify_unacknowledged()
        require(page.evaluate("""()=>new Promise(done=>{
            const stop=setTimeout(()=>done(false),500);
            requestAnimationFrame(()=>requestAnimationFrame(()=>{
                clearTimeout(stop);done(true);
            }));
        })"""), "precondition-no-visible-frame-opportunity-while-held")
        page.wait_for_timeout(250)
        verify_unacknowledged()
        require(time.monotonic() - held_at < 3 and time.monotonic() - started < 8,
                "precondition-held-start-settlement-window-expired")

        # Deliver exactly the real, unmodified status/headers/body once. A
        # Playwright route is merely the controlled delivery boundary.
        with page.expect_response(lambda reply: exact_command(reply.request), timeout=5000) as browser_reply:
            route.fulfill(response=host_reply)
            released = True
        observed = browser_reply.value
        require(observed.request == request_event and observed.status == host_reply.status
                and observed.status == 200 and observed.body() == host_bytes
                and observed.headers.get("content-type") == host_reply.headers.get("content-type"),
                "released-browser-ack-does-not-match-actual-host-response")
        require(len(host_forwards) == len(held) == 1 and not faults,
                "duplicate-start-host-forward")
        return raw, request, row, observed.status, hash_bytes(host_bytes)
    finally:
        # Discard an undelivered response only on failure of this disposable
        # fixture. Never retry the Start or manufacture a success/error reply.
        try:
            for route, _, _, _, host_reply, _ in held:
                if not released:
                    try:
                        route.abort()
                    except Exception:
                        pass
                host_reply.dispose()
        finally:
            try:
                if installed:
                    page.unroute(url, hold)
            finally:
                mounted.dispose()


def journey(page, origin, case, errors, blocked):
    ledger = Ledger(page, origin)
    page.goto(origin, wait_until="domcontentloaded")
    field, button = ready_objective(page)
    require(field.input_value() == "", "initial-draft-not-empty")
    expect(page.locator("#notices [role=alert]")).to_have_count(0)
    expect(page.locator("#token")).to_have_count(0)
    ledger.quiet()
    require(all(entry in SETUP for entry in ledger.entries) and not blocked and not errors,
            "unexpected-setup-traffic-or-renderer-error")
    baseline = read_json(page, origin, WORKSPACE)
    project = baseline.get("projectId")
    require(isinstance(project, str) and bool(project) and type(baseline["revision"]) is int
            and baseline["missions"] == [] and "start" in baseline["capabilities"],
            "initial-authorized-empty-workspace-required")
    profile = select_profile(baseline)
    original = workspace_projection(baseline)
    original_chat = chat_projection(read_json(page, origin, CHAT), project)
    require(len(BASE.encode("utf-8")) == 4095 and len(EXACT.encode("utf-8")) == 4096
            and len(OVER_KEY.encode("utf-8")) == len(OVER_POINTER.encode("utf-8")) == 4097,
            "raw-utf8-boundary-precondition")
    page.evaluate("""() => {
        window.__missionBudgetEvents=[];
        document.addEventListener('keydown',e=>{
            if(e.isTrusted && e.ctrlKey && !e.metaKey && !e.isComposing && e.key==='Enter'
               && e.target?.id==='objective')window.__missionBudgetEvents.push('keyboard');
        },true);
        document.addEventListener('click',e=>{
            if(e.isTrusted && e.target instanceof Element &&
               e.target.closest('form[data-action="start"] button.primary'))
                window.__missionBudgetEvents.push('pointer');
        },true);
    }""")

    def reject(case_id, value, how):
        begin = ledger.quiet()
        field, button = ready_objective(page)
        fill_exact(field, value)
        mounted = field.element_handle()
        require(mounted is not None, "objective-node-not-mounted")
        prior = page.locator("#notices [role=alert]").element_handle(timeout=1000) if (
            page.locator("#notices [role=alert]").count() == 1) else None
        old_mark = latest_mark(page)
        require(ledger.entries[begin[0]:] == [], "draft-input-issued-network")
        try:
            trusted_action(page, button, how)
            observe_warning(page, prior)
            verify_draft(field, mounted, value, how)
            ready_objective(page)
            require(workspace_projection(read_json(page, origin, WORKSPACE)) == original
                    and chat_projection(read_json(page, origin, CHAT), project) == original_chat,
                    "rejected-start-mutated-authoritative-state")
            proof = ledger.verify(begin, [])
            verify_draft(field, mounted, value, how)
            ready_objective(page)
            require(latest_mark(page) == old_mark and not errors and not blocked,
                    "local-veto-issued-readback-or-renderer-error")
            case(case_id, "Commit 4097 UTF-8 bytes, then actually activate Start.",
                 "Fresh visible byte-limit alert; exact original textarea, text and backward caret; no operation, no POST or other page request, unchanged authoritative revision and missions.",
                 inputBytes=4097, inputSha256=hash_bytes(value.encode("utf-8")),
                 trustedInteraction=how, newAlert=WARNING, originalNodeAndSelection=True,
                 authoritativeWorkspaceUnchanged=True, authoritativeChatUnchanged=True,
                 network=proof)
        finally:
            if prior is not None:
                prior.dispose()
            mounted.dispose()

    reject("mission-objective-utf8-over-keyboard", OVER_KEY, "keyboard")
    reject("mission-objective-utf8-over-pointer", OVER_POINTER, "pointer")

    begin = ledger.quiet()
    field, button = ready_objective(page)
    fill_exact(field, EXACT)
    require(ledger.entries[begin[0]:] == [], "corrected-draft-issued-network")
    prior = latest_mark(page)

    sent, request, row, status, acknowledgement_sha = held_start(
        page, origin, ledger, begin, field, button, original, profile, EXACT)
    selected_mission(page, row, EXACT)
    page.wait_for_function("""({name,prior}) =>
        (performance.getEntriesByName(name).at(-1)?.startTime ?? -1) > (prior ?? -1)
    """, arg={"name": MARK, "prior": prior})
    expect(page.locator("#notices [role=alert]")).to_have_count(0)
    # Show the actual pinned Lead disclosure; the text is not an execution grant.
    pin = page.locator("main details.lead-pin")
    expect(pin).to_have_count(1)
    pin.locator("summary").click()
    mode = pin.get_by_text("Effective · " + LOCAL_NOTICE, exact=True)
    expect(mode).to_be_visible()
    mode.scroll_into_view_if_needed()
    expect(mode).to_be_in_viewport()
    page.wait_for_timeout(500)

    # Consumption is only checked after exact authorized acceptance: a new
    # Mission composer is empty. Reopen the exact row without another Start.
    page.locator('nav button[data-action="new"]').click()
    new_field = page.locator('form[data-action="start"] #objective')
    expect(new_field).to_be_editable()
    expect(new_field).to_have_value("")
    rail = page.locator('nav .row[data-action="mission"]')
    expect(rail).to_have_count(1)
    require(rail.get_attribute("data-id") == row["id"], "mission-row-identity-changed")
    rail.click()
    selected_mission(page, row, EXACT)
    independent = read_json(page, origin, WORKSPACE)
    persisted = mission_row(independent, original, profile, request, EXACT)
    require(persisted == row and chat_projection(read_json(page, origin, CHAT), project) == original_chat,
            "persisted-mission-differs-or-chat-started")
    proof = ledger.verify(begin, [COMMAND])
    require(not errors and not blocked and ledger.entries.count(COMMAND) == 1
            and all(entry in SETUP or entry == COMMAND for entry in ledger.entries),
            "unintended-request-or-renderer-error")
    case("mission-objective-utf8-exact-corrected-start",
         "Correct objective to exactly 4096 bytes; explicitly Start with stock local-planning.",
         "Actual single POST/200 held before renderer delivery: exact live field, text and backward caret while Busy; exact original host response delivered unchanged; derived selected and persisted planning row, no native execution/tasks/provider thread, accepted draft consumed after acknowledgement.",
         inputBytes=4096, inputSha256=hash_bytes(EXACT.encode("utf-8")),
         actualRequestBytes=len(sent), actualRequestSha256=hash_bytes(sent),
         exactWireObjective=True, boundProfileVersion=profile["version"],
         revisionAdvance=1, actualHttpStatus=status,
         actualHostForwardCount=1, actualBrowserResponseCount=1,
         exactDeliveredHostAcknowledgementSha256=acknowledgement_sha,
         originalDraftAndBackwardCaretVerifiedWhileRealResponseHeld=True,
         exactSelectedAndPersistedObjective=True, planningOnly=True, nativeExecutionRecordAbsent=True,
         noChatThreadCreated=True, acceptedDraftConsumed=True, network=proof)
    require(not errors and not blocked, "unexpected-final-renderer-or-network-error")


def recorded(args, browser, origin, code, root, report, ffprobe):
    # No recording or trace while pairing; preserve only the scoped cookie
    # in memory. The recorded page is created at the intended native size.
    blocked, errors = [], []
    auth = browser.new_page()
    context = None
    try:
        local_only(auth.context, origin, blocked)
        connect(auth, origin, code)
        require(not blocked, "unexpected-pairing-egress")
        cookies = auth.context.cookies(origin.rstrip("/") + CHAT[1])
        context = browser.new_context(viewport=VIEWPORT, record_video_dir=root,
                                      record_video_size=VIEWPORT, color_scheme="light",
                                      reduced_motion="reduce")
        context.add_cookies(cookies)
        local_only(context, origin, blocked)
    finally:
        auth.close()
    page = None
    try:
        page = context.new_page()
        page.on("pageerror", lambda _error: errors.append("renderer-error"))
        page.set_default_timeout(8000)
        report["nativeViewportObserved"] = page.evaluate("()=>({width:innerWidth,height:innerHeight})")
        require(page.viewport_size == VIEWPORT and report["nativeViewportObserved"] == VIEWPORT,
                "recording-native-viewport-mismatch")
        zero = time.monotonic()
        rows = report["cases"]

        def case(identifier, action, oracle, **actual):
            require(len(rows) < len(CASES) and identifier == CASES[len(rows)]
                    and not errors and not blocked, "unexpected-case-or-execution")
            require(page.viewport_size == VIEWPORT and page.evaluate(
                "()=>({width:innerWidth,height:innerHeight})") == VIEWPORT,
                "native-viewport-changed")
            start = rows[-1]["endSeconds"] if rows else 0
            rows.append(dict(id=identifier, steps=action, expected=oracle, actual=actual,
                             verdict="PASS", startSeconds=start,
                             endSeconds=round(time.monotonic()-zero, 3)))

        journey(page, origin, case, errors, blocked)
        require([row["id"] for row in rows] == list(CASES), "incomplete-case-order")
    finally:
        context.close()
        report["pageErrors"] = len(errors)
        report["blockedOutsideRequests"] = len(blocked)
        if page is not None:
            video = args.out / "journey.webm"
            page.video.save_as(video)
            report["video"] = dict(file=video.name, sha256=digest(video), bytes=video.stat().st_size,
                                   viewport=VIEWPORT, recordVideoSize=VIEWPORT,
                                   timebase="approximate monotonic offsets, not timing proof")
            probe = subprocess.run([str(ffprobe), "-v", "error", "-select_streams", "v:0",
                                   "-count_frames", "-show_entries", "stream=width,height,nb_read_frames",
                                   "-of", "json", str(video)], cwd=root, env=isolated(root),
                                   capture_output=True, check=True, timeout=30, text=True)
            streams = json.loads(probe.stdout).get("streams")
            require(isinstance(streams, list) and len(streams) == 1
                    and report["video"]["bytes"] > 0, "recorded-video-stream-not-confirmed")
            stream = streams[0]
            dims = {key: stream.get(key) for key in VIEWPORT}
            frames = stream.get("nb_read_frames")
            require(dims == VIEWPORT and isinstance(frames, str) and frames.isdecimal() and int(frames) > 0,
                    "actual-recorded-media-dimensions-or-frames-not-confirmed")
            report["video"]["actualPixelDimensions"] = dims
            report["video"]["decodedFrameCount"] = int(frames)


def main():
    args = options()
    require(args.profile == "release", "release-profile-required-before-launch")
    require(re.fullmatch(r"[0-9a-f]{40}", args.revision), "full-reviewed-product-tree-required")
    probe = shutil.which("ffprobe")
    require(probe is not None, "qualified-ffprobe-required")
    ffprobe = Path(probe).resolve(strict=True)
    report = dict(candidateTree=args.revision, profile=args.profile, platform=platform.platform(),
                  releaseQualification="Externally qualified pinned Release source/build kit prerequisite; flag and artifact hashes alone are not build attestation",
                  chromiumSha256=file_sha256(args.chromium),
                  scope="Real paired Linux Rust/WASM Chromium + stock local planning only",
                  driverSha256=digest(Path(__file__)),
                  helperSha256=digest(Path(__file__).with_name("browser.py")),
                  serverSha256=digest(args.server), videoProbeSha256=digest(ffprobe),
                  assets={name: digest(args.dist/name) for name in ASSETS},
                  nativeViewport=VIEWPORT, processFixture=None, cases=[], complete=False)
    try:
        with tempfile.TemporaryDirectory(prefix="dreaming-mission-objective-budget-") as folder, sync_playwright() as pw:
            root = Path(folder)
            browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                         chromium_sandbox=True, args=["--disable-background-networking"],
                                         env=isolated(root))
            report["browser"] = browser.version
            try:
                # Same stock helper as mission_switch.py and mission_handoff.py,
                # no process fixture, real isolated Git project and Rust host.
                with service(args, root) as (origin, code):
                    recorded(args, browser, origin, code, root, report, ffprobe)
            finally:
                browser.close()
        require(report.get("video", {}).get("actualPixelDimensions") == VIEWPORT
                and report["video"].get("decodedFrameCount", 0) > 0
                and [row["id"] for row in report["cases"]] == list(CASES)
                and report.get("pageErrors") == 0 and report.get("blockedOutsideRequests") == 0,
                "incomplete-real-video-or-case-evidence")
        report["complete"] = True
    except Exception as error:
        count = len(report["cases"])
        report["failure"] = dict(category=type(error).__name__,
                                 nextCase=CASES[count] if count < len(CASES) else "video-evidence",
                                 oracle=str(error) if isinstance(error, OracleError) else "browser-or-fixture-error",
                                 verdict="FAILED_OR_PRECONDITION_NOT_MET")
        raise SystemExit("Mission objective budget journey incomplete; see private cases.json") from None
    finally:
        (args.out / "cases.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n",
                                             encoding="utf-8")


if __name__ == "__main__":
    main()
