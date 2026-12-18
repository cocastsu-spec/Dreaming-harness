"""L1-034: a static preparation guide, not a diagnostic or submission path.

Exercise the real Rust/WASM UI through an existing private Embedded fixture
with a simulated desktop converter. Windows/WebView2 is NOT_RUN.
"""
import argparse
import json
import queue
import subprocess
import tempfile
import threading
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated
from fork_draft import ALLOW, ASSETS, ORIGIN, command


GUIDE = "#bug-report-guide"
BRAND = Path(__file__).resolve().parents[2] / "assets/dreaming-slp/icon-192x192.png"
API = {"/api/v1/chat", "/api/v1/workspace", "/api/v1/local-appearance"}
PRIVATE_FIXTURE = (
    "Source draft fixture", "DO_NOT_COPY_DIRECTORY_TOOL",
    "provider-session-must-not-be-reused", "Fixture project",
)


def settings(page):
    launcher = page.locator("#app-settings-open")
    if not launcher.is_visible():
        page.locator("#toggle-nav").click()
    launcher.click()
    expect(page.get_by_role("dialog", name="Settings")).to_be_visible()
    expect(page.locator("#settings-close")).to_be_focused()


def desktop(args, browser, width, video=None):
    assets = {path: ((args.dist / file).read_bytes(), mime) for path, (file, mime) in ASSETS.items()}
    assets["/brand.png"] = (BRAND.read_bytes(), "image/png")
    with subprocess.Popen(
        [str(args.bridge.resolve(strict=True))],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        env={"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8"},
    ) as child:
        activity = []
        disallowed = []
        page_errors = []
        observed_saved_fixture = []
        opts = {} if video is None else {
            "record_video_dir": str(video.parent / "raw"),
            "record_video_size": {"width": width, "height": 830},
        }
        context = browser.new_context(
            viewport={"width": width, "height": 620 if width == 320 else 830},
            service_workers="block",
            reduced_motion="reduce",
            forced_colors="active" if width == 320 else "none",
            **opts,
        )
        page = context.new_page()
        recording = page.video

        def forward(route):
            req = route.request
            parsed = urlsplit(req.url)
            path = parsed.path
            if req.method != "GET" or req.url != ORIGIN + path:
                disallowed.append("unexpected method or destination")
                return route.abort()
            if path in assets:
                payload, mime = assets[path]
                return route.fulfill(body=payload, content_type=mime)
            if path not in API:
                disallowed.append("unexpected API")
                return route.abort()
            headers = {k: v for k, v in req.all_headers().items() if k in ALLOW}
            answer = command(child, {
                "op": "request", "method": "GET", "path": path,
                "headers": headers, "body": "",
            })
            if path == "/api/v1/chat" and answer["status"] == 200:
                observed_saved_fixture.append(PRIVATE_FIXTURE[1] in answer["body"])
            return route.fulfill(status=answer["status"], body=answer["body"],
                                 content_type=answer["type"] or "application/json")

        def pause(duration=3000):
            if recording is not None:
                page.wait_for_timeout(duration)

        try:
            page.on("pageerror", lambda error: page_errors.append(type(error).__name__))
            page.route("**/*", forward)
            page.goto(ORIGIN, wait_until="domcontentloaded")
            expect(page.locator("#chat-list").get_by_role(
                "button", name=PRIVATE_FIXTURE[0], exact=True, include_hidden=True,
            )).to_have_count(1)
            settings(page)
            assert any(observed_saved_fixture), "the private saved-chat canary never reached this fixture"
            guide = page.locator(GUIDE)
            if args.expect_baseline_red:
                expect(guide).to_have_count(0)
                assert not disallowed and not page_errors
                return {"width": width, "result": "EXPECTED_RED"}

            # Only measure after the existing Settings dialog is already open.
            page.on("request", lambda req: activity.append(req.method))
            summary = guide.locator("summary")
            expect(summary).to_have_text("Prepare a bug report")
            expect(guide).not_to_have_attribute("open", "")
            pause(1700)
            summary.click()
            expect(guide).to_have_attribute("open", "")
            expect(guide).to_contain_text("Preparation guide only.")
            expect(guide).to_contain_text("Nothing is collected, saved or sent.")
            expect(guide.locator("code")).to_have_text(args.ui_version)
            expect(guide).to_contain_text("Compiled Dreaming UI crate version:")
            expect(guide).to_contain_text("with private details removed")
            expect(guide).to_contain_text("pairing codes")
            for marker in PRIVATE_FIXTURE:
                expect(guide).not_to_contain_text(marker)
            expect(guide.locator("form,input,button,textarea,a,[contenteditable],[data-action],[download]")).to_have_count(0)
            assert guide.locator("code").evaluate("el => getComputedStyle(el).userSelect !== 'none'")
            assert page.locator(".settings-scroll").evaluate("el => el.scrollWidth <= el.clientWidth + 1")
            pause()

            # Reopen Settings to start from actual initial focus. Walk by Tab,
            # not by DOM focus or synthetic activation, then use Enter.
            page.keyboard.press("Escape")
            expect(guide).to_have_count(0)
            settings(page)
            for _ in range(24):
                page.keyboard.press("Tab")
                if summary.evaluate("el => el === el.ownerDocument.activeElement"):
                    break
            expect(summary).to_be_focused()
            page.keyboard.press("Enter")
            expect(guide).to_have_attribute("open", "")
            expect(summary).to_be_focused()
            guide.locator("code").scroll_into_view_if_needed()
            expect(guide.locator("code")).to_be_in_viewport()
            pause()
            page.keyboard.press("Escape")
            expect(guide).to_have_count(0)
            pause(1300)

            witness = command(child, {"op": "inspect"})
            assert witness["databaseBytesUnchanged"] and witness["providerWitness"] is None
            assert not activity and not page_errors and not disallowed, (activity, page_errors, disallowed)
            return {"width": width, "result": "PASS", "httpAfterSettingsOpen": 0, "fixturePrivateText": False}
        finally:
            context.close()
            if recording is not None:
                recording.save_as(video)
                recording.delete()
            child.stdin.close()
            try:
                assert child.wait(timeout=10) == 0
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
                raise


