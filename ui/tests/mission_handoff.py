"""Paired Release Mission handoff acceptance against the real local Rust app.

Run with browser.py's existing CLI on the pinned candidate. Only the default
local-planning profile, disposable Git projects and the stock HTTP service are
used. No provider, native events, mock responses, synthetic clicks, clipboard,
selection injection, trace capture, or real account. Results contain only
fixed case IDs, counts, verdicts and build hashes, not readback bodies or tokens.
"""
import hashlib
import json
import platform
import unicodedata
from collections import Counter
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

from playwright.sync_api import Error as BrowserError
from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service

WORKSPACE = "/api/v1/workspace"
COMMANDS = "/api/v1/commands"
EVENTS = "/api/v1/events"
CHAT = "/api/v1/chat"
ROOT = "#mission-handoff"
BUTTON = "#mission-handoff-toggle"
PACKET = "#mission-handoff-packet"
STATUS = "#mission-handoff-status"
REFRESH = 'header [data-action="refresh"]'
DETAILS = "#toggle-inspector"
OBJECTIVE = 'Handoff fixture β <review> & "scope"'
TIMEOUT = 8000
CAP = 16_384
PINNED = {
    "browser.py": "7295a7bf7c7c6520dc2c81a9a231ae801119aaf9ba8beda4be4201cfb9279ada",
    "mission_switch.py": "f40c5185bc1e8ebcb3e576a3db04da0105a3133831bc4eb691f9c32ddfd3c30c",
    "details_switch.py": "411d89b4ff4b63d189c97f17b7a98b4c6541b93dd687642ee271507b70a23e4c",
    "stop_readback_integration.py": "82c0ada623fa2a902c811586917962fd82235537221278561b337985d129fa26",
}


class Unavailable(Exception):
    """A required real fixture/precondition was not established."""


class OracleError(Exception):
    """Only fixed, non-sensitive assertion codes are supplied."""


def check(condition, code):
    if not condition:
        raise OracleError(code)


def require(condition, code):
    if not condition:
        raise Unavailable(code)


def bounded_wait(page, predicate, code):
    # The held route callback returns before the next real input. Never keep
    # a synchronous route callback blocked while waiting for the test itself.
    for _ in range(160):
        if predicate():
            return
        page.wait_for_timeout(50)
    raise OracleError(code)


def exact(origin, event, path, method):
    request = getattr(event, "request", event)
    return request.url == origin + path and request.method == method


def previous_mark(page):
    return page.evaluate_handle("performance.getEntriesByName('dreaming:readback-dom').at(-1)")


def completed_mark(page, previous):
    page.wait_for_function(
        """previous => {
            const next = performance.getEntriesByName('dreaming:readback-dom').at(-1);
            return !!next && next !== previous;
        }""", arg=previous, timeout=TIMEOUT,
    )
    expect(page.locator("#busy")).to_have_text("", timeout=TIMEOUT)


def refreshed(page, origin):
    prior = previous_mark(page)
    try:
        with page.expect_response(lambda r: exact(origin, r, WORKSPACE, "GET"),
                                  timeout=TIMEOUT) as reply:
            page.locator(REFRESH).click()
        require(reply.value.status == 200, "baseline-real-get-not-200")
        completed_mark(page, prior)
        return reply.value.json()
    finally:
        prior.dispose()


def active_id(page):
    selected = page.locator('nav .row[aria-current="true"]')
    expect(selected).to_have_count(1)
    return selected.get_attribute("data-id")


def mission(snapshot, identifier):
    rows = [m for m in snapshot["missions"] if m["id"] == identifier]
    require(len(rows) == 1, "unique-real-mission-required")
    row = rows[0]
    require(row["status"] == "planning"
            and (row.get("leadProfile") or {}).get("runtime") == "planning"
            and row.get("execution") is None,
            "stock-local-planning-required")
    require(row.get("tasks") == [] and not row.get("reviews"),
            "empty-local-plan-required-for-byte-oracle")
    return row


def start(page, origin):
    # Verify the default planning Lead before a genuine Start. Never select
    # or launch a native provider or approve anything.
    require(page.locator("#lead").input_value() == "local-planning",
            "default-local-planning-lead-required")
    page.locator("#objective").fill(OBJECTIVE)
    prior = previous_mark(page)
    try:
        with page.expect_response(lambda r: exact(origin, r, COMMANDS, "POST"),
                                  timeout=TIMEOUT) as reply:
            page.locator("form.composer button.primary").click()
        require(reply.value.status == 200, "planning-start-not-200")
        completed_mark(page, prior)
        readback = reply.value.json()
        mission(readback, active_id(page))
        expect(page.locator("main .objective")).to_have_text(OBJECTIVE)
        expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
        return readback
    finally:
        prior.dispose()


def quoted(value):
    # Independent reference for these tiny real planning rows, not a second
    # implementation of the whole formatter or its bounded-record traversal.
    literal = {'"': r'\"', "\\": r"\\", "\n": r"\n", "\r": r"\r", "\t": r"\t"}
    output = ['"']
    for scalar in value:
        u = ord(scalar)
        if scalar in literal:
            output.append(literal[scalar])
        elif (scalar in "<>&" or u in (0x061C, 0xFEFF)
              or 0x200B <= u <= 0x200F or 0x2028 <= u <= 0x202E
              or 0x2060 <= u <= 0x206F or unicodedata.category(scalar) == "Cc"):
            output.append(r"\u{" + format(u, "x") + "}")
        else:
            output.append(scalar)
    output.append('"')
    return "".join(output)


def expected_packet(snapshot, identifier):
    m = mission(snapshot, identifier)
    lines = [
        "Mission handoff v1 | Last-confirmed readback; not live. Review text before sharing.",
        (f'Project={quoted(snapshot["projectId"])} workspace_revision={snapshot["revision"]}'
         f' mission={quoted(m["id"])} generation={m["generation"]}'
         f' mission_revision={m["revision"]} [no stale hint]'),
        "Status=" + quoted(m["status"]),
        "Objective=" + quoted(m["objective"]),
        "Coverage of this readback (unknown = not tallied):",
    ]
    for label, count in (("Mission facts", 2), ("Tasks", 0), ("Task reviews", 0),
                         ("Staging reviews", 0), ("Prerequisites", 0)):
        lines.append(f"  {label:<14} shown {count:>5}  omitted {0:>20}")
    text = "\n".join(lines) + "\n"
    require(len(text.encode("utf-8")) <= CAP, "small-packet-fixture-required")
    return text


