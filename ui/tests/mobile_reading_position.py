"""Mobile rail reading-place journey on a real paired Rust/WASM Release app.

Controlled Claude stdio fixture only. Genuine trusted wheel, navigation buttons,
real response-stage delay and independent visible-line geometry; no mock
transcript/HTTP, scroll assignment, live credentials, latency or Windows claim.
"""
from collections import Counter
import json
import os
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
from core_journey import require


CHAT = ("GET", "/api/v1/chat")
SEND = ("POST", "/api/v1/chat/send")
EVENTS = ("GET", "/api/v1/events")
ASSETS = {("GET", path) for path in (
    "/", "/index.html", "/favicon.ico", "/app.css", "/boot.js",
    "/brand.png", "/dreaming_web.js", "/dreaming_web_bg.wasm",
)}
SETUP = ASSETS | {CHAT, SEND, EVENTS, ("GET", "/api/v1/workspace")}
VIEWPORT = {"width": 620, "height": 740}
DRAFTS = {"A": "A 🦀 Giữ bản nháp β", "B": "B 💡 Chưa gửi nội dung β"}
CARET = [2, 10, "backward"]
MARK = "dreaming:chat-readback"
CASE_IDS = (
    "mobile-reading-trusted-wheel-a",
    "mobile-reading-same-chat-rail-toggle",
    "mobile-reading-trusted-wheel-b",
    "mobile-reading-restore-a-and-b",
    "mobile-reading-late-view-readback",
)


class Ledger:
    """Record actual page traffic, without subtracting ambient requests."""
    def __init__(self, page, origin):
        self.page, self.origin = page, urlsplit(origin)
        self.entries, self.responses = [], []
        self.pending = Counter()
        page.on("request", self.started)
        page.on("response", self.responded)
        page.on("requestfinished", self.finished)
        page.on("requestfailed", self.finished)

    def entry(self, req):
        url = urlsplit(req.url)
        if (url.scheme, url.netloc) != (self.origin.scheme, self.origin.netloc):
            return req.method, "<outside-fixture-origin>"
        return req.method, url.path + ("?<query>" if url.query else "")

    def started(self, req):
        entry = self.entry(req)
        self.entries.append(entry)
        # Creation/reconnect remains evidence. Only the long-lived event
        # connection is excluded from the finite response counter.
        if entry != EVENTS:
            self.pending[entry] += 1

    def responded(self, response):
        self.responses.append((*self.entry(response.request), response.status))

    def finished(self, req):
        entry = self.entry(req)
        if entry in self.pending:
            self.pending[entry] -= 1
            if not self.pending[entry]:
                del self.pending[entry]

    def quiet(self):
        deadline = time.monotonic() + 8
        count, since = len(self.entries), None
        while time.monotonic() < deadline:
            now = time.monotonic()
            if self.pending or len(self.entries) != count:
                count, since = len(self.entries), None
            elif since is None:
                since = now
            elif now - since >= 0.5:
                return count, len(self.responses)
            self.page.wait_for_timeout(25)
        raise AssertionError("No bounded naturally quiet settled request precondition")

    def end(self, start, expected):
        # Once the action starts, this whole window counts. No retry or
        # guessed background subtraction can turn extra requests into PASS.
        self.page.wait_for_timeout(500)
        issued = self.entries[start[0]:]
        require(issued == expected, "Unexpected actual page traffic: " + repr(issued))
        require(not self.pending, "Unsettled finite request in observed action window")
        responses = self.responses[start[1]:]
        require(Counter(responses) == Counter((*entry, 200) for entry in expected),
                "Missing/unexpected real action response: " + repr(responses))
        return {"requests": [list(e) for e in issued],
                "responses": [list(e) for e in responses],
                "postWindowMs": 500}


def prompt(label):
    # Unique visible line witnesses, long enough for two interior positions,
    # valid ordinary owner text under the UI and host 64 KiB UTF-8 limit.
    return "\n".join(f"{label}-L{i:04d}  Đọc từng dòng β 💡 và giữ đúng vị trí."
                     for i in range(650))


def current_id(page):
    current = page.locator("#chat-list .row[aria-current=true]")
    expect(current).to_have_count(1)
    value = current.get_attribute("data-id")
    require(bool(value), "Missing ordinary selected thread ID")
    return value


