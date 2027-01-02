"""Linux Chromium/WASM journey through an actual Embedded fixture.

The browser's private-shaped URL is intercepted; only the transport conversion
is simulated. Rust renders the real assets, and API replies come from the same
private dispatcher as the desktop. This is not Windows/WebView2 evidence.
"""
import argparse
import asyncio
import base64
import hashlib
import json
import re
import select
import subprocess
import time
from pathlib import Path
from urllib.parse import urlsplit

from playwright.async_api import async_playwright, expect


ORIGIN = "https://dreaming.localhost"
API = "/api/v1/project-knowledge"
OBJECTIVE = "Codec inventory: verify UTF-8 readback <strong>literal</strong>"
DENIED_WORD = "denied probe"
PAGING_MARKER = "paging-tail-39"
PAGING_TAIL = f"Pagination fixture {PAGING_MARKER}: Kết quả cuối"
PAGING_HEAD = [f"Pagination fixture row {index:02}" for index in range(1, 33)]
LIMIT_MARKER = "oversize-fixture-marker"
LIMIT_STATUS = "These records or this search exceed the supported limits."
ASSETS = {
    "/": ("index.html", "text/html; charset=utf-8"),
    "/app.css": ("app.css", "text/css; charset=utf-8"),
    "/boot.js": ("boot.js", "text/javascript; charset=utf-8"),
    "/dreaming_web.js": ("dreaming_web.js", "text/javascript; charset=utf-8"),
    "/dreaming_web_bg.wasm": ("dreaming_web_bg.wasm", "application/wasm"),
}
ALLOWED_HEADERS = {
    "x-dreaming-view", "origin", "host", "content-type", "sec-fetch-site",
    "cookie", "authorization", "proxy-authorization",
}


def sha256(path):
    return hashlib.file_digest(path.open("rb"), "sha256").hexdigest()


def invoke(child, message):
    child.stdin.write((json.dumps(message, ensure_ascii=False) + "\n").encode())
    child.stdin.flush()
    assert select.select([child.stdout], [], [], 10)[0], "fixture reply unavailable"
    line = child.stdout.readline()
    assert line, "fixture closed without a reply"
    return json.loads(line)


async def frame_recorder(context, page, out):
    # Real Chromium compositor frames, not screenshots put into a montage.
    # Keep CDP delivery order. Chrome compositor timestamps can arrive out of
    # order; host monotonic receipt times are for video dwell only, not latency.
    cdp = await context.new_cdp_session(page)
    folder = out / "frames"
    folder.mkdir()
    times = []
    compositor_times = []

    tasks = set()

    async def ack(session_id):
        await cdp.send("Page.screencastFrameAck", {"sessionId": session_id})

    def frame(event):
        seq = len(times)
        times.append(time.monotonic())
        compositor_times.append(event["metadata"]["timestamp"])
        (folder / f"{seq:05d}.png").write_bytes(base64.b64decode(event["data"]))
        task = asyncio.create_task(ack(event["sessionId"]))
        tasks.add(task)

    cdp.on("Page.screencastFrame", frame)
    await cdp.send("Page.startScreencast", {"format": "png", "maxWidth": 1320, "maxHeight": 900})
    return cdp, folder, times, compositor_times, frame, tasks


def encode_recording(out, folder, times, ffmpeg, ended):
    assert len(times) >= 2, "no real Chromium compositor recording"
    assert times == sorted(times), "host monotonic receive timestamps moved backwards"
    # Preserve the observed dwell between frames. The final duplicate lets
    # the concat demuxer apply the last duration; no frame is sped up or cut.
    sequence = ["ffconcat version 1.0"]
    for n, start in enumerate(times):
        end = times[n+1] if n+1 < len(times) else max(ended, start + 0.04)
        sequence.extend((f"file '{n:05d}.png'", f"duration {max(end-start, 0.001):.6f}"))
    sequence.append(f"file '{len(times)-1:05d}.png'")
    index = folder / "frames.ffconcat"
    index.write_text("\n".join(sequence) + "\n", encoding="ascii")
    subprocess.run(
        [ffmpeg, "-v", "error", "-nostdin", "-f", "concat", "-safe", "1",
         "-i", index.name, "-fps_mode", "vfr", "-c:v", "libvpx-vp9", "-pix_fmt",
         "yuv420p", "-threads", "2", "-b:v", "0", "-crf", "24", out / "journey.webm"],
        cwd=folder, check=True, timeout=40,
    )
    return len(times)