def closed(page, enabled=True):
    expect(page.locator(ROOT)).to_have_count(1)
    toggle = page.locator(BUTTON)
    expect(toggle).to_have_attribute("type", "button")
    expect(toggle).to_have_attribute("aria-expanded", "false")
    expect(toggle).to_have_text("Show handoff snapshot")
    expect(page.locator(PACKET)).to_have_count(1)
    expect(page.locator(PACKET)).to_be_hidden()
    expect(page.locator(STATUS)).to_be_hidden()
    check(page.locator(PACKET).text_content() == "", "closed-packet-not-empty")
    check(page.locator(STATUS).text_content() == "", "closed-status-not-empty")
    check(toggle.get_attribute("data-action") is None, "toggle-dispatches-action")
    if enabled:
        # This is a test of the actual HTML attribute, not Playwright's
        # is_enabled under an inert overlay, which deliberately blocks input.
        check(toggle.get_attribute("disabled") is None, "closed-toggle-latched-disabled")
    else:
        check(toggle.get_attribute("disabled") is not None, "pending-toggle-not-disabled")


def activated(page, expected):
    expect(page.locator(BUTTON)).to_have_attribute("aria-expanded", "true")
    expect(page.locator(BUTTON)).to_have_text("Hide handoff snapshot")
    expect(page.locator(PACKET)).to_be_visible()
    expect(page.locator(STATUS)).to_be_hidden()
    check(page.locator(PACKET).text_content() == expected, "packet-byte-mismatch")
    check(page.locator(PACKET).locator("*").count() == 0, "packet-has-html-children")
    check(len(expected.encode("utf-8")) <= CAP, "packet-cap")
    check(page.locator(STATUS).text_content() == "", "unexpected-packet-status")


def activate(page, input_kind):
    toggle = page.locator(BUTTON)
    if input_kind == "pointer":
        toggle.click()
    else:
        toggle.focus()
        expect(toggle).to_be_focused()
        page.keyboard.press(input_kind)


class Requests:
    """Actual request tuples only; never subtract a guessed background class."""
    QUIET_MS = 250
    QUIET_ATTEMPTS = 6
    SETTLE_MS = 500

    def __init__(self, page, origin):
        self.events = []
        self.origin = origin
        page.on("request", self.record)

    def record(self, req):
        u = urlsplit(req.url)
        endpoint = f"{u.scheme}://{u.netloc}"
        if endpoint != self.origin:
            category = "outside-or-other-scheme"
        elif u.path in (WORKSPACE, COMMANDS, EVENTS, CHAT):
            category = u.path
        elif u.path.startswith("/api/"):
            category = "other-api"
        else:
            category = "asset"
        self.events.append((req.method, category, req.resource_type))

    def counts(self, since):
        return Counter(self.events[since:])

    @staticmethod
    def evidence(counts):
        return [{"method": method, "pathClass": path, "resourceType": resource, "count": count}
                for (method, path, resource), count in sorted(counts.items())]

    def quiet(self, page, *, during_action=False):
        # Only before a new action may we wait through a bounded ambient
        # race. Once an enclosing action starts, activity is evidence and
        # never retried away. No networkidle (SSE is a long-lived request).
        for attempt in range(1 if during_action else self.QUIET_ATTEMPTS):
            begin = len(self.events)
            page.wait_for_timeout(self.QUIET_MS)
            if len(self.events) == begin:
                return begin, attempt + 1
        if during_action:
            raise OracleError("unexpected-network-during-enclosing-action")
        raise Unavailable("no-bounded-request-free-precondition")

    def local(self, page, action, *, during_action=False):
        begin, attempts = self.quiet(page, during_action=during_action)
        try:
            value = action()
        finally:
            # An assertion during the action must not hide an actual request.
            page.wait_for_timeout(self.SETTLE_MS)
            check(len(self.events) == begin, "unexpected-request-during-local-action")
        return value, {"quietAttempts": attempts, "observedRequests": 0,
                       "quietMs": self.QUIET_MS, "postActionMs": self.SETTLE_MS}

    def accepted_refresh_counts(self, since):
        observed = self.counts(since)
        check(sum(n for (method, path, _), n in observed.items()
                  if method == "GET" and path == WORKSPACE) == 1,
              "expected-single-workspace-get")
        check(all(method == "GET" and path in (WORKSPACE, EVENTS, CHAT)
                  for method, path, _ in observed), "unexpected-refresh-request")
        # Preserve every tuple, including repetition of chat and events.
        return observed

    def exactly_one_workspace_get(self, since):
        observed = self.counts(since)
        check(sum(observed.values()) == 1
              and all(method == "GET" and path == WORKSPACE
                      for method, path, _ in observed), "not-exactly-one-workspace-get")
        return self.evidence(observed)