def readback(page, origin, expected):
    # Independent authenticated read of the disposable fixture only, outside
    # the page-action ledger. No command, seed injection or test HTTP route.
    reply = page.context.request.get(origin.rstrip("/") + CHAT[1])
    try:
        require(reply.status == 200, "Fixture chat readback not 200")
        snapshot = reply.json()
    finally:
        reply.dispose()
    rows = snapshot["threads"]
    require(len(rows) == len(expected) and {t["id"] for t in rows} == set(expected),
            "Unexpected or duplicate fixture conversation")
    for row in rows:
        require(row["status"] == "completed" and row.get("mode") == "read-only"
                and row["provider"] == "claude" and not row.get("archived")
                and not row.get("stopping") and row.get("profile") is None
                and row.get("supervisorFor") is None and row.get("cockpitPin") is None
                and row.get("approval") is None,
                "Fixture not ordinary, paired and settled")
        messages = row["messages"]
        require(len(messages) == 2
                and [(m["role"], m["text"]) for m in messages]
                == [("user", expected[row["id"]]), ("assistant", "OK 字")],
                "Fixture transcript was not exact; no anchor claim")
    return snapshot


def seed(page, origin, ledger, label):
    request = prompt(label)
    require(len(request.encode("utf-8")) <= 64 * 1024, "Prompt fixture over byte cap")
    page.keyboard.press("Alt+c")
    field = page.locator("#message")
    expect(field).to_have_value("")
    page.locator("#chat-provider").select_option("claude")
    page.locator("#chat-model").fill("fixture")
    field.fill(request)
    ledger.quiet()
    with page.expect_response(lambda r: r.url == origin.rstrip("/") + SEND[1]
                              and r.request.method == SEND[0]) as observed:
        page.get_by_role("button", name="Send message", exact=True).click()
    require(observed.value.status == 200, "Fixture Send not 200")
    expect(page.locator("#chat-controls .status")).to_have_attribute("data-state", "completed")
    expect(page.locator("#chat-history .answer > p")).to_have_text("OK 字")
    require(page.locator("#chat-history > p.objective").text_content() == request,
            "Exact long fixture message not rendered")
    ledger.quiet()
    return current_id(page), request


def open_rail(page):
    expect(page.locator("#workspace")).to_have_attribute("data-nav", "false")
    page.locator("#toggle-nav").click()
    expect(page.locator("#workspace")).to_have_attribute("data-nav", "true")
    expect(page.locator("#mission-workspace")).to_have_attribute("inert", "")


def choose_chat(page, identifier):
    open_rail(page)
    rows = page.locator('#chat-list button[data-action="chat.open"]')
    exact = [row for row in rows.all() if row.get_attribute("data-id") == identifier]
    require(len(exact) == 1, "Actual rail destination not unique")
    expect(exact[0]).to_be_visible()
    exact[0].click()
    expect(page.locator("#workspace")).to_have_attribute("data-nav", "false")
    require(page.locator("#mission-workspace").get_attribute("inert") is None,
            "Conversation still inert after rail navigation")
    require(current_id(page) == identifier, "Wrong selected conversation")
    expect(page.locator("#chat-controls .status")).to_have_attribute("data-state", "completed")


def latest_mark(page):
    value = page.evaluate("name => performance.getEntriesByName(name).at(-1)?.startTime ?? null", MARK)
    require(value is not None, "Precondition: prior actual application readback mark absent")
    return value


def settled_current(page, identifier):
    require(current_id(page) == identifier, "Unexpected current conversation")
    expect(page.locator("#chat-controls .status")).to_have_attribute("data-state", "completed")
    expect(page.locator("#chat-pending")).to_be_empty()
    expect(page.locator("#chat-error")).to_be_empty()
    expect(page.locator(".approval")).to_have_count(0)
    expect(page.locator("#message")).to_be_editable()


def session_fresh(page, expected_title):
    # This existing read-only disclosure is stamped only by an accepted
    # current pairing/navigation/revision/epoch GET (session_info::accepted).
    # A generic readback mark alone may also follow an error or an old view.
    panel = page.locator("#session-info")
    expect(panel).to_have_count(1)
    expect(panel).to_be_visible()
    require(panel.get_attribute("hidden") is None, "Current GET did not expose session metadata")
    fields = panel.locator("#session-info-fields").evaluate("""dl => {
        const children=[...dl.children];
        if(children.length%2 || children.some((e,i)=>e.tagName!==(i%2?'DD':'DT')))return null;
        const pairs=[];
        for(let i=0;i<children.length;i+=2)pairs.push([children[i].textContent,children[i+1].textContent]);
        return pairs;
    }""")
    require(fields == [
        ["Chat", expected_title], ["Provider", "Claude"], ["Status", "completed"],
        ["Requested model", "fixture"], ["Loaded user messages", "1"],
        ["Loaded assistant entries", "1"], ["Loaded tool activity rows", "0"],
    ], "Current accepted session metadata did not match the exact ordinary fixture chat")