def paired_browser(args, browser):
    # A different, ephemeral true loopback origin. Do not record or print its
    # one-use code, response contents, or paths. No Git or provider fixture.
    with tempfile.TemporaryDirectory(prefix="dreaming-support-read-only-") as work:
        root = Path(work)
        project = root / "Support-only fixture"
        project.mkdir()
        with subprocess.Popen(
            [str(args.server.resolve(strict=True)), str(root / "data"), str(project),
             str(args.dist.resolve(strict=True))],
            cwd=root, env=isolated(root), stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        ) as server:
            line = queue.Queue()
            threading.Thread(target=lambda: line.put(server.stdout.readline()), daemon=True).start()
            try:
                try:
                    startup = json.loads(line.get(timeout=10))
                    url = urlsplit(startup["url"])
                    assert url.scheme == "http" and url.hostname == "127.0.0.1" and url.port
                    assert not (url.username or url.password or url.query or url.fragment)
                except Exception:
                    raise AssertionError("Safe loopback fixture startup unavailable") from None
                page = browser.new_page(viewport={"width": 1120, "height": 830})
                try:
                    connect(page, startup["url"], startup["token"])
                    settings(page)
                    expect(page.get_by_role("dialog", name="Settings")).to_contain_text(
                        "These choices apply to this browser only."
                    )
                    expect(page.locator(GUIDE)).to_have_count(0)
                finally:
                    page.close()
            finally:
                if server.poll() is None:
                    server.terminate()
                    try:
                        server.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        server.kill()
                        server.wait()
    return "actual paired web Settings does not show desktop guide"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("bridge", "server", "dist", "chromium", "out"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--ui-version", required=True)
    parser.add_argument("--expect-baseline-red", action="store_true")
    parser.add_argument("--video", type=Path)
    args = parser.parse_args()
    assert args.video is None or not args.expect_baseline_red
    if args.video is not None:
        args.video.parent.mkdir(parents=True, exist_ok=True)
    with sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path=str(args.chromium), headless=True,
                                    chromium_sandbox=True, args=["--disable-background-networking"])
        try:
            cases = [desktop(args, browser, 1120, args.video), desktop(args, browser, 320)]
            absent = paired_browser(args, browser)
            version = browser.version
        finally:
            browser.close()
    report = {
        "scope": "sandboxed Linux Chromium/WASM + actual Embedded, private converter simulated; Windows NOT_RUN",
        "browserVersion": version,
        "cases": cases,
        "pairedBrowser": absent,
        "assetDigests": {file: digest(args.dist / file) for file, _ in ASSETS.values()},
        "embeddedFixture": digest(args.bridge),
        "loopbackFixture": digest(args.server),
        "video": args.video.name if args.video is not None else "VIDEO_NOT_RUN",
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(report))


if __name__ == "__main__":
    main()