class MountWitness:
    """Retain actual current nodes, not replacement locators."""
    IDS = ("mission-handoff", "mission-handoff-toggle",
           "mission-handoff-packet", "mission-handoff-status")

    def __init__(self, page):
        self.page = page
        self.nodes = [page.locator("#" + ident).element_handle() for ident in self.IDS]
        check(all(self.nodes), "exact-mount-nodes-missing")
        self.root, self.button, self.pre, self.status = self.nodes
        self.observer = None

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.observer is not None:
            self.observer.evaluate("o => o.disconnect()")
            self.observer.dispose()
        for node in self.nodes:
            node.dispose()

    def same(self):
        for node, ident in zip(self.nodes, self.IDS):
            check(node.evaluate("(e, id) => e.isConnected && e === document.getElementById(id)",
                                ident), "exact-current-node-replaced")

    def wiped(self, *, detached=False):
        # Old hidden nodes must themselves be empty even after replacement.
        for node in (self.pre, self.status):
            check(node.evaluate("e => e.textContent === '' && e.hasAttribute('hidden')"),
                  "retained-packet-or-status-not-wiped")
        if detached:
            check(all(not node.evaluate("e => e.isConnected") for node in self.nodes),
                  "old-handoff-mount-still-connected")
        else:
            self.same()

    def watch_retirement(self):
        check(self.status.evaluate("e => e.isConnected && e.hasAttribute('hidden') && e.textContent === ''"),
              "status-not-empty-before-transition")
        # Passive DOM order witness, not a synthetic action: keep actual
        # MutationRecords in memory and observe genuine removal of the
        # packet text and hidden attribute before the old mount detaches.
        # No app state/DOM/selection mutations or listener interception.
        self.observer = self.page.evaluate_handle("""({root, pre, status}) => {
            const records = [], original = pre.firstChild;
            if (!original || pre.hasAttribute('hidden')) throw Error('open packet required');
            const observer = new MutationObserver(batch => records.push(...batch));
            observer.observe(document.documentElement, {
                subtree: true, childList: true, attributes: true,
                attributeFilter: ['hidden'], attributeOldValue: true
            });
            return {
                finish() {
                    records.push(...observer.takeRecords()); observer.disconnect();
                    const wipe = records.findIndex(r => r.type === 'childList'
                        && r.target === pre && Array.from(r.removedNodes).includes(original));
                    const hide = records.findIndex(r => r.type === 'attributes'
                        && r.target === pre && r.attributeName === 'hidden' && r.oldValue === null);
                    const detach = records.findIndex(r => r.type === 'childList'
                        && Array.from(r.removedNodes).some(n => n === root || n.contains(root)));
                    const statusChanged = records.slice(0, Math.max(0, detach)).some(r =>
                        r.target === status && ((r.type === 'childList' && r.addedNodes.length > 0)
                            || (r.type === 'attributes' && r.oldValue === null)));
                    const repopulated = records.slice(wipe + 1, Math.max(wipe + 1, detach))
                        .some(r => r.target === pre && r.type === 'childList' && r.addedNodes.length > 0);
                    return wipe >= 0 && hide >= 0 && detach > wipe && detach > hide
                        && !statusChanged && !repopulated;
                },
                disconnect() { observer.disconnect(); }
            };
        }""", {"root": self.root, "pre": self.pre, "status": self.status})

    def retired_after_transition(self):
        self.wiped(detached=True)
        check(self.observer is not None and self.observer.evaluate("o => o.finish()"),
              "wipe-and-hide-not-observed-before-detach")


class NativeSelection:
    """Read-only native selection witness; text and node identity stay in memory."""
    def __init__(self, page, target):
        self.page = page
        self.witness = target.evaluate_handle("""e => {
            const s = getSelection();
            return s && s.toString() && e.contains(s.anchorNode) && e.contains(s.focusNode)
                ? {text: s.toString(), anchor: s.anchorNode, focus: s.focusNode,
                   anchorOffset: s.anchorOffset, focusOffset: s.focusOffset} : null;
        }""")
        check(self.witness.evaluate("s => !!s"), "native-selection-not-established")

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.witness.dispose()

    def unchanged(self):
        return self.page.evaluate("""old => {
            const s = getSelection();
            return !!s && s.toString() === old.text && s.anchorNode === old.anchor
                && s.focusNode === old.focus && s.anchorOffset === old.anchorOffset
                && s.focusOffset === old.focusOffset;
        }""", self.witness)

    def retired(self):
        # A browser may itself collapse selection on ordinary navigation.
        # Independently reject any nonempty selection still anchored in the
        # exact retired text nodes; the retained-node wipe is checked too.
        check(self.page.evaluate("""old => {
            const s = getSelection();
            return !s || !s.toString() || (s.anchorNode !== old.anchor
                && s.anchorNode !== old.focus && s.focusNode !== old.anchor
                && s.focusNode !== old.focus && s.toString() !== old.text);
        }""", self.witness), "stale-selection-still-anchored-in-retired-text")


def same_snapshot(a, b):
    return json.dumps(a, sort_keys=True, ensure_ascii=False) == json.dumps(
        b, sort_keys=True, ensure_ascii=False)


def normal_equal_refresh(page, origin, requests, reference, expected_counts=None):
    with MountWitness(page) as mount:
        closed(page)
        begin, attempts = requests.quiet(page)
        try:
            current = refreshed(page, origin)
            expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
        finally:
            # Even an unavailable authentic readback cannot hide request
            # issuance already witnessed after the Refresh action began.
            page.wait_for_timeout(requests.SETTLE_MS)
            observed = requests.accepted_refresh_counts(begin)
            if expected_counts is not None:
                check(observed == expected_counts, "repeat-refresh-request-vector-differs")
        require(same_snapshot(reference, current), "normal-real-refresh-not-equal")
        mount.same()
        mount.wiped()
        closed(page)
        return current, observed, {"quietAttempts": attempts,
                                    "tuples": requests.evidence(observed)}


def select_packet_word(page):
    # Genuine native double click over the first visible word, no fabricated
    # Selection, Range, caret-position injection or clipboard.
    page.locator(PACKET).click(position={"x": 20, "y": 8}, click_count=2)