def session_retired(page):
    panel = page.locator("#session-info")
    expect(panel).to_have_count(1)
    expect(panel).to_have_attribute("hidden", "")
    expect(panel.locator("#session-info-fields")).to_be_empty()


def ordinary_switch(page, origin, ledger, identifier, expected_title):
    start = ledger.quiet()
    prior = latest_mark(page)
    with page.expect_response(lambda r: r.url == origin.rstrip("/") + CHAT[1]
                              and r.request.method == CHAT[0]) as observed:
        choose_chat(page, identifier)
    require(observed.value.status == 200, "Navigation readback not 200")
    page.wait_for_function("""({prior,name}) =>
        (performance.getEntriesByName(name).at(-1)?.startTime ?? -1) > prior
    """, arg={"prior": prior, "name": MARK}, timeout=8000)
    settled_current(page, identifier)
    session_fresh(page, expected_title)
    expect(page.locator("#message")).to_be_focused()
    proof = ledger.end(start, [CHAT])
    settled_current(page, identifier)
    session_fresh(page, expected_title)
    return proof


def set_draft(page, label):
    field = page.locator("#message")
    field.fill(DRAFTS[label])
    field.evaluate("(e,p) => e.setSelectionRange(...p)", CARET)
    check_draft(page, label)


def check_draft(page, label):
    field = page.locator("#message")
    expect(field).to_have_value(DRAFTS[label])
    require(field.evaluate("e => [e.selectionStart,e.selectionEnd,e.selectionDirection]") == CARET,
            "Draft UTF-16 selection/direction changed")


def geometry(page, label, marker=None):
    # Independent read-only DOM oracle. Use a labelled line near the visible
    # feed midpoint, not the adapter's upper-inset caret sample or state.
    # Range is never installed in the document Selection; no scroll is set.
    target = page.locator("#chat-history > p.objective")
    expect(target).to_have_count(1)
    result = target.evaluate("""(p, args) => {
        const feed = p.closest('#feed');
        if (!feed || !feed.isConnected || feed.closest('[inert],[hidden]') ||
            p.childNodes.length !== 1 || p.firstChild.nodeType !== Node.TEXT_NODE) return null;
        const clip = feed.getBoundingClientRect();
        const top = Math.max(0, clip.top);
        const bottom = Math.min(innerHeight, clip.bottom);
        const mid = (top + bottom) / 2;
        const node = p.firstChild;
        const pattern = new RegExp('^' + args.label + '-L[0-9]{4}', 'gm');
        const matches = [...node.data.matchAll(pattern)];
        let best = null;
        for (const m of matches) {
            if (args.marker !== null && m[0] !== args.marker) continue;
            const range = document.createRange();
            range.setStart(node, m.index);
            range.setEnd(node, m.index + m[0].length);
            const rect = range.getBoundingClientRect();
            if (!(rect.height > 0 && rect.top >= top && rect.bottom <= bottom &&
                  rect.left >= clip.left && rect.right <= clip.right)) continue;
            const rank = Math.abs(rect.top - mid);
            if (args.marker !== null || !best || rank < best.rank)
                best = {marker: m[0], utf16: m.index, inset: rect.top - top,
                        rank, top: feed.scrollTop,
                        distance: feed.scrollHeight - feed.clientHeight - feed.scrollTop};
        }
        return best;
    }""", {"label": label, "marker": marker})
    require(result is not None and result["top"] > 60 and result["distance"] > 600,
            "Precondition: no fully visible distinct interior user line")
    return result


def verify_place(page, label, expected):
    actual = geometry(page, label, expected["marker"])
    require(actual["marker"] == expected["marker"] and actual["utf16"] == expected["utf16"]
            and abs(actual["inset"] - expected["inset"]) <= 2.5
            and abs(actual["top"] - expected["top"]) <= 3,
            "Saved visible reading line was not restored to its original position")
    check_draft(page, label)
    return actual


