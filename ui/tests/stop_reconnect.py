"""Real paired Stop/readback race, using a fixed local stdio actor.

DREAMING_PROCESS_FIXTURE selects Cargo's process_loopback test executable.
DREAMING_STOP_RECONNECT_BASELINE=1 records the known RED (exit 1). Any other
mismatch is a failed oracle; no fabricated server replies are used.
"""
import json
import os
from pathlib import Path
import re
import tempfile
from time import monotonic

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service

DRAFT = "Một bản nháp β\nKeep unsent."
SELECTION = [2, 9, "backward"]
READ = "/api/v1/chat"
SEND = "/api/v1/chat/send"
STOP = "/api/v1/chat/interrupt"
CHECKING = "Checking Stop status…"


def require(ok, reason):
    if not ok:
        raise AssertionError(reason)


def until(page, predicate, reason, seconds=4):
    due = monotonic() + seconds
    while not predicate():
        require(monotonic() < due, reason)
        page.wait_for_timeout(12)


def start(page, provider, prompt):
    page.keyboard.press("Alt+c")
    page.locator("#chat-provider").select_option(provider)
    page.locator("#chat-model").fill("fixture")
    page.locator("#message").fill(prompt)
    page.get_by_role("button", name="Send message", exact=True).click()


def witness(page, origin, prompt):
    response = page.context.request.get(origin + READ, timeout=4000)
    require(response.ok, "Authenticated fixture read failed")
    snapshot = response.json()
    rows = [t for t in snapshot["threads"] if any(
        m["role"] == "user" and m["text"] == prompt for m in t["messages"])]
    require(len(rows) == 1, "Fixture must expose exactly one matching turn")
    row = rows[0]
    identity = {k: v for k, v in (("projectId", snapshot["projectId"]),
                                    ("threadId", row["id"]), ("turnId", row["turnId"]))}
    require(all(identity.values()), "Missing project, thread or exact turn")
    count = sum(m["text"] == "Interrupt requested." for m in row["messages"])
    return identity, row["status"], row["stopping"], count