def routine_note(page, origin, requests):
    start(page, origin)
    snapshot = refreshed(page, origin)
    selected = active_id(page)
    packet = expected_packet(snapshot, selected)
    note = snapshot.get("notice")
    require(isinstance(note, str) and bool(note), "routine-notice-not-projected")
    require(note.startswith(("Local planning only.", "Codex CLI configured.")),
            "routine-provider-note-required")
    details = page.locator("#notices details.runtime-note")

    def note_open_close():
        details.locator("summary").click()
        expect(details.locator("p.notice")).to_be_visible()
        check(details.locator("p.notice").text_content() == note, "routine-note-rendering")
        details.locator("summary").click()

    _, note_window = requests.local(page, note_open_close)
    check(note not in packet, "routine-note-in-packet")
    closed(page)

    inputs = []
    for way in ("pointer", "Enter", "Space"):
        with MountWitness(page) as mount:
            def show():
                activate(page, way)
                activated(page, packet)
                mount.same()

            def hide():
                activate(page, way)
                closed(page)
                mount.wiped()

            _, show_window = requests.local(page, show)
            _, hide_window = requests.local(page, hide)
        inputs.append({"input": way, "show": show_window, "hide": hide_window})

    # Unrelated native selection witness for Hide: establish keyboard focus
    # without changing Selection by script; if native focus collapses it,
    # the precondition does not establish this criterion and is NOT_RUN.
    _, show_again = requests.local(page, lambda: (activate(page, "pointer"), activated(page, packet)))
    objective = page.locator("main .objective")
    _, select_other = requests.local(page, lambda: objective.click(position={"x": 20, "y": 8},
                                                                     click_count=2))
    with NativeSelection(page, objective) as unrelated, MountWitness(page) as mount:
        _, focus_window = requests.local(page, lambda: page.locator(BUTTON).focus())
        require(unrelated.unchanged(), "native-focus-did-not-preserve-selection-precondition")

        def hide_with_unrelated():
            expect(page.locator(BUTTON)).to_be_focused()
            check(unrelated.unchanged(), "unrelated-selection-lost-before-hide")
            page.keyboard.press("Enter")
            closed(page)
            mount.wiped()
            check(unrelated.unchanged(), "hide-damaged-unrelated-native-selection")

        _, hide_with_other = requests.local(page, hide_with_unrelated)
    return {"routineNote": "rendered", "packetBytes": len(packet.encode("utf-8")),
            "inputs": inputs, "noteWindow": note_window, "extraShow": show_again,
            "unrelatedSelectionPreserved": True,
            "unrelatedSelectionWindows": [select_other, focus_window, hide_with_other]}


def scope(page, origin, requests):
    first = start(page, origin)
    aid = active_id(page)
    atext = expected_packet(first, aid)
    closed(page)
    _, first_show = requests.local(page, lambda: (activate(page, "pointer"), activated(page, atext)))
    _, first_select = requests.local(page, lambda: select_packet_word(page))
    with MountWitness(page) as old, NativeSelection(page, page.locator(PACKET)) as selection:
        old.watch_retirement()

        def new():
            page.locator("nav [data-action=new]").click()
            expect(page.locator("#objective")).to_be_visible()
            expect(page.locator(ROOT)).to_have_count(0)
            old.retired_after_transition()
            selection.retired()

        _, new_window = requests.local(page, new)

    start(page, origin)
    snapshot = refreshed(page, origin)
    bid = active_id(page)
    require(aid != bid, "two-real-missions-required")
    atext = expected_packet(snapshot, aid)
    btext = expected_packet(snapshot, bid)
    check(atext != btext, "same-title-identities-collapsed")
    rows = page.locator("nav .row")
    expect(rows).to_have_count(2)
    ids = [rows.nth(i).get_attribute("data-id") for i in range(2)]
    check(set(ids) == {aid, bid}, "rail-readback-identity")
    windows = []
    closed(page)
    displayed = btext
    for target, expected in ((aid, atext), (bid, btext), (aid, atext)):
        _, show = requests.local(page, lambda: (activate(page, "pointer"), activated(page, displayed)))
        _, select = requests.local(page, lambda: select_packet_word(page))
        with MountWitness(page) as prior, NativeSelection(page, page.locator(PACKET)) as selection:
            prior.watch_retirement()

            def switch():
                rows.nth(ids.index(target)).click()
                check(active_id(page) == target, "incorrect-selection")
                prior.retired_after_transition()
                selection.retired()
                closed(page)

            _, switch_window = requests.local(page, switch)
        with MountWitness(page) as current:
            _, show_new = requests.local(page, lambda: (activate(page, "pointer"), activated(page, expected)))
            _, hide_new = requests.local(page, lambda: (activate(page, "pointer"), closed(page),
                                                         current.wiped()))
        windows.append({"show": show, "select": select, "switch": switch_window,
                        "showNew": show_new, "hideNew": hide_new})
        displayed = expected
    return {"sameTitleDistinctMissionIds": True, "draftHadNoPacket": True, "switches": 3,
            "oldWipeAndHiddenObservedBeforeDetach": True, "retiredSelectionsGone": True,
            "newWindow": new_window, "firstShow": first_show, "firstSelect": first_select,
            "switchWindows": windows}