def capture_reader(page, ledger, label, delta):
    start = ledger.quiet()
    set_draft(page, label)
    feed = page.locator("#feed")
    expect(feed).to_be_visible()
    # Native Playwright mouse wheel: no synthetic event or scroll assignment.
    point = feed.evaluate("""feed => {
        const r = feed.getBoundingClientRect(), top = Math.max(0,r.top);
        const bottom = Math.min(innerHeight,r.bottom);
        const x = (r.left+r.right)/2;
        for (const y of [top+24,top+36,top+48,(top+bottom)/2,bottom-12]) {
            if (y <= top || y >= bottom) continue;
            const t = document.elementFromPoint(x,y);
            if (t === feed || (t && feed.contains(t) &&
                t.closest('#chat-history > p.objective, #chat-history > .answer > p')))
                return {x,y,top:feed.scrollTop,distance:feed.scrollHeight-feed.clientHeight-feed.scrollTop};
        }
        return null;
    }""")
    require(point is not None and point["top"] > abs(delta)+600 and point["distance"] <= 60,
            "Precondition: long visible settled chat starts at tail")
    wheel = page.evaluate_handle("""() => {
        const observation = {event:null};
        observation.listener = ev => {
            const f=document.getElementById('feed'), t=ev.target;
            observation.event = {trusted:ev.isTrusted, deltaY:ev.deltaY, deltaX:ev.deltaX,
              target:!!(f && (t===f || (t instanceof Element && f.contains(t) &&
                t.closest('#chat-history > p.objective, #chat-history > .answer > p'))))};
        };
        document.addEventListener('wheel', observation.listener, {capture:true, once:true});
        return observation;
    }""")
    try:
        page.mouse.move(point["x"], point["y"])
        page.mouse.wheel(0, delta)
        page.wait_for_function("top => document.getElementById('feed').scrollTop < top",
                               arg=point["top"], timeout=2000)
        page.evaluate("() => new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))")
        observed = wheel.evaluate("w => w.event")
        require(observed is not None and observed["trusted"] and observed["target"]
                and observed["deltaX"] == 0 and observed["deltaY"] < 0,
                "Precondition: no qualifying real wheel event observed")
    finally:
        wheel.evaluate("w => document.removeEventListener('wheel',w.listener,true)")
        wheel.dispose()
    check_draft(page, label)
    anchor = geometry(page, label)
    require(point["top"] - anchor["top"] >= 600,
            "Precondition: trusted wheel did not move far into the transcript")
    proof = ledger.end(start, [])
    verify_place(page, label, anchor)
    return anchor, proof


def same_chat_close(page, ledger, label, anchor):
    start = ledger.quiet()
    nodes = page.evaluate_handle("() => ({feed:document.getElementById('feed'), draft:document.getElementById('message')})")
    try:
        open_rail(page)
        # While inert do not read or capture a hidden scroll position.
        page.locator("#close-nav").click()
        expect(page.locator("#workspace")).to_have_attribute("data-nav", "false")
        require(page.locator("#mission-workspace").get_attribute("inert") is None,
                "Main not visible after closing mobile rail")
        expect(page.locator("#toggle-nav")).to_be_focused()
        require(nodes.evaluate("n => n.feed===document.getElementById('feed') && n.draft===document.getElementById('message')"),
                "Mobile toggle replaced the current feed or composer")
        verify_place(page, label, anchor)
        proof = ledger.end(start, [])
        verify_place(page, label, anchor)
        return proof
    finally:
        nodes.dispose()