async def paging_journey(dialog, status, results, query, locate, step, sent, envelopes, child):
    list_records = dialog.get_by_role("button", name="List records", exact=True)
    previous = dialog.get_by_role("button", name="Previous", exact=True)
    next_page = dialog.get_by_role("button", name="Next", exact=True)

    async def visible_range(text):
        rng = results.get_by_text(text, exact=True)
        await expect(rng).to_be_visible()
        await rng.scroll_into_view_if_needed()
        await expect(rng).to_be_in_viewport()

    async def search(term):
        await query.fill(term)
        await query.press("Enter")

    listed = await locate(200, list_records.click)
    assert listed["mode"] == "inventory"
    project = listed["projectId"]
    revision = listed["revision"]
    page1 = listed["result"]
    assert page1["offset"] == 0 and page1["total"] == 33
    assert [row["displayLine"] for row in page1["items"]] == PAGING_HEAD
    assert len({row["sourceId"] for row in page1["items"]}) == 32
    assert PAGING_MARKER not in json.dumps(listed, ensure_ascii=False)
    await expect(results.locator("li")).to_have_count(32)
    await expect(results).not_to_contain_text(PAGING_MARKER)
    await expect(previous).to_be_disabled()
    await expect(next_page).to_be_enabled()
    await visible_range("Showing records 1–32 of 33.")
    await step("page-one-32-of-33", 200)

    matched = await locate(200, lambda: search(PAGING_MARKER))
    assert matched["mode"] == "search" and matched["revision"] == revision
    assert "offset" not in envelopes[-1], "search inherited an inventory offset"
    [tail] = matched["result"]["matches"]
    assert tail["missionId"] == f"sha256:{33:064x}"
    assert tail["line"] == 1 and tail["excerpt"] == PAGING_TAIL
    assert tail["sourceId"] not in {row["sourceId"] for row in page1["items"]}
    await expect(results).to_contain_text(PAGING_TAIL)
    await expect(query).to_be_focused()
    source = results.get_by_text(tail["sourceId"], exact=True)
    await expect(source).to_be_in_viewport(ratio=0.99)
    await step("whole-corpus-search-finds-tail", 200)

    empty = await locate(200, lambda: search("unmatched synthetic text"))
    assert empty["mode"] == "search" and empty["result"]["matches"] == []
    assert "offset" not in envelopes[-1]
    await expect(status).to_contain_text("No visible records contain that exact text.")
    await expect(results.locator("li")).to_have_count(0)
    await status.scroll_into_view_if_needed()
    await expect(status).to_be_in_viewport()
    await step("empty-literal-search", 200)

    returned = await locate(200, list_records.click)
    assert returned == listed
    second = await locate(200, next_page.click)
    assert second["mode"] == "inventory"
    assert (second["projectId"], second["revision"]) == (project, revision)
    page2 = second["result"]
    assert page2["offset"] == 32 and page2["total"] == 33
    assert envelopes[-1]["offset"] == 32 and "query" not in envelopes[-1]
    [row] = page2["items"]
    assert row["displayLine"] == PAGING_TAIL and row["sourceId"] == tail["sourceId"]
    await expect(results.locator("li")).to_have_count(1)
    await expect(results).to_contain_text(PAGING_TAIL)
    await expect(previous).to_be_enabled()
    await expect(next_page).to_be_disabled()
    await visible_range("Showing records 33–33 of 33.")
    await expect(results.get_by_text(PAGING_TAIL, exact=True)).to_be_in_viewport()
    await step("next-page-33-of-33", 200)

    # Hitting Enter on the disabled final Next must not send a new request.
    await next_page.press("Enter")
    await expect(next_page).to_be_disabled()
    await expect(results.locator("li")).to_have_count(1)
    assert sent == [200] * 5, "final Next performed an extra read"

    back = await locate(200, previous.click)
    assert back == listed and envelopes[-1].get("offset", 0) == 0
    await expect(results.locator("li")).to_have_count(32)
    await expect(results).not_to_contain_text(PAGING_MARKER)
    await expect(previous).to_be_disabled()
    await expect(next_page).to_be_enabled()
    await visible_range("Showing records 1–32 of 33.")
    await step("previous-restores-first-page", 200)

    # Controller-only fixture mutation. The app still has the old view pins;
    # the actual Embedded handler must reject its attempted Next read.
    assert invoke(child, {"op": "advance"})["revision"] > revision
    # Read the observed Rust status from the bridge, not Chromium's discarded
    # fetch body. The stale dialog intentionally abandons that response body.
    stale_start = time.monotonic()
    await next_page.press("Enter")
    await expect(status).to_contain_text("Project changed")
    await expect(results.locator("li")).to_have_count(0)
    await status.scroll_into_view_if_needed()
    await expect(status).to_be_in_viewport()
    assert sent[-1] == 409
    await step("stale-page-review-required", 409, began=stale_start)
    assert sent == [200] * 6 + [409], "unexpected retry or read"
    assert all(env["projectId"] == project and env["expectedRevision"] == revision for env in envelopes)
    assert envelopes[-1]["offset"] == 32
    return {
        "scenario": "paging",
        "total": page1["total"],
        "offsets": [page1["offset"], page2["offset"], back["result"]["offset"]],
        "rowsPerPage": [len(page1["items"]), len(page2["items"])],
        "searchScope": "all saved objectives",
        "scope": "Mission objective",
        "revision": revision,
        "sourceId": tail["sourceId"],
    }