def covered_equal_refresh(page, origin, requests):
    """Compare actual normal/held/repeated accepted refresh request vectors."""
    start(page, origin)
    prime = refreshed(page, origin)
    closed(page)
    baseline, normal_counts, normal = normal_equal_refresh(page, origin, requests, prime)
    expected = expected_packet(baseline, active_id(page))
    _, before_show = requests.local(page, lambda: (activate(page, "pointer"), activated(page, expected)))
    _, select_before = requests.local(page, lambda: select_packet_word(page))

    held, released = [], []
    route_url = origin + WORKSPACE

    def hold(route):
        if route.request.method != "GET":
            route.continue_()
            return
        held.append(route)

    with MountWitness(page) as mount, NativeSelection(page, page.locator(PACKET)) as selection:
        begin, attempts = requests.quiet(page)
        prior = previous_mark(page)
        page.route(route_url, hold, times=1)
        unrelated = None
        try:
            with page.expect_response(lambda r: exact(origin, r, WORKSPACE, "GET"),
                                      timeout=TIMEOUT) as reply:
                page.locator(REFRESH).click()
                bounded_wait(page, lambda: len(held) == 1, "no-single-held-workspace-get")
                # The request is already counted, but cannot complete before
                # we have observed both retirement and real overlay opening.
                expect(page.locator("#busy")).to_have_text("Waiting for the server…")
                check(page.evaluate("""prior => performance.getEntriesByName(
                              'dreaming:readback-dom').at(-1) === prior""", prior),
                      "readback-completed-before-release")
                closed(page, enabled=False)
                mount.wiped()
                selection.retired()
                requests.exactly_one_workspace_get(begin)  # vector shape only: one real pending GET

                def open_overlay():
                    page.locator(DETAILS).click()
                    expect(page.locator("#inspector-surface")).to_have_attribute("aria-modal", "true")
                    expect(page.locator("#mission-workspace[inert]")).to_have_count(1)
                    expect(page.locator("#project-nav[inert]")).to_have_count(1)
                    closed(page, enabled=False)
                    mount.wiped()

                # Already inside the held action: no retries to mask an
                # unexpected request in the opening or selecting window.
                _, overlay_open = requests.local(page, open_overlay, during_action=True)
                _, overlay_select = requests.local(page, lambda: page.locator("#details-title").click(
                    click_count=2), during_action=True)
                unrelated = NativeSelection(page, page.locator("#details-title"))
                requests.exactly_one_workspace_get(begin)
                released.append(True)
                held[0].continue_()
            check(reply.value.status == 200 and reply.value.request == held[0].request,
                  "held-real-get-not-confirmed")
            completed_mark(page, prior)
            current = reply.value.json()
            expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
            page.wait_for_timeout(requests.SETTLE_MS)
            held_counts = requests.accepted_refresh_counts(begin)
            check(held_counts == normal_counts, "held-refresh-request-vector-differs")
            require(same_snapshot(baseline, current), "genuine-get-not-equal-baseline")
            mount.same()
            mount.wiped()
            selection.retired()
            check(unrelated.unchanged(), "readback-damaged-unrelated-native-selection")
            expect(page.locator("#inspector-surface")).to_have_attribute("aria-modal", "true")
            expect(page.locator("#mission-workspace[inert]")).to_have_count(1)
            closed(page, enabled=True)

            # Separate zero-request window only after measuring all actual
            # refresh follow-ups. Selection remains observed independently
            # before the native key intentionally moves focus in the drawer.
            def close_overlay():
                page.keyboard.press("Tab")
                check(page.evaluate("""() => document.getElementById('inspector-surface')
                            .contains(document.activeElement)"""), "cover-keyboard-not-contained")
                page.keyboard.press("Escape")
                expect(page.locator("#inspector, #mission-workspace[inert], #project-nav[inert]")).to_have_count(0)
                expect(page.locator(DETAILS)).to_be_focused()
                mount.same()
                mount.wiped()
                closed(page)

            _, overlay_close = requests.local(page, close_overlay)
            _, explicit_show = requests.local(page, lambda: (activate(page, "pointer"), activated(page, expected)))
            _, after_hide = requests.local(page, lambda: (activate(page, "pointer"), closed(page), mount.wiped()))
            _, repeated_counts, repeated = normal_equal_refresh(
                page, origin, requests, baseline, expected_counts=normal_counts)
            check(repeated_counts == normal_counts == held_counts, "repeat-refresh-request-vector-differs")
            check(len(held) == 1 and len(released) == 1, "not-single-route-release")
            return {"realHttp": 200, "wholeReadbackEqual": True, "samePhysicalMount": True,
                    "coveredUntilEscape": True, "closedEnabledBeforeEscape": True,
                    "retiredSelectionGone": True, "unrelatedSelectionPreserved": True,
                    "showBeforeRefresh": before_show, "selectionBeforeRefresh": select_before,
                    "overlayOpen": overlay_open, "overlaySelection": overlay_select,
                    "overlayClose": overlay_close, "explicitShowAfterEscape": explicit_show,
                    "hideAfterEscape": after_hide, "normalRefresh": normal,
                    "heldRefresh": {"quietAttempts": attempts, "tuples": requests.evidence(held_counts)},
                    "repeatNormalRefresh": repeated}
        finally:
            if unrelated is not None:
                unrelated.witness.dispose()
            if held and not released:
                released.append(True)
                held[0].continue_()
            page.unroute(route_url, hold)
            prior.dispose()


def session_failure(page, origin, requests):
    """One real browser transport abort; neither fake response nor replay."""
    start(page, origin)
    snapshot = refreshed(page, origin)
    closed(page)
    _, before = requests.local(page, lambda: (activate(page, "pointer"),
                                               activated(page, expected_packet(snapshot, active_id(page)))))
    _, selected = requests.local(page, lambda: select_packet_word(page))
    path = origin + WORKSPACE
    aborted, responses = [], []

    def observe_response(response):
        if exact(origin, response, WORKSPACE, "GET"):
            responses.append(response.request)

    def drop(route):
        if route.request.method == "GET":
            aborted.append(route.request)
            route.abort("connectionclosed")
        else:
            route.continue_()

    with MountWitness(page) as previous, NativeSelection(page, page.locator(PACKET)) as selection:
        previous.watch_retirement()
        begin, attempts = requests.quiet(page)
        prior = previous_mark(page)
        page.on("response", observe_response)
        page.route(path, drop, times=1)
        try:
            with page.expect_event("requestfailed",
                                   predicate=lambda r: exact(origin, r, WORKSPACE, "GET"),
                                   timeout=TIMEOUT) as failed:
                page.locator(REFRESH).click()
            check(len(aborted) == 1 and failed.value == aborted[0],
                  "original-aborted-workspace-request-not-observed")
            completed_mark(page, prior)
            expect(page.locator("#notices [role=alert]")).to_contain_text("No confirmation from the server")
            expect(page.locator(ROOT)).to_have_count(0)
            previous.retired_after_transition()
            selection.retired()
            check(len(aborted) == 1, "not-one-real-transport-abort")
            page.wait_for_timeout(requests.SETTLE_MS)
            network = requests.exactly_one_workspace_get(begin)
            check(not responses, "aborted-workspace-get-unexpected-response")
        finally:
            page.unroute(path, drop)
            page.remove_listener("response", observe_response)
            prior.dispose()
    fresh = refreshed(page, origin)
    closed(page)
    with MountWitness(page) as current:
        _, proof = requests.local(page, lambda: (activate(page, "Enter"),
                                                  activated(page, expected_packet(fresh, active_id(page)))))
        _, after = requests.local(page, lambda: (activate(page, "pointer"), closed(page), current.wiped()))
    return {"realTransportAbort": 1, "observedResponseForAbortedGet": 0,
            "failureSuppressedPacket": True,
            "wipeAndHiddenBeforeDetach": True, "staleSelectionRetired": True,
            "showBeforeFailure": before, "selectBeforeFailure": selected,
            "failedRefreshNetwork": {"quietAttempts": attempts, "tuples": network},
            "freshExplicitShow": proof, "freshHide": after}