def late_view_readback(page, origin, ledger, a, b, anchors, titles):
    start = ledger.quiet()
    prior = latest_mark(page)
    cdp = page.context.new_cdp_session(page)
    paused = []
    released = set()
    enabled = False
    monitor = None

    def wait_paused(count):
        deadline = time.monotonic() + 3
        while len(paused) < count and time.monotonic() < deadline:
            page.wait_for_timeout(20)
        require(len(paused) == count, "Precondition: wrong count of actual paused chat responses")
        event = paused[-1]
        require(event.get("responseStatusCode") == 200
                and event["request"]["url"] == origin.rstrip("/") + CHAT[1]
                and event["request"]["method"] == "GET"
                and event["requestId"] not in released,
                "Precondition: no distinct actual paused chat HTTP 200 response")
        return event["requestId"]

    def release(request_id):
        cdp.send("Fetch.continueResponse", {"requestId": request_id})
        released.add(request_id)

    def completion(count):
        page.wait_for_function("({m,n}) => m.marks.length >= n", arg={"m": monitor, "n": count},
                               timeout=3000)
        marks = monitor.evaluate("m => m.marks.slice()")
        require(len(marks) == count and prior < marks[0]
                and all(x < y for x, y in zip(marks, marks[1:]))
                and latest_mark(page) == marks[-1],
                "Precondition: no distinct expected actual readback completion marks")
        settled_current(page, b)
        verify_place(page, "B", anchors["B"])
        expect(page.locator("#message")).to_be_focused()
        return marks

    try:
        cdp.on("Fetch.requestPaused", lambda event: paused.append(event))
        cdp.send("Fetch.enable", {"patterns": [{
            "urlPattern": origin.rstrip("/") + CHAT[1], "requestStage": "Response"
        }]})
        enabled = True
        choose_chat(page, a)
        held_a = wait_paused(1)
        held_at = time.monotonic()
        require(latest_mark(page) == prior, "A readback completed before its held response was released")
        session_retired(page)
        verify_place(page, "A", anchors["A"])
        choose_chat(page, b)
        verify_place(page, "B", anchors["B"])
        settled_current(page, b)
        session_retired(page)
        require(time.monotonic() - held_at < 5 and len(paused) == 1
                and ledger.entries[start[0]:] == [CHAT]
                and latest_mark(page) == prior,
                "Precondition: old-view response was not still the single held read")
        # Observe each visible frame independently of the implementation's
        # reading-position state. Reduce per-frame work to the already proven
        # exact UTF-16 marker offset; no whole-message scan, no document
        # selection installation, no scroll assignment or hidden DOM capture.
        monitor = page.evaluate_handle("""({id, anchor, draft, caret, name, prior}) => {
            const feed=document.getElementById('feed'), field=document.getElementById('message');
            const m={active:true,frames:0,rafFrames:0,bad:false,allowFresh:false,maxDelta:0,maxInsetDelta:0,overflow:false,marks:[]};
            m.collect=entries=>{
                for(const entry of entries)if(entry.name===name){
                    if(m.marks.length>=3){m.bad=true;continue;}
                    m.marks.push(entry.startTime);
                    if(entry.startTime<=prior)m.bad=true;
                }
            };
            m.observer=new PerformanceObserver(list=>m.collect(list.getEntries()));
            m.observer.observe({entryTypes:['mark']});
            m.sample=function(){
                if(!m.active)return;
                if(++m.frames>1000){m.overflow=true;m.active=false;return;}
                const selected=document.querySelectorAll('#chat-list .row[aria-current=true]');
                const current=document.getElementById('feed'), f=document.getElementById('message');
                const rows=document.querySelectorAll('#chat-history > p.objective');
                const p=rows[0], info=document.getElementById('session-info');
                const fields=document.getElementById('session-info-fields');
                if(!current||current!==feed||!current.isConnected||current.closest('[inert],[hidden]')||
                   !f||f!==field||!f.isConnected||f.closest('[inert],[hidden]')||
                   selected.length!==1||selected[0].getAttribute('data-id')!==id||
                   document.getElementById('workspace')?.getAttribute('data-nav')!=='false'||
                   rows.length!==1||!current.contains(p)||p.childNodes.length!==1||
                   p.firstChild.nodeType!==Node.TEXT_NODE||p.firstChild.data.slice(anchor.utf16,
                      anchor.utf16+anchor.marker.length)!==anchor.marker||
                   f.value!==draft||f.selectionStart!==caret[0]||f.selectionEnd!==caret[1]||
                   f.selectionDirection!==caret[2]||document.activeElement!==f||
                   !document.getElementById('chat-error')||document.getElementById('chat-error').textContent||
                   !document.getElementById('chat-pending')||document.getElementById('chat-pending').textContent||
                   (!m.allowFresh&&(!info||!info.hidden||!fields||fields.childElementCount||fields.textContent)))
                    m.bad=true;
                else {
                    const clip=current.getBoundingClientRect(), top=Math.max(0,clip.top);
                    const bottom=Math.min(innerHeight,clip.bottom), range=document.createRange();
                    range.setStart(p.firstChild,anchor.utf16);
                    range.setEnd(p.firstChild,anchor.utf16+anchor.marker.length);
                    const rect=range.getBoundingClientRect();
                    const delta=Math.abs(current.scrollTop-anchor.top);
                    const insetDelta=Math.abs(rect.top-top-anchor.inset);
                    m.maxDelta=Math.max(m.maxDelta,delta);
                    m.maxInsetDelta=Math.max(m.maxInsetDelta,insetDelta);
                    if(!(rect.height>0&&rect.top>=top&&rect.bottom<=bottom&&
                        rect.left>=clip.left&&rect.right<=clip.right)||delta>3||insetDelta>2.5||
                        current.scrollTop<=60||current.scrollHeight-current.clientHeight-current.scrollTop<=600)
                        m.bad=true;
                }
            };
            function loop(){if(!m.active)return;m.rafFrames++;m.sample();requestAnimationFrame(loop);}
            m.sample();
            requestAnimationFrame(loop);
            return m;
        }""", {"id": b, "anchor": anchors["B"], "draft": DRAFTS["B"], "caret": CARET,
                 "name": MARK, "prior": prior})
        require(not monitor.evaluate("m=>m.bad"), "Precondition: no exact visible B frame before release")

        # Let the old A completion run while B remains visible. Hold the
        # *actual* trailing B HTTP 200 too, so a mark from A cannot race
        # past the first assertion or masquerade as fresh B acceptance.
        release(held_a)
        held_b = wait_paused(2)
        first = completion(1)
        require(ledger.entries[start[0]:] == [CHAT, CHAT] and held_b != held_a,
                "Precondition: old read did not produce exactly one real trailing B read")
        session_retired(page)
        # At least two real frame opportunities while B's own response is
        # held. Manual endpoint samples alone cannot count as frame proof.
        page.evaluate("() => new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))")
        first_frames = monitor.evaluate("m=>m.rafFrames")
        require(first_frames >= 1 and not monitor.evaluate("m=>m.bad"),
                "Old read disturbed B or no actual B animation frame was observed")
        monitor.evaluate("m=>{m.allowFresh=true}")
        release(held_b)
        second = completion(2)
        require(second[0] == first[0] and len(paused) == 2,
                "Precondition: first/second readback completion identities changed")
        session_fresh(page, titles[b])
        # Disable after both individually observed real responses were
        # continued. Any additional traffic remains in the full ledger.
        cdp.send("Fetch.disable")
        enabled = False
        proof = ledger.end(start, [CHAT, CHAT])
        settled_current(page, b)
        session_fresh(page, titles[b])
        verify_place(page, "B", anchors["B"])
        trace = monitor.evaluate("""m => {
            m.sample();m.active=false;m.collect(m.observer.takeRecords());m.observer.disconnect();
            return {frames:m.frames,rafFrames:m.rafFrames,bad:m.bad,maxDelta:m.maxDelta,maxInsetDelta:m.maxInsetDelta,
                    overflow:m.overflow,marks:m.marks.slice()};
        }""")
        require(trace["rafFrames"] > first_frames and not trace["bad"] and not trace["overflow"]
                and trace["marks"] == second and latest_mark(page) == second[-1],
                "Late readback displaced/replaced B, changed its draft/caret or added a completion")
        return {**proof, "actualHeld200": 2, "oldViewReadCompletions": 1,
                "trailingCurrentViewReads": 1, "distinctReadbackMarks": 2,
                "oldResponseSessionInfoRetired": True, "freshCurrentBSessionInfoAccepted": True,
                "verifiedVisibleBFrames": trace["rafFrames"],
                "verifiedFramesBeforeTrailingRelease": first_frames,
                "totalFrameAndEndpointSamples": trace["frames"],
                "maximumObservedScrollDisplacementPx": trace["maxDelta"],
                "maximumObservedMarkerInsetDisplacementPx": trace["maxInsetDelta"]}
    finally:
        try:
            if monitor is not None:
                try:
                    monitor.evaluate("m => {m.active=false;m.observer.disconnect()}")
                finally:
                    monitor.dispose()
        finally:
            # Release both response stages even when a precondition, mark,
            # monitor, navigation or render assertion fails. Fetch.disable is
            # the final release for a callback that raced the cleanup.
            try:
                if enabled:
                    for event in paused:
                        request_id = event["requestId"]
                        if request_id not in released:
                            try:
                                release(request_id)
                            except Exception:
                                pass
                    cdp.send("Fetch.disable")
            finally:
                cdp.detach()