async def limit_journey(dialog, status, results, query, step, sent, envelopes, workspace):
    assert len(workspace["missions"]) == 129
    assert any(LIMIT_MARKER in row["objective"] for row in workspace["missions"])
    pages = dialog.get_by_role("group", name="Inventory pages")

    async def refuse(n, case, action):
        began = time.monotonic()
        await action()
        await expect(status).to_have_text(LIMIT_STATUS)
        await expect(status).not_to_contain_text("No visible records")
        await expect(results.locator("li")).to_have_count(0)
        await expect(pages).to_be_hidden()
        await status.scroll_into_view_if_needed()
        await expect(status).to_be_in_viewport()
        assert sent == [422] * n, "expected the actual corpus-limit refusal"
        await step(case, 422, began=began)

    await refuse(1, "oversized-list-refused", dialog.get_by_role("button", name="List records").click)

    async def search():
        await query.fill(LIMIT_MARKER)
        await query.press("Enter")

    await refuse(2, "oversized-search-refused-not-empty", search)
    assert len(envelopes) == 2 and envelopes[0]["offset"] == 0
    assert envelopes[1]["query"] == LIMIT_MARKER and "offset" not in envelopes[1]
    assert all(
        req["projectId"] == workspace["projectId"] and req["expectedRevision"] == workspace["revision"]
        for req in envelopes
    )
    return {"scenario": "oversized", "savedObjectives": 129, "observedLimitStatuses": sent[:]}


async def loading_journey(page, dialog, status, results, query, step, sent, envelopes, ready, release):
    """Delay delivery of one genuine Embedded response; never fabricate a status or body."""
    listed = dialog.get_by_role("button", name="List records", exact=True)
    search = dialog.get_by_role("button", name="Search", exact=True)
    await query.fill("Codec")
    started = time.monotonic()
    await listed.click()
    try:
        await asyncio.wait_for(ready.wait(), timeout=5)
        assert sent == [200] and len(envelopes) == 1 and envelopes[0]["offset"] == 0
        await expect(status).to_have_text("Reading this project's records…")
        await expect(status).to_be_visible()
        await expect(results).to_have_attribute("aria-busy", "true")
        await expect(results.locator("li")).to_have_count(0)
        await expect(listed).to_be_disabled()
        await expect(search).to_be_disabled()
        await expect(query).to_have_attribute("readonly", "true")

        # Send actual mouse/keyboard input despite the aria-disabled guards.
        # Using locator.click() on an aria-disabled control would merely wait.
        await search.scroll_into_view_if_needed()
        box = await search.bounding_box()
        assert box, "no visible Search target for pointer check"
        await page.mouse.click(box["x"] + box["width"] / 2, box["y"] + box["height"] / 2)
        await listed.press("Enter")
        await query.press("Enter")
        await step("reading-single-pending-request", began=started)
        assert sent == [200] and len(envelopes) == 1, "duplicate read while delivery was held"
    finally:
        released = time.monotonic()
        release.set()
    await expect(results.get_by_text(OBJECTIVE, exact=True)).to_be_visible()
    await expect(results.locator("li")).to_have_count(1)
    await expect(results).not_to_have_attribute("aria-busy", "true")
    await expect(listed).to_be_enabled()
    await expect(search).to_be_enabled()
    await expect(query).to_be_editable()
    await step("released-real-inventory-controls-ready", 200, began=released)
    assert sent == [200] and len(envelopes) == 1, "duplicate or replayed read after release"
    return {"scenario": "loading", "transportLatch": "one actual Embedded inventory response",
            "requestsSeen": len(envelopes), "embeddedStatuses": sent[:]}