def narrow_selection(page, origin, requests):
    start(page, origin)
    snapshot = refreshed(page, origin)
    expected = expected_packet(snapshot, active_id(page))
    page.set_viewport_size({"width": 320, "height": 844})
    closed(page)
    _, show = requests.local(page, lambda: (activate(page, "Enter"), activated(page, expected)))
    packet = page.locator(PACKET)
    packet.scroll_into_view_if_needed()
    check(packet.evaluate("""e => {
        const box = e.getBoundingClientRect(), feed = e.closest('#feed').getBoundingClientRect();
        return e.clientWidth > 0 && e.scrollWidth <= e.clientWidth + 1
            && box.left >= Math.max(0, feed.left) - 1
            && box.right <= Math.min(innerWidth, feed.right) + 1
            && document.documentElement.scrollWidth <= innerWidth + 1;
    }"""), "narrow-packet-horizontal-overflow")

    def keyboard_selection():
        # Real Tab into the native focusable pre, then only keyboard input.
        # No selection injection, clipboard, injected caret mode or fake
        # dispatch. If Chromium cannot select it, this criterion fails.
        expect(page.locator(BUTTON)).to_be_focused()
        page.keyboard.press("Tab")
        expect(packet).to_be_focused()
        page.keyboard.press("Home")
        # Use the actual native Selection only as a read-only oracle. The
        # fixture is intentionally short; there is a finite key limit.
        def selection():
            return packet.evaluate("""e => {
                const s = getSelection();
                return {text: s ? s.toString() : '',
                    anchor: !!s && e.contains(s.anchorNode),
                    focus: !!s && e.contains(s.focusNode),
                    atStart: !!s && s.anchorNode === e.firstChild && s.anchorOffset === 0,
                    atEnd: !!s && s.focusNode === e.lastChild
                         && s.focusOffset === e.textContent.length};
            }""")
        limit = len(expected.encode("utf-16-le")) // 2 + 8
        last = -1
        for _ in range(limit):
            page.keyboard.press("Shift+ArrowRight")
            selected = selection()
            if (selected["text"] == expected and selected["anchor"] and selected["focus"]
                    and selected["atStart"] and selected["atEnd"]):
                return
            check(selected["anchor"] and selected["focus"] and selected["atStart"]
                  and expected.startswith(selected["text"]), "native-selection-left-packet")
            length = len(selected["text"])
            check(length > last, "native-keyboard-selection-no-progress")
            last = length
        raise OracleError("native-keyboard-selection-not-complete")

    _, proof = requests.local(page, keyboard_selection)
    # Retain exact pre/status and actual full native selection independently
    # of keyboard focus. Hide must wipe these same connected nodes.
    with MountWitness(page) as old, NativeSelection(page, packet) as selection:
        def hide_selected():
            activate(page, "pointer")
            expect(page.locator(BUTTON)).to_be_focused()
            closed(page)
            old.wiped()
            selection.retired()

        _, hide = requests.local(page, hide_selected)
    return {"width": 320, "keyboardFirstToLast": True, "horizontalFit": True,
            "showNetwork": show, "selectionNetwork": proof, "hideNetwork": hide}