def journey(page, origin, case):
    # The recording context itself is created at the final mobile size.
    require(page.viewport_size == VIEWPORT and page.evaluate(
        "() => ({width:innerWidth,height:innerHeight})") == VIEWPORT,
        "Precondition: native recorded page is not the mobile viewport")
    ledger = Ledger(page, origin)
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("#workspace")).to_be_visible()
    expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
    a, ap = seed(page, origin, ledger, "A")
    b, bp = seed(page, origin, ledger, "B")
    require(a != b, "Distinct ordinary fixture chats required")
    expected = {a: ap, b: bp}
    baseline = readback(page, origin, expected)
    titles = {row["id"]: row["title"] for row in baseline["threads"]}
    require(titles[a] != titles[b], "Distinct fixture session titles required")
    require(ledger.entries.count(SEND) == 2 and all(e in SETUP for e in ledger.entries),
            "Unexpected setup traffic")

    ordinary_switch(page, origin, ledger, a, titles[a])
    anchors = {}
    anchors["A"], a_proof = capture_reader(page, ledger, "A", -2600)
    case("mobile-reading-trusted-wheel-a", "Use an actual upward wheel inside long settled A.",
         "Independent visible line is interior; exact unsent draft and backward UTF-16 selection survive.",
         mobileViewport=VIEWPORT, anchor=anchors["A"], network=a_proof)

    close = same_chat_close(page, ledger, "A", anchors["A"])
    case("mobile-reading-same-chat-rail-toggle", "Open and close the mobile rail without switching.",
         "Same actual feed and composer nodes, exact visible reading line, draft and backward caret; no new request.",
         mobileViewport=VIEWPORT, network=close)

    ordinary_switch(page, origin, ledger, b, titles[b])
    anchors["B"], b_proof = capture_reader(page, ledger, "B", -5300)
    require(abs(anchors["A"]["top"] - anchors["B"]["top"]) > 600,
            "Precondition: two independent reading positions not distinct")
    case("mobile-reading-trusted-wheel-b", "Use a different actual wheel in settled B.",
         "A distinct independent interior reading line and unsent draft, no extra request.",
         mobileViewport=VIEWPORT, anchor=anchors["B"], network=b_proof)

    to_a = ordinary_switch(page, origin, ledger, a, titles[a])
    restored_a = verify_place(page, "A", anchors["A"])
    to_b = ordinary_switch(page, origin, ledger, b, titles[b])
    restored_b = verify_place(page, "B", anchors["B"])
    case("mobile-reading-restore-a-and-b", "Use actual mobile rail rows to select A and return to B.",
         "Each chat restores its own exact independent visible line/inset and backward UTF-16 draft caret.",
         mobileViewport=VIEWPORT, restoredA=restored_a, restoredB=restored_b,
         network=[to_a,to_b])

    late = late_view_readback(page, origin, ledger, a, b, anchors, titles)
    require(readback(page, origin, expected) == baseline,
            "Navigation or held response mutated the ordinary persisted transcript")
    require(ledger.entries.count(SEND) == 2 and all(e in SETUP for e in ledger.entries),
            "Unexpected command or outside-fixture request")
    case("mobile-reading-late-view-readback", "Hold actual A HTTP 200, switch to B, release A while holding trailing B HTTP 200, then release B.",
         "Distinct completions; old scope cannot expose current session metadata; accepted B GET does. Every sampled visible frame preserves B's exact line, draft and selection; two GETs, no Send.",
         mobileViewport=VIEWPORT, network=late, unchangedFixtureReadback=True)