def exercise(page, origin, mark, scenario):
    switched = scenario == "changed-view"
    clicked = scenario != "no-click"
    if switched:
        start(page, "claude", "Other local fixture chat")
        expect(page.locator(".chat-state .status")).to_have_text("completed")
    start(page, "codex", "stop-confirmed")
    status = page.locator(".chat-state .status")
    stop = page.get_by_role("button", name="Stop turn", exact=True)
    alert = page.locator("#chat-error")
    feedback = page.locator("#chat-pending")
    refresh = alert.get_by_role("button", name="Refresh chats", exact=True)
    draft = page.locator("#message")
    expect(page.locator(".answer p").last).to_have_text("Before Stop")
    expect(status).to_have_text("running")
    expect(stop).to_be_enabled()
    target, state, stopping, receipts = witness(page, origin, "stop-confirmed")
    require((state, stopping, receipts) == ("running", False, 0), "Fixture is not running")
    draft.fill(DRAFT)
    draft.evaluate("(e, range) => e.setSelectionRange(...range)", SELECTION)

    def check_draft():
        expect(draft).to_have_value(DRAFT)
        require(draft.evaluate("e=>[e.selectionStart,e.selectionEnd,e.selectionDirection]") == SELECTION,
                "Changed unsent draft selection")

    reads, posts, dropped, release = [], [], [], []
    holding = False

    def on_post(request):
        if request.method == "POST" and request.url.startswith(origin + "/"):
            posts.append(request.url.removeprefix(origin))

    def stop_route(route):
        nonlocal holding
        if route.request.method != "POST" or dropped:
            route.continue_()
            return
        require(route.request.post_data_json == target, "Wrong Stop identity")
        # A request-stage abort never forwards bytes to the Rust host.
        # The renderer sees a transport failure, not proof of non-delivery.
        dropped.append(True)
        # Existing polls are not caused by Stop; hold only the subsequent reads.
        holding = True
        route.abort()

    def read_route(route):
        if route.request.method == "GET" and holding:
            reads.append(route)
        else:
            route.continue_()

    page.on("request", on_post)
    page.route(origin + STOP, stop_route)
    page.route(origin + READ, read_route)

    def allow(n):
        reads[n].continue_()
        release.append(n)

    def read_exact(n):
        with page.expect_response(lambda r: r.url == origin + READ and r.request.method == "GET") as result:
            allow(n)
        response = result.value
        require(response.status == 200, "Held read did not settle with real 200")
        data = response.json()
        rows = [row for row in data["threads"] if row["id"] == target["threadId"]]
        require(data["projectId"] == target["projectId"] and len(rows) == 1
                and rows[0]["turnId"] == target["turnId"]
                and rows[0]["status"] == "running" and not rows[0]["stopping"],
                "Held GET did not observe the exact still-running, not-stopping turn")

    try:
        stop.click()
        expect(alert).to_contain_text("Stop not confirmed")
        expect(stop).to_be_disabled()
        expect(status).to_have_text("running")
        require(dropped == [True] and posts == [STOP], "Did not lose exactly one Stop")
        require(witness(page, origin, "stop-confirmed") == (target, "running", False, 0),
                "Undelivered Stop should not change actual host state")
        check_draft()
        until(page, lambda: len(reads) == 1, "No genuine automatic status GET after lost Stop")
        mark("ambiguous", "Lost Stop; the last observed turn is running, not cancelled.",
             True, {"postedStops": len(posts), "heldRead": True})

        if clicked:
            refresh.click()
            # Multiple trusted activations of the same explicit read coalesce.
            if refresh.count() and refresh.is_enabled():
                refresh.click()
        queued = feedback.count() == 1 and CHECKING in feedback.inner_text()
        if queued:
            expect(refresh).to_be_focused()
        expect(stop).to_be_disabled()
        require(len(reads) == 1 and posts == [STOP], "Refresh overlapped the active GET or posted")
        check_draft()
        mark("while-reading", "Select Refresh chats while the actual automatic GET is held." if clicked
             else "Do not click Refresh while the automatic GET is held.",
             queued == clicked, {"checkingVisible": queued, "inFlightGet": 1, "postedStops": len(posts)})

        if switched:
            selected = page.locator('#chat-list button[aria-current="true"]')
            peer = page.locator('#chat-list button[title="Other local fixture chat"]')
            expect(peer).to_be_visible()
            original = selected.get_attribute("id")
            require(original is not None, "No selected chat identity")
            peer.click()
            expect(status).to_have_text("completed")
            expect(feedback).not_to_contain_text(CHECKING)
            expect(alert).not_to_contain_text("Stop not confirmed")
            page.locator("#" + original).click()
            expect(status).to_have_text("running")
            expect(stop).to_be_disabled()
            expect(feedback).not_to_contain_text(CHECKING)
            check_draft()

        draft.focus()
        expect(draft).to_be_focused()
        read_exact(0)
        until(page, lambda: len(reads) >= 2, "No next scoped GET following the held GET")
        require(len(reads) == 2, "Unexpected overlapping GETs")
        expect(stop).to_be_disabled()
        expect(status).to_have_text("running")
        check_draft()
        expect(draft).to_be_focused()
        # Pass the second, independent GET unchanged. Track the next polling
        # tick too if still locked, then release it in cleanup.
        read_exact(1)
        until(page, lambda: stop.is_enabled() or len(reads) >= 3,
              "No settled second status read or next timer")
        unlocked = stop.is_enabled()
        require(posts == [STOP], "Unexpected Stop replay or other mutation")
        require(witness(page, origin, "stop-confirmed") == (target, "running", False, 0),
                "Refresh changed host state or viewed the wrong turn")
        check_draft()
        expect(draft).to_be_focused()
        mark("after-read", "Read the real host; check whether this view may re-enable Stop.",
             unlocked == (clicked and not switched), {
                 "stopEnabled": unlocked, "viewChanged": switched, "clickedRefresh": clicked,
                 "twoValidAuthenticatedGets": True, "state": "running", "postedStops": len(posts)})
        require((clicked and not switched) or not unlocked,
                "Passive read or retired view intent unlocked Stop")
    finally:
        holding = False
        for n in range(len(reads)):
            if n not in release:
                allow(n)
        page.unroute(origin + READ, read_route)
        page.unroute(origin + STOP, stop_route)

    # If the same-view coalescing failed, verify the existing manual recovery
    # still works. In the switched case only this new intent may unlock.
    if not unlocked:
        expect(alert).to_contain_text("Stop not confirmed")
        expect(stop).to_be_disabled()
        refresh.click()
        expect(stop).to_be_enabled()
    require(posts == [STOP], "Readback replayed Stop")
    check_draft()
    stop.click()
    expect(status).to_have_text("interrupted")
    expect(stop).to_have_count(0)
    expect(alert).to_be_empty()
    check_draft()
    require(witness(page, origin, "stop-confirmed") == (target, "interrupted", False, 1),
            "Final user Stop outcome is not the exact host-confirmed turn")
    require(posts == [STOP, STOP], "Only one deliberate cleanup Stop is allowed")
    mark("explicit-stop", "Click Stop again deliberately; the host confirms actual interruption.",
         True, {"state": "interrupted", "hostStopReceipts": 1, "postedStops": len(posts)})
    return {"scenario": scenario,
            "checkingVisible": queued, "unlockedWithHeldRefresh": unlocked,
            "postCountBeforeDeliberateStop": 1, "hostStopReceiptsAfterDeliberateStop": 1,
            "draftAndBackwardSelectionPreserved": True}