def peer_stale(page, origin, requests):
    """A real second paired tab stops its disposable planning Mission."""
    start(page, origin)
    other = active_id(page)
    requests.local(page, lambda: page.locator("nav [data-action=new]").click())
    before = start(page, origin)
    target = active_id(page)
    project = before["projectId"]
    require(other and target and other != target and project, "two-fixture-ids-required")
    unrelated = mission(before, other)
    initial = mission(before, target)
    require(len(before["missions"]) == 2, "exact-two-fixture-missions-required")
    check(initial["objective"] == OBJECTIVE, "wrong-planning-target")
    before, normal_counts, baseline = normal_equal_refresh(page, origin, requests, before)
    expected_before = expected_packet(before, target)
    pending = page.locator("#updates[data-pending]")

    def move(tab, identifier):
        # start() intentionally creates two identical titles. Never use title
        # or interpolated CSS as an identity or as a Stop target.
        rows = tab.locator("nav .row")
        expect(rows).to_have_count(2)
        ids = [rows.nth(i).get_attribute("data-id") for i in range(2)]
        check(set(ids) == {other, target}, "unexpected-rail-ids")
        rows.nth(ids.index(identifier)).click()
        check(active_id(tab) == identifier, "incorrect-rail-selection")

    def stopped_row(snapshot):
        rows = snapshot["missions"]
        check(snapshot["projectId"] == project and len(rows) == 2
              and {m["id"] for m in rows} == {target, other},
              "peer-result-outside-target")
        check(same_snapshot(next(m for m in rows if m["id"] == other), unrelated),
              "unrelated-mission-mutated")
        row = next(m for m in rows if m["id"] == target)
        check(row["status"] == "stopped" and row["objective"] == OBJECTIVE
              and row["tasks"] == [] and not row.get("reviews") and row.get("execution") is None
              and (row.get("leadProfile") or {}).get("runtime") == "planning",
              "wrong-stopped-fixture-result")
        return row

    peer = page.context.new_page()
    try:
        peer.set_default_timeout(TIMEOUT)
        peer.set_default_navigation_timeout(TIMEOUT)
        peer_errors = []
        peer.on("pageerror", lambda _: peer_errors.append(True))
        peer_requests = Requests(peer, origin)
        # Same paired storage/origin; no second pairing grant or injected auth.
        peer.goto(page.url, wait_until="domcontentloaded")
        expect(peer.locator("#updates")).to_have_attribute("data-channel", "connected")
        peer_requests.local(peer, lambda: move(peer, target))
        peer_before = refreshed(peer, origin)
        require(same_snapshot(before, peer_before), "peer-and-owner-base-differ")
        expect(peer.locator("main .status").first).to_have_text("planning")
        expect(peer.locator("main [data-action=stop]")).to_have_count(1)
        expect(pending).to_have_count(0)
        closed(page)
        _, shown = requests.local(page, lambda: (activate(page, "pointer"),
                                                  activated(page, expected_before)))
        _, selected = requests.local(page, lambda: select_packet_word(page))
        with MountWitness(page) as old, NativeSelection(page, page.locator(PACKET)) as selection:
            # One simultaneous quiet interval, not separate baselines that
            # could hide traffic in the first tab while checking the second.
            for attempt in range(1, requests.QUIET_ATTEMPTS + 1):
                owner_start, peer_start = len(requests.events), len(peer_requests.events)
                page.wait_for_timeout(requests.QUIET_MS)
                if owner_start == len(requests.events) and peer_start == len(peer_requests.events):
                    break
            else:
                raise Unavailable("no-joint-request-free-precondition")

            expect(pending).to_have_count(0)
            old.same()
            activated(page, expected_before)
            check(selection.unchanged(), "selection-lost-before-peer-action")
            check(active_id(peer) == target, "peer-stop-target-changed")
            mark = previous_mark(peer)
            try:
                with peer.expect_response(lambda r: exact(origin, r, COMMANDS, "POST"),
                                          timeout=TIMEOUT) as response:
                    peer.locator("main [data-action=stop]").click()
                check(response.value.status == 200, "peer-command-not-accepted")
                # Bind the actual accepted HTTP transaction, not merely the
                # eventual stopped projection. The command uses the initial
                # Mission fence, never the workspace revision. Keep the JSON
                # in memory only; fixed assertion codes do not expose IDs.
                command = response.value.request.post_data_json
                check(isinstance(command, dict)
                      and set(command) == {"action", "projectId", "missionId", "generation",
                                           "expectedRevision", "payload", "requestId"}
                      and command["action"] == "stop"
                      and command["projectId"] == project
                      and command["missionId"] == target
                      and type(command["generation"]) is int
                      and command["generation"] == initial["generation"]
                      and type(command["expectedRevision"]) is int
                      and command["expectedRevision"] == initial["revision"]
                      and command["payload"] == {}
                      and isinstance(command["requestId"], str)
                      and bool(command["requestId"].strip()),
                      "unexpected-peer-stop-command-envelope")
                committed = response.value.json()
                stopped = stopped_row(committed)
                check(committed["revision"] > before["revision"], "no-new-committed-revision")
                completed_mark(peer, mark)
                expect(peer.locator("main .status").first).to_have_text("stopped")
                # This exact revision, not just any indication of a pending
                # update, ties the owner's hint to the authenticated peer Stop.
                expect(pending).to_have_attribute("data-pending", str(committed["revision"]))
                expect(pending).to_contain_text("Workspace changed")
                expect(page.locator("main .status").first).to_have_text("planning")
                old.wiped()
                closed(page, enabled=False)
                selection.retired()
            finally:
                mark.dispose()
                page.wait_for_timeout(requests.SETTLE_MS)
                peer_counts = peer_requests.counts(peer_start)
                check(sum(peer_counts.values()) == 1 and all(
                    method == "POST" and path == COMMANDS for method, path, _ in peer_counts),
                    "peer-stop-issued-other-than-single-command")
                check(not requests.counts(owner_start), "owner-issued-during-peer-stop")

            # Switch away and back on the genuinely stale cached readback.
            # At the hint the original nodes had to be wiped in place. On
            # navigation the renderer intentionally omits the stale scaffold.
            def stale_switch(identifier):
                move(page, identifier)
                expect(pending).to_have_attribute("data-pending", str(committed["revision"]))
                expect(page.locator(ROOT)).to_have_count(0)
                expect(page.locator(f"{BUTTON}, {PACKET}, {STATUS}")).to_have_count(0)
                expect(page.locator("main .status").first).to_have_text("planning")
                old.wiped(detached=True)
                selection.retired()

            _, away = requests.local(page, lambda: stale_switch(other), during_action=True)
            _, back = requests.local(page, lambda: stale_switch(target), during_action=True)
            # Include all gaps from Stop through both navigation windows.
            check(not requests.counts(owner_start), "owner-issued-before-explicit-refresh")
            check(peer_requests.counts(peer_start) == peer_counts, "extra-peer-request")
            refresh_start = len(requests.events)
            mark = previous_mark(page)
            try:
                with page.expect_response(lambda r: exact(origin, r, WORKSPACE, "GET"),
                                          timeout=TIMEOUT) as response:
                    page.locator(REFRESH).click()
                check(response.value.status == 200, "owner-refresh-not-accepted")
                fresh = response.value.json()
                row = stopped_row(fresh)
                check(fresh["revision"] == committed["revision"] and row == stopped,
                      "refresh-does-not-match-peer-commit")
                completed_mark(page, mark)
                expect(pending).to_have_count(0)
                expect(page.locator("main .status").first).to_have_text("stopped")
                check(active_id(page) == target, "fresh-selection-changed")
                old.wiped(detached=True)
                selection.retired()
                closed(page)
            finally:
                mark.dispose()
                page.wait_for_timeout(requests.SETTLE_MS)
                after_counts = requests.accepted_refresh_counts(refresh_start)
                check(after_counts == normal_counts, "fresh-refresh-network-differs-from-baseline")

            # Independently reconstruct only the observed empty stopped plan:
            # no planning stand-in, no synthesized readback or mutation.
            lines = [
                "Mission handoff v1 | Last-confirmed readback; not live. Review text before sharing.",
                (f'Project={quoted(fresh["projectId"])} workspace_revision={fresh["revision"]}'
                 f' mission={quoted(row["id"])} generation={row["generation"]}'
                 f' mission_revision={row["revision"]} [no stale hint]'),
                "Status=" + quoted(row["status"]),
                "Objective=" + quoted(row["objective"]),
                "Coverage of this readback (unknown = not tallied):",
            ]
            for label, n in (("Mission facts", 2), ("Tasks", 0), ("Task reviews", 0),
                             ("Staging reviews", 0), ("Prerequisites", 0)):
                lines.append(f"  {label:<14} shown {n:>5}  omitted {0:>20}")
            expected = "\n".join(lines) + "\n"
            check(expected != expected_before, "stopped-packet-indistinguishable")
            _, new_show = requests.local(page, lambda: (activate(page, "pointer"),
                                                        activated(page, expected)), during_action=True)
            check(requests.counts(refresh_start) == after_counts, "extra-owner-request-after-refresh")
            check(peer_requests.counts(peer_start) == peer_counts, "extra-peer-request-after-stop")
        check(not peer_errors, "peer-page-error")
        return {"baseline": baseline, "showBefore": shown, "selectionBefore": selected,
                "jointQuietAttempts": attempt, "peerStopNetwork": requests.evidence(peer_counts),
                "exactStopCommandEnvelope": True, "unrelatedMissionPreservedOnBothReadbacks": True,
                "ownerRequestsUntilExplicitRefresh": 0, "oldMountWipedAndSelectionRetired": True,
                "staleSwitchAway": away, "staleSwitchBack": back, "matchedPeerRevision": True,
                "freshRefreshNetwork": requests.evidence(after_counts), "explicitStoppedShow": new_show}
    finally:
        peer.close()


