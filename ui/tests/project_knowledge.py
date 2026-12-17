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
    # Ack each frame and retain Chrome's timebase for offline assembly.
    cdp = await context.new_cdp_session(page)
    folder = out / "frames"
    folder.mkdir()
    times = []

    tasks = set()

    async def ack(session_id):
        await cdp.send("Page.screencastFrameAck", {"sessionId": session_id})

    def frame(event):
        seq = len(times)
        (folder / f"{seq:05d}.png").write_bytes(base64.b64decode(event["data"]))
        times.append(event["metadata"]["timestamp"])
        task = asyncio.create_task(ack(event["sessionId"]))
        tasks.add(task)

    cdp.on("Page.screencastFrame", frame)
    await cdp.send("Page.startScreencast", {"format": "png", "maxWidth": 1320, "maxHeight": 900})
    return cdp, folder, times, frame, tasks


def encode_recording(out, folder, times, ffmpeg, ended):
    assert len(times) >= 2, "no real Chromium compositor recording"
    assert times == sorted(times), "Chromium frame timestamps moved backwards"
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


async def record(args, child, assets, cases, errors):
    sent = []
    provenance = {}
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
        cdp, folder, times, frame, tasks = await frame_recorder(context, page, args.out)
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
                    if response["status"] in (403, 409):
                        assert OBJECTIVE not in response["body"], "denial carried an excerpt"
                return await route.fulfill(status=response["status"], headers=headers, body=response["body"])
            except Exception as err:
                errors.append(f"fixture bridge: {type(err).__name__}")
                return await route.abort()

        async def step(name, status=None):
            await page.wait_for_timeout(650)  # a human viewing pause, not a timing test
            filename = f"{len(cases)+1:02d}-{name}.png"
            await page.screenshot(path=args.out / filename, animations="disabled")
            cases.append({
                "case": name, "httpStatus": status, "screenshot": filename,
                "startSecondsApprox": round(action_start - started, 3),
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
                assert OBJECTIVE not in await reply.text(), "denied response carried an excerpt"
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
            await status.scroll_into_view_if_needed()
            await expect(status).to_be_in_viewport()
            await step("empty", 200)

            await locate(403, lambda: search(DENIED_WORD))
            await expect(status).to_contain_text("denied")
            await expect(results).not_to_contain_text(OBJECTIVE)
            await status.scroll_into_view_if_needed()
            await expect(status).to_be_in_viewport()
            await step("wrong-window-denied", 403)

            # Advance the real selected project without notifying this stale WebView.
            # Its existing modal must not accept records at the newer revision.
            advanced = invoke(child, {"op": "advance"})
            assert advanced["revision"] > listed["revision"]
            await dialog.get_by_role("button", name="List records").press("Enter")
            await expect(status).to_contain_text("Project changed")
            await expect(results.locator("li")).to_have_count(0)
            # Use the actual Embedded response captured before interception;
            # the renderer must also show stale status and remove its rows.
            assert sent[-1] == 409
            await expect(status).to_be_in_viewport()
            await step("stale-revision-denied", 409)
            assert sent == [200, 200, 200, 403, 409], "unexpected retry or read"
            assert not errors, errors
        finally:
            ended = time.time()
            cdp.remove_listener("Page.screencastFrame", frame)
            if tasks:
                await asyncio.wait_for(asyncio.gather(*tasks), timeout=8)
            await cdp.send("Page.stopScreencast")
            await context.close()
            await browser.close()
    provenance["capturedFrames"] = encode_recording(args.out, folder, times, args.ffmpeg, ended)
    return provenance


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("bridge", "dist", "chromium", "ffmpeg", "out"):
        parser.add_argument(f"--{name}", required=True, type=lambda p: Path(p).resolve())
    parser.add_argument("--revision", required=True)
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
        "route": "Embedded::handle via test-only stdio bridge",
        "capture": "Chromium compositor CDP frames with observed timestamps",
        "windowsWebView2": False, "providerRun": False, "latencyClaim": False,
        "bridgeSha256": sha256(args.bridge),
        "assetsSha256": {url: hashlib.sha256(data).hexdigest() for url, (data, _) in assets.items()},
        "cases": cases, "pageErrors": errors, "complete": False,
    }
    try:
        with (args.out / "bridge.stderr").open("wb") as err:
            child = subprocess.Popen(
                [args.bridge], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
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
    print("PASS: six recorded Chromium/WASM states through real Linux Embedded responses")


if __name__ == "__main__":
    main()