def run(args):
    require(bool(re.fullmatch(r"[0-9a-f]{40}", args.revision)), "Full commit hash required")
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    require(fixture.stem.replace("-", "_").startswith("process_loopback_"), "Expected process_loopback")
    baseline = os.getenv("DREAMING_STOP_RECONNECT_BASELINE") == "1"
    report = dict(revision=args.revision, profile=args.profile, status="INCOMPLETE",
                  driver=digest(Path(__file__)), server=digest(args.server), fixture=digest(fixture),
                  assets={p.name: digest(p) for p in sorted(args.dist.iterdir()) if p.is_file()},
                  scope="Paired Chromium + release WASM + actual Rust host + synthetic stdio child; "
                        "no shell, native WebView, external model or performance claim",
                  cases=[], journeys=[])
    report_path = args.out / "cases.json"
    with tempfile.TemporaryDirectory(prefix="stop-reconnect-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                     chromium_sandbox=True, args=["--disable-background-networking"],
                                     env=isolated(root))
        report["browser"] = browser.version
        try:
            for label in ("same-view", "no-click", "changed-view"):
                area = root / label
                area.mkdir()
                with service(args, area, process_fixture=fixture) as (origin, token):
                    # Pair off-camera and use the cookie only in memory.
                    auth = browser.new_page()
                    connect(auth, origin, token)
                    viewport = {"width": 1370, "height": 900}
                    video = {} if os.getenv("DREAMING_STOP_RECONNECT_RECORD") != "1" else {
                        "record_video_dir": area / "video", "record_video_size": viewport}
                    context = browser.new_context(viewport=viewport, reduced_motion="reduce", **video)
                    context.add_cookies(auth.context.cookies(origin + READ))
                    auth.close()
                    page = context.new_page()
                    errors = []
                    page.on("pageerror", lambda error: errors.append(error.name))
                    page.set_default_timeout(5000)
                    zero = monotonic()

                    def mark(key, step, passed, observed):
                        report["cases"].append({"journey": label, "id": key, "step": step,
                                                "verdict": "PASS" if passed else "FAIL",
                                                "observed": observed,
                                                "videoSeconds": round(monotonic() - zero, 2) if video else None})
                        # Keep the active readback/transport race identical
                        # when recording. Pause only after the final receipt.
                        if video and key == "explicit-stop":
                            page.wait_for_timeout(400)

                    try:
                        page.goto(origin, wait_until="domcontentloaded")
                        expect(page.locator("#project-nav")).to_be_visible()
                        require(page.locator("#token").count() == 0, "Pairing visible in journey")
                        result = exercise(page, origin, mark, label)
                        require(not errors, "Renderer exception")
                        report["journeys"].append(result)
                    finally:
                        context.close()
                        if page.video:
                            clip = args.out / (label + ".webm")
                            page.video.save_as(clip)
                            report.setdefault("videos", []).append({"file": clip.name, "sha256": digest(clip)})
            actual = [(o["checkingVisible"], o["unlockedWithHeldRefresh"]) for o in report["journeys"]]
            report["status"] = ("PASS" if actual == [(True, True), (False, False), (True, False)] else
                                "EXPECTED_RED" if baseline and actual == [(False, False)] * 3 else
                                "FAIL")
        finally:
            browser.close()
            report_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return 0 if report["status"] == "PASS" and not baseline else 1


if __name__ == "__main__":
    try:
        raise SystemExit(run(options()))
    except Exception as failure:
        import traceback
        lines = [f.lineno for f in traceback.extract_tb(failure.__traceback__) if f.filename == __file__]
        print("Incomplete stop reconnect test:", type(failure).__name__, lines)
        raise SystemExit(2) from None