def run_case(args, browser, home, case_id, width, journey):
    home.mkdir()
    with service(args, home) as (origin, token):
        # service's origin validation already enforces HTTP loopback.
        origin = origin.rstrip("/")
        # The pinned pairing helper waits for a visible nav. Pair wide as
        # in details_switch, then set the actual test viewport without
        # opening a drawer or modifying product state.
        context = browser.new_context(viewport={"width": 1440, "height": 900})
        try:
            page = context.new_page()
            page.set_default_timeout(TIMEOUT)
            page.set_default_navigation_timeout(TIMEOUT)
            errors = []
            page.on("pageerror", lambda _: errors.append(True))
            requests = Requests(page, origin)
            connect(page, origin, token)
            expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
            page.set_viewport_size({"width": width, "height": 900})
            result = journey(page, origin, requests)
            check(not errors, "page-error")
            return {"id": case_id, "status": "PASS", "evidence": result}
        finally:
            context.close()


def main():
    args = options()
    if args.profile != "release":
        raise SystemExit("Release artifact required")
    try:
        if any(digest(Path(__file__).with_name(name)) != sha for name, sha in PINNED.items()):
            raise SystemExit("Reference driver mismatch")
    except OSError:
        raise SystemExit("Exact reference driver unavailable") from None
    report = {
        "candidate": args.revision, "profile": args.profile, "os": platform.platform(),
        "serverSha256": digest(args.server), "wasmSha256": digest(args.dist / "dreaming_web_bg.wasm"),
        "cssSha256": digest(args.dist / "app.css"),
        "service": "real paired Rust local-planning; no process fixture or provider",
        "driverVersion": "v2-plus-peer-stale",
        "cases": [], "separateNotRun": [
            "native provider/project rebind accept/cancel (no authorized native fixture)",
            "rich task/review and cap-boundary packets (not these stock empty-planning journeys)",
            "Windows/WebView2, screen reader, video, live provider",
            "untrusted script invocation (no synthetic event used)",
        ],
    }
    journeys = [
        ("routine-note-and-trusted-show-hide", 1440, routine_note),
        ("draft-and-two-same-title-mission-scopes", 1440, scope),
        ("held-equal-refresh-details-840", 840, covered_equal_refresh),
        ("held-equal-refresh-details-390", 390, covered_equal_refresh),
        ("session-failure-and-fresh-explicit-show", 1440, session_failure),
        ("native-keyboard-selection-and-320-fit", 1440, narrow_selection),
        ("peer-stop-stale-handoff-and-explicit-refresh", 1440, peer_stale),
    ]
    try:
        with TemporaryDirectory(prefix="mission-handoff-") as folder, sync_playwright() as pw:
            root = Path(folder)
            browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                         chromium_sandbox=True, env=isolated(root),
                                         args=["--disable-background-networking"])
            report["browser"] = browser.version
            try:
                for case_id, width, journey in journeys:
                    try:
                        row = run_case(args, browser, root / case_id, case_id, width, journey)
                    except Unavailable as error:
                        row = {"id": case_id, "status": "NOT_RUN", "reason": error.args[0]}
                    except OracleError as error:
                        row = {"id": case_id, "status": "FAIL", "reason": error.args[0]}
                    except (BrowserError, AssertionError):
                        # Playwright errors can contain raw DOM or URLs; retain
                        # only a fixed failure class, no unredacted error/trace.
                        row = {"id": case_id, "status": "FAIL", "reason": "browser-or-dom-assertion"}
                    except Exception:
                        row = {"id": case_id, "status": "FAIL", "reason": "fixture-or-driver-error"}
                    report["cases"].append(row)
            finally:
                browser.close()
    except Exception:
        # A missing browser/service venue is not a PASS. Never print the
        # driver's exception traceback or potentially sensitive fixture paths.
        finished = {row["id"] for row in report["cases"]}
        report["cases"].extend({"id": case_id, "status": "NOT_RUN",
                                "reason": "runner-or-harness-unavailable"}
                               for case_id, _, _ in journeys if case_id not in finished)
    finally:
        # Hash only the candidate artifacts; no responses, credentials, video,
        # traces, screenshots or user-generated text are persisted.
        report["driverSha256"] = hashlib.sha256(Path(__file__).read_bytes()).hexdigest()
        (args.out / "mission-handoff.json").write_text(json.dumps(report, indent=2) + "\n",
                                                        encoding="utf-8")
    if any(row["status"] != "PASS" for row in report["cases"]) or len(report["cases"]) != len(journeys):
        raise SystemExit("Mission handoff acceptance incomplete; see redacted report")


if __name__ == "__main__":
    main()