def run_recorded(args, browser, origin, code, root, report, ffprobe):
    # Pair exactly once in a separate unrecorded context, then retain only
    # its in-memory scoped cookie. Do not resize a desktop recording.
    auth = browser.new_page()
    context = None
    try:
        connect(auth, origin, code)
        cookies = auth.context.cookies(origin.rstrip("/") + CHAT[1])
        context = browser.new_context(viewport=VIEWPORT, record_video_dir=root,
                                      record_video_size=VIEWPORT, color_scheme="light",
                                      reduced_motion="reduce")
        context.add_cookies(cookies)
    finally:
        auth.close()
    errors = []
    page = None
    try:
        page = context.new_page()
        page.on("pageerror", lambda _error: errors.append("renderer-error"))
        page.set_default_timeout(8000)
        report["nativeViewportObserved"] = page.evaluate("() => ({width:innerWidth,height:innerHeight})")
        require(page.viewport_size == VIEWPORT and report["nativeViewportObserved"] == VIEWPORT,
                "Precondition: actual recording viewport differs from requested mobile dimensions")
        zero = time.monotonic()
        rows = report["cases"]

        def case(name, action, oracle, **observations):
            require(not errors, "Renderer exception")
            require(name == CASE_IDS[len(rows)], "Unexpected or duplicate mobile case")
            require(page.viewport_size == VIEWPORT and page.evaluate(
                "() => ({width:innerWidth,height:innerHeight})") == VIEWPORT,
                "Native viewport changed during recording")
            start = rows[-1]["endSeconds"] if rows else 0
            rows.append(dict(id=name, steps=action, expected=oracle, verdict="PASS",
                             actual=observations, startSeconds=start,
                             endSeconds=round(time.monotonic()-zero, 3)))

        journey(page, origin, case)
        require(not errors and [row["id"] for row in rows] == list(CASE_IDS),
                "Incomplete mobile journey")
    finally:
        context.close()
        report["pageErrors"] = errors
        if page is not None:
            raw = args.out / "journey.webm"
            page.video.save_as(raw)
            report["video"] = dict(file=raw.name, sha256=digest(raw), bytes=raw.stat().st_size,
                                   viewport=VIEWPORT, recordVideoSize=VIEWPORT,
                                   timebase="approximate monotonic offsets, not latency")
            # Independently inspect the recorded file, not just the requested
            # recorder metadata. Missing/incorrect dimensions cannot pass.
            probe = subprocess.run([str(ffprobe), "-v", "error", "-select_streams", "v:0",
                                   "-show_entries", "stream=width,height", "-of", "json", str(raw)],
                                   cwd=root, env=isolated(root), capture_output=True, check=True,
                                   timeout=15, text=True)
            streams = json.loads(probe.stdout).get("streams")
            require(streams == [VIEWPORT] and report["video"]["bytes"] > 0,
                    "Recorded video was not verified at exact mobile dimensions")
            report["video"]["actualPixelDimensions"] = streams[0]