async def record(args, child, assets, cases, errors):
    sent = []
    envelopes = []
    provenance = {}
    workspace = {}
    ready, release = asyncio.Event(), asyncio.Event()
    async with async_playwright() as pw:
        browser = await pw.chromium.launch(
            executable_path=args.chromium, headless=True, chromium_sandbox=True,
            args=["--disable-background-networking"],
        )
        context = await browser.new_context(
            viewport={"width": 1320, "height": 900},
            service_workers="block",
        )
        page = await context.new_page()
        page.set_default_timeout(8000)
        page.on("pageerror", lambda error: errors.append(type(error).__name__))
        cdp, folder, times, compositor_times, frame, tasks = await frame_recorder(
            context, page, args.out,
        )
        started = time.monotonic()
        action_start = started

        async def bridge(route):
            request = route.request
            path = urlsplit(request.url).path
            if request.url != ORIGIN + path:
                errors.append("unexpected browser destination")
                return await route.abort()
            if path in assets and request.method == "GET":
                data, content_type = assets[path]
                return await route.fulfill(status=200, body=data, content_type=content_type)
            raw = request.post_data or ""
            if (request.method, path) not in [
                ("GET", "/api/v1/workspace"), ("GET", "/api/v1/chat"), ("POST", API),
                # Settings is owned by Controller, not this Embedded fixture.
                # Forward its startup read to the real private bridge, which
                # denies it here. No preference response is faked.
                ("GET", "/api/v1/local-appearance"),
            ]:
                errors.append("unexpected API request")
                return await route.abort()
            try:
                if path == API:
                    envelope = json.loads(raw)
                    envelopes.append(envelope)
                    if envelope.get("query") == DENIED_WORD:
                        assert invoke(child, {"op": "deny_next"}) == {"deny_next": True}
                response = invoke(child, {
                    "op": "request", "method": request.method, "path": path,
                    "headers": {k: v for k, v in (await request.all_headers()).items() if k in ALLOWED_HEADERS},
                    "body": raw,
                })
                assert response["cache_control"] == "no-store"
                headers = {"cache-control": "no-store"}
                if response["content_type"] is not None:
                    headers["content-type"] = response["content_type"]
                if path == API:
                    sent.append(response["status"])
                    if args.loading and len(envelopes) == 1:
                        assert response["status"] == 200
                        ready.set()
                        await asyncio.wait_for(release.wait(), timeout=8)
                    if response["status"] in (403, 409, 422):
                        assert not any(
                            text in response["body"]
                            for text in (OBJECTIVE, PAGING_MARKER, LIMIT_MARKER, "Pagination fixture")
                        ), \
                            "denial carried an excerpt"
                elif path == "/api/v1/workspace" and args.oversized and response["status"] == 200:
                    workspace.clear()
                    workspace.update(json.loads(response["body"]))
                return await route.fulfill(status=response["status"], headers=headers, body=response["body"])
            except Exception as err:
                errors.append(f"fixture bridge: {type(err).__name__}")
                return await route.abort()

        async def step(name, status=None, began=None):
            await page.wait_for_timeout(850 if args.paging or args.oversized else 650)  # viewing pause
            filename = f"{len(cases)+1:02d}-{name}.png"
            await page.screenshot(path=args.out / filename, animations="disabled")
            cases.append({
                "case": name, "httpStatus": status, "screenshot": filename,
                "startSecondsApprox": round((action_start if began is None else began) - started, 3),
                "endSecondsApprox": round(time.monotonic() - started, 3),
            })
            print(f"Observed {name}", flush=True)

        async def locate(name, action):
            nonlocal action_start
            action_start = time.monotonic()
            async with page.expect_response(lambda r: r.url == ORIGIN + API) as observed:
                await action()
            reply = await observed.value
            assert reply.status == name
            if name != 200:
                refused_body = await reply.text()
                assert not any(text in refused_body for text in (OBJECTIVE, PAGING_MARKER)), \
                    "denied response carried an excerpt"
                return None
            return await reply.json()

        try:
            await page.route("**/*", bridge)
            await page.goto(ORIGIN, wait_until="domcontentloaded")
            rail = page.get_by_role("button", name="Project actions", exact=True)
            await expect(rail).to_be_visible()
            await expect(page.locator("#token")).to_have_count(0)
            action_start = time.monotonic()
            await rail.click()
            dialog = page.get_by_role("dialog", name="Project actions")
            await expect(dialog.get_by_role("heading", name="Project knowledge")).to_be_visible()
            status = dialog.locator("#project-knowledge-state")
            results = dialog.locator("#project-knowledge-results")
            query = dialog.get_by_role("searchbox", name="Literal search")
            await expect(status).to_contain_text("Choose List records")
            assert sent == [], "opening dialog must not read knowledge implicitly"
            await step("explicit-open")

            if args.loading:
                provenance = await loading_journey(
                    page, dialog, status, results, query, step, sent, envelopes, ready, release,
                )
            elif args.paging:
                provenance = await paging_journey(
                    dialog, status, results, query, locate, step, sent, envelopes, child,
                )
            elif args.oversized:
                provenance = await limit_journey(
                    dialog, status, results, query, step, sent, envelopes, workspace,
                )
            else:
                listed = await locate(200, dialog.get_by_role("button", name="List records").click)
                assert listed["mode"] == "inventory"
                assert listed["result"]["total"] == 1
                [row] = listed["result"]["items"]
                source = row["sourceId"]
                assert re.fullmatch(r"mission:sha256:[0-9a-f]{64}", source), "unexpected opaque source"
                assert row["displayLine"] == OBJECTIVE
                await expect(results).to_contain_text(OBJECTIVE)
                await expect(results.locator("bdi strong")).to_have_count(0)
                visible_source = results.get_by_text(source, exact=True)
                await expect(visible_source).to_be_in_viewport(ratio=0.99)
                await expect(results).to_contain_text("Mission objective")
                await expect(dialog).to_contain_text(f"Project revision {listed['revision']}")
                provenance = {"scope": "Mission objective", "revision": listed["revision"], "sourceId": source}
                await step("inventory-source", 200)

                async def search(value, keyboard=False):
                    await query.fill(value)
                    if keyboard:
                        await query.press("Enter")
                    else:
                        await dialog.get_by_role("button", name="Search", exact=True).click()

                matched = await locate(200, lambda: search("UTF-8", keyboard=True))
                assert matched["mode"] == "search" and matched["revision"] == listed["revision"]
                [row] = matched["result"]["matches"]
                assert row["sourceId"] == source and row["line"] == 1 and row["excerpt"] == OBJECTIVE
                await expect(results).to_contain_text(OBJECTIVE)
                await expect(results.locator("bdi strong")).to_have_count(0)
                await expect(query).to_be_focused()
                visible_source = results.get_by_text(source, exact=True)
                await expect(visible_source).to_be_in_viewport(ratio=0.99)
                await step("search-source", 200)

                empty = await locate(200, lambda: search("unmatched synthetic text"))
                assert empty["result"]["matches"] == []
                await expect(status).to_contain_text("No visible records contain that exact text.")
                await expect(results).not_to_contain_text(OBJECTIVE)
                await expect(status).to_be_in_viewport()
                await step("empty", 200)

                await locate(403, lambda: search(DENIED_WORD))
                await expect(status).to_contain_text("denied")
                await expect(results).not_to_contain_text(OBJECTIVE)
                await status.scroll_into_view_if_needed()
                await expect(status).to_be_in_viewport()
                await step("wrong-window-denied", 403)

                # A denied dialog stays retired, even if its List control
                # still has keyboard focus. A new explicit open gets a clean
                # scope; it must not replay the denied request or read on open.
                list_button = dialog.get_by_role("button", name="List records", exact=True)
                await expect(list_button).to_be_disabled()
                await list_button.press("Enter")
                await expect(status).to_contain_text("denied")
                assert sent == [200, 200, 200, 403], "retired dialog attempted another read"
                await dialog.get_by_role("button", name="Close project actions").click()
                await expect(dialog).to_have_count(0)
                await expect(rail).to_be_focused()
                await rail.click()
                await expect(status).to_contain_text("Choose List records")
                assert sent == [200, 200, 200, 403], "reopen triggered implicit read"

                # Advance the real selected project without notifying this stale WebView.
                # Its existing modal must not accept records at the newer revision.
                advanced = invoke(child, {"op": "advance"})
                assert advanced["revision"] > listed["revision"]
                outer_scroll = await page.evaluate("[window.scrollX, window.scrollY]")
                await list_button.press("Enter")
                await expect(status).to_contain_text("Project changed")
                await expect(list_button).to_be_focused()
                assert await page.evaluate("[window.scrollX, window.scrollY]") == outer_scroll
                await expect(results.locator("li")).to_have_count(0)
                # Use the actual Embedded response captured before interception;
                # the renderer must also show stale status and remove its rows.
                assert sent[-1] == 409
                await expect(status).to_be_in_viewport()
                await step("stale-revision-denied", 409)
                assert sent == [200, 200, 200, 403, 409], "unexpected retry or read"
            assert not errors, errors
        finally:
            ended = time.monotonic()
            cdp.remove_listener("Page.screencastFrame", frame)
            if tasks:
                await asyncio.wait_for(asyncio.gather(*tasks), timeout=8)
            await cdp.send("Page.stopScreencast")
            await context.close()
            await browser.close()
    provenance["capturedFrames"] = encode_recording(args.out, folder, times, args.ffmpeg, ended)
    provenance["videoCaseTimeOffsetSecondsApprox"] = round(started - times[0], 3)
    provenance["outOfOrderCompositorTimestampPairs"] = sum(
        b < a for a, b in zip(compositor_times, compositor_times[1:])
    )
    return provenance


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("bridge", "dist", "chromium", "ffmpeg", "out"):
        parser.add_argument(f"--{name}", required=True, type=lambda p: Path(p).resolve())
    parser.add_argument("--revision", required=True)
    scenarios = parser.add_mutually_exclusive_group()
    scenarios.add_argument("--paging", action="store_true", help="use 33 persisted objectives")
    scenarios.add_argument("--oversized", action="store_true", help="exercise the 129-record corpus refusal")
    scenarios.add_argument("--loading", action="store_true", help="hold delivery of a genuine inventory reply")
    args = parser.parse_args()
    assert re.fullmatch(r"[0-9a-f]{40}", args.revision), "pass a full candidate revision"
    root = Path(__file__).resolve().parents[2]
    paths = {url: (args.dist / filename, mime) for url, (filename, mime) in ASSETS.items()}
    paths["/brand.png"] = (root / "assets/dreaming-slp/icon-192x192.png", "image/png")
    assets = {url: (path.read_bytes(), mime) for url, (path, mime) in paths.items()}
    args.out.mkdir(parents=True)
    cases, errors = [], []
    receipt = {
        "revision": args.revision, "browser": "headless Chromium",
        "scenario": ("paging" if args.paging else "oversized" if args.oversized else
                     "loading" if args.loading else "single-record"),
        "route": "Embedded::handle via test-only stdio bridge",
        "capture": "Chromium compositor CDP frames in delivery order, host monotonic receive time",
        "windowsWebView2": False, "providerRun": False, "latencyClaim": False,
        "bridgeSha256": sha256(args.bridge),
        "assetsSha256": {url: hashlib.sha256(data).hexdigest() for url, (data, _) in assets.items()},
        "cases": cases, "pageErrors": errors, "complete": False,
    }
    try:
        with (args.out / "bridge.stderr").open("wb") as err:
            child = subprocess.Popen(
                [args.bridge, *(["--paging"] if args.paging else ["--oversized"] if args.oversized else [])],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                stderr=err, cwd=args.out, env={"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8"},
            )
            try:
                receipt["provenance"] = asyncio.run(record(args, child, assets, cases, errors))
            finally:
                child.stdin.close()
                try:
                    assert child.wait(timeout=10) == 0, "bridge exited unexpectedly"
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()
                    raise
                finally:
                    child.stdout.close()
        receipt["complete"] = True
    finally:
        receipt["videoSha256"] = (
            sha256(args.out / "journey.webm") if (args.out / "journey.webm").is_file() else None
        )
        (args.out / "cases.json").write_text(
            json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8",
        )
    print(f"PASS: {len(cases)} recorded Chromium/WASM states through real Linux Embedded responses")


if __name__ == "__main__":
    main()