def main():
    args = options()
    # Reject debug before any fixture launch, pairing or video creation.
    require(args.profile == "release", "Release profile required")
    require(re.fullmatch(r"[0-9a-f]{40}", args.revision), "Use full reviewed product tree")
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    require(fixture.stem.replace("-", "_").startswith("process_loopback_"),
            "Use the reviewed process_loopback test binary")
    probe = shutil.which("ffprobe")
    require(probe is not None, "Qualified ffprobe required for actual mobile video dimensions")
    ffprobe = Path(probe).resolve(strict=True)
    report = dict(candidateTree=args.revision, profile=args.profile, platform=platform.platform(),
                  scope="L1-122 real paired Rust/WASM mobile Chromium, controlled Claude stdio only",
                  driverSha256=digest(Path(__file__)),
                  helperSha256=digest(Path(__file__).with_name("browser.py")),
                  serverSha256=digest(args.server), fixtureSha256=digest(fixture),
                  videoProbeSha256=digest(ffprobe),
                  assets={name:digest(args.dist/name) for name in (
                      "index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm")},
                  nativeViewport=VIEWPORT, cases=[], complete=False)
    try:
        with tempfile.TemporaryDirectory(prefix="dreaming-mobile-reading-") as folder, sync_playwright() as pw:
            root = Path(folder)
            project = root / "Dreaming demo β"
            (project / "src").mkdir(parents=True)
            (project / "src" / "lib.rs").write_text("pub fn sample() {}\n", encoding="utf-8")
            for cmd in [["init", "-q"], ["add", "src/lib.rs"], ["commit", "-q", "-m", "Start"]]:
                subprocess.run(["git", "-c", "user.email=test@example.invalid", "-c", "user.name=Test",
                                *cmd], cwd=project, env=isolated(root), check=True)
            browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                         chromium_sandbox=True, args=["--disable-background-networking"],
                                         env=isolated(root))
            report["browser"] = browser.version
            try:
                with service(args, root, process_fixture=fixture) as (origin, code):
                    run_recorded(args, browser, origin, code, root, report, ffprobe)
            finally:
                browser.close()
        require(report.get("video", {}).get("actualPixelDimensions") == VIEWPORT
                and [row["id"] for row in report["cases"]] == list(CASE_IDS),
                "Incomplete mobile evidence")
        report["complete"] = True
    except Exception as error:
        # Keep private partial outputs, never record pairing material or
        # giant pasted fixture text in an error receipt. Incomplete is not PASS.
        count = len(report["cases"])
        report["failure"] = dict(category=type(error).__name__,
                                 nextCase=CASE_IDS[count] if count < len(CASE_IDS) else "video-evidence",
                                 verdict="FAILED_OR_PRECONDITION_NOT_MET")
        raise SystemExit("Mobile reading journey incomplete; see private cases.json") from None
    finally:
        (args.out / "cases.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n",
                                             encoding="utf-8")


if __name__ == "__main__":
    main()
