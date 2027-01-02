"""Positive-only file activity omission in a real paired Rust/WASM browser.

DREAMING_PROCESS_FIXTURE must name the built, controlled process_loopback
binary containing the file-activity-omission case. No live provider, mock
HTTP, file approval, production data or malformed legacy seed is used.
"""
import hashlib
import json
import os
from collections import Counter
from pathlib import Path
import platform
import re
import subprocess
import tempfile
import time
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from browser import digest, isolated, options, service
from core_journey import record, require, visible


PROMPT = "file-activity-omission"
OMITTED = "src/omitted-row-17.rs"
NATIVE_MARKER = "PRIVATE-OMISSION-NATIVE"
FIRST = "src/" + "β" * 100 + ".rs"
LABEL = "File activity · Some paths omitted"
SUMMARY = "16 reported rows · " + FIRST
SEND = ("POST", "/api/v1/chat/send")
READS = {
    ("GET", path)
    for path in (
        "/", "/index.html", "/favicon.ico", "/app.css", "/boot.js",
        "/brand.png", "/dreaming_web.js", "/dreaming_web_bg.wasm",
        "/api/v1/workspace", "/api/v1/chat", "/api/v1/events",
    )
}


class Requests:
    """Measure real page requests; never intercept, subtract or fake traffic."""

    def __init__(self, page, origin):
        self.page = page
        self.origin = urlsplit(origin)
        self.entries = []
        self.pending = Counter()
        page.on("request", self.started)
        page.on("requestfinished", self.finished)
        page.on("requestfailed", self.finished)

    def entry(self, request):
        url = urlsplit(request.url)
        if url.scheme not in ("http", "https"):
            return None
        if (url.scheme, url.netloc) != (self.origin.scheme, self.origin.netloc):
            return request.method, "<non-fixture-origin>"
        return request.method, url.path + ("?<query>" if url.query else "")

    def started(self, request):
        entry = self.entry(request)
        if entry is not None:
            self.entries.append(entry)
            # An already-open SSE stream is not a pending finite response.
            # Its creation/reconnect is still recorded, including in no-I/O windows.
            if entry != ("GET", "/api/v1/events"):
                self.pending[entry] += 1

    def finished(self, request):
        entry = self.entry(request)
        if entry in self.pending:
            self.pending[entry] -= 1
            if self.pending[entry] == 0:
                del self.pending[entry]

    def wait_quiet(self):
        # The app polls active turns every 300 ms. Require a natural quiet
        # interval after completion, with a finite deadline and no pending
        # finite requests. This is synchronization, not a measured latency.
        end = time.monotonic() + 8
        count, stable = len(self.entries), None
        while time.monotonic() < end:
            now = time.monotonic()
            if self.pending or len(self.entries) != count:
                count, stable = len(self.entries), None
            elif stable is None:
                stable = now
            elif now - stable >= 0.5:
                return count
            self.page.wait_for_timeout(25)
        raise AssertionError("No naturally quiet settled request window")

    def assert_quiet(self, begin):
        # Observe an entire second bounded window including the action,
        # not an estimated background rate or a subtracted baseline.
        self.page.wait_for_timeout(500)
        require(not self.entries[begin:] and not self.pending,
                "Presentation initiated traffic or the quiet window was disturbed: "
                + repr(self.entries[begin:]))

    def assert_allowed(self, begin=0, sends=0):
        entries = self.entries[begin:]
        require(entries.count(SEND) == sends, "Wrong number of Send requests")
        require(all(entry in READS or entry == SEND for entry in entries),
                "Unexpected page request: " + repr(entries))


def project_snapshot(project):
    """Only this disposable project, including its .git state, never test home."""
    entries = {}
    for folder, dirs, files in os.walk(project, followlinks=False):
        for name in sorted(dirs + files):
            path = Path(folder) / name
            require(not path.is_symlink(), "Unexpected symlink in disposable Git project")
            key = path.relative_to(project).as_posix()
            if path.is_dir():
                entries[key] = ("dir",)
            else:
                require(path.is_file(), "Unexpected fixture file type")
                entries[key] = ("file", path.stat().st_mode, digest(path))
    return entries


def check(page, origin, case, project, original):
    ledger = Requests(page, origin)
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
    page.keyboard.press("Alt+c")
    page.locator("#chat-provider").select_option("codex")
    page.locator("#chat-model").fill("fixture")
    page.locator("#message").fill(PROMPT)
    send = page.get_by_role("button", name="Send message", exact=True)
    expect(send).to_be_enabled()
    ledger.wait_quiet()
    ledger.assert_allowed()

    begin = len(ledger.entries)
    with page.expect_response(lambda r: r.request.method == SEND[0]
                              and urlsplit(r.url).path == SEND[1]) as result:
        send.click()
    response = result.value
    require(response.status == 200, "Real Send was not admitted")
    body = response.request.post_data_json
    require(body["prompt"] == PROMPT and body["provider"] == "codex"
            and body["model"] == "fixture" and body.get("mode", "read-only") == "read-only"
            and not body.get("threadId") and not body.get("profile")
            and not body.get("routerInstanceId") and "expectedEditV1" not in body,
            "Send was not the fresh, ungranted controlled turn")

    history = page.locator("#chat-history")
    status = page.locator(".chat-state .status")
    row = history.locator("details.tool")
    summary = row.locator(":scope > summary")
    raw_code = row.locator(":scope > code")
    expected_rows = [
        {"path": path, "kind": {"type": "add"}, "diff": "+fixture"}
        for path in [FIRST] + [f"src/retained-{n:02}.rs" for n in range(2, 17)]
    ]

    def summary_visible():
        expect(row).to_have_count(1)
        expect(summary.locator("strong")).to_have_text(LABEL)
        require(len(SUMMARY) > 96, "Fixture must exercise the summary clipping boundary")
        expect(summary.locator("bdi")).to_have_text(SUMMARY[:96] + "…")
        require(summary.locator("bdi").text_content() == SUMMARY[:96] + "…",
                "Summary clipping differs from the exact 96 Unicode scalars")
        summary.scroll_into_view_if_needed()
        visible(summary)

    def settled():
        expect(status).to_have_text("completed")
        expect(history.locator(".answer p")).to_have_text(["OK 字"])
        expect(page.locator(".approval")).to_have_count(0)
        summary_visible()
        require(OMITTED not in history.text_content() and NATIVE_MARKER not in history.text_content(),
                "Omitted path or native marker reached the transcript")

    def readback():
        # Deliberate independent full owner read outside the UI's no-I/O
        # windows. This APIRequestContext GET is never counted as a UI action.
        reply = page.context.request.get(origin + "/api/v1/chat")
        require(reply.status == 200 and reply.headers.get("cache-control") == "no-store",
                "No authenticated no-store owner readback")
        wire = reply.text()
        require(OMITTED not in wire and NATIVE_MARKER not in wire,
                "Omitted path or native metadata escaped the projector")
        data = reply.json()
        require(data["workspaceWriteAvailable"] is False, "Unexpected write grant")
        thread, = data["threads"]
        require(thread["status"] == "completed" and thread["mode"] == "read-only"
                and thread["approval"] is None and thread["provider"] == "codex"
                and thread["model"] == "fixture", "Unexpected settled thread state")
        require([m["text"] for m in thread["messages"] if m["role"] == "user"] == [PROMPT],
                "Fixture turn was duplicated or replaced")
        raw, = [m["text"] for m in thread["messages"] if m["role"] == "tool"]
        event, separator, payload = raw.partition(" ")
        require(event == "item/completed" and separator == " " and
                len(raw.encode("utf-8")) <= 16384, "Wrong bounded provider observation")
        def unique_fields(pairs):
            result = dict(pairs)
            require(len(result) == len(pairs), "Duplicate field in actual file activity readback")
            return result

        projected = json.loads(payload, object_pairs_hook=unique_fields)
        require(projected.get("omitted") is True and
                projected == {"type": "fileChange", "status": "completed",
                              "changes": expected_rows, "omitted": True},
                "Wrong exact retained-row projection or unexpected fields")
        return data["projectId"], thread, raw

    def unchanged():
        require(project_snapshot(project) == original, "Disposable project contents or Git state changed")

    settled()
    ledger.wait_quiet()
    ledger.assert_allowed(begin, sends=1)
    ledger.assert_allowed(sends=1)
    project_id, thread, raw = readback()
    raw_digest = hashlib.sha256(raw.encode("utf-8")).hexdigest()
    require(row.get_attribute("open") is None, "Activity should initially be collapsed")
    expect(raw_code).not_to_be_visible()
    unchanged()
    case("file-activity-omission-summary", "Send one inert 17-row file activity fixture",
         "Actual readback contains 16 ordered rows and omitted=true; visible summary retains count and warning "
         "before Unicode ellipsis; excluded row and native marker absent",
         reportedRows=16, rawSha256=raw_digest, explicitSends=1, approval=0)

    quiet = ledger.wait_quiet()
    summary.click()
    expect(row).to_have_attribute("open", "")
    visible(raw_code)
    expect(raw_code).to_have_attribute("aria-label", LABEL)
    require(raw_code.text_content() == raw, "Expanded raw activity differs from authenticated readback")
    ledger.assert_quiet(quiet)
    unchanged()
    case("file-activity-omission-expand", "Click the real retained activity disclosure",
         "Full original escaped activity is accessible; no page request in the bounded quiet window",
         rawSha256=raw_digest, presentationRequests=0)

    quiet = ledger.wait_quiet()
    summary.scroll_into_view_if_needed()
    summary.click()
    expect(raw_code).not_to_be_visible()
    require(row.get_attribute("open") is None, "Activity did not collapse")
    summary_visible()
    ledger.assert_quiet(quiet)
    unchanged()
    case("file-activity-omission-collapse", "Click the real activity summary again",
         "Disclosure collapses; count and omission warning remain; no page request in the bounded quiet window",
         presentationRequests=0)

    # Reload may legitimately read the app assets, workspace, chat and SSE.
    # Require actual authentication/readback, not no-I/O for navigation.
    reload_begin = ledger.wait_quiet()
    page.reload(wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
    chat = page.locator("#chat-list .row").filter(has_text=PROMPT)
    expect(chat).to_have_count(1)
    chat.click()
    settled()
    ledger.wait_quiet()
    ledger.assert_allowed(reload_begin)
    require(any(entry == ("GET", "/api/v1/chat") for entry in ledger.entries[reload_begin:]),
            "Reopening did not read real chat history")
    require(readback() == (project_id, thread, raw), "Persisted conversation or raw activity changed")
    require(row.get_attribute("open") is None, "Reloaded disclosure not initially collapsed")
    expect(raw_code).not_to_be_visible()
    quiet = ledger.wait_quiet()
    summary.click()
    expect(row).to_have_attribute("open", "")
    visible(raw_code)
    expect(raw_code).to_have_attribute("aria-label", LABEL)
    require(raw_code.text_content() == raw, "Reopened expanded receipt lost raw bytes")
    ledger.assert_quiet(quiet)
    ledger.assert_allowed(sends=1)
    unchanged()
    case("file-activity-omission-reopen", "Reload, select the saved conversation and expand the disclosure",
         "Same stored completed turn and raw activity; same clipped count/warning; expected reload reads only, "
         "no replay, no presentation request after reopen",
         rawSha256=raw_digest, explicitSends=1, presentationRequests=0,
         reloadChatReads=sum(entry == ("GET", "/api/v1/chat") for entry in ledger.entries[reload_begin:]))


def main():
    args = options()
    require(re.fullmatch("[0-9a-f]{40}", args.revision), "Use a full revision")
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    require(fixture.stem.replace("-", "_").startswith("process_loopback_"),
            "Use cargo's controlled process_loopback test binary")
    report = dict(candidate=args.revision, profile=args.profile, platform=platform.platform(),
                  mode="Real paired Chromium, Rust/WASM and inert controlled stdio; positive-only, no live provider",
                  scope="File activity retained count, omission warning, Unicode clipping, disclosure and reopen",
                  negativeLegacy="NOT_RUN: no authorized raw legacy seed or mock response",
                  server=digest(args.server), fixture=digest(fixture), driver=digest(Path(__file__)),
                  assets={name: digest(args.dist / name) for name in
                          ("index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm")},
                  cases=[], complete=False)
    with tempfile.TemporaryDirectory(prefix="dreaming-file-omission-") as folder, sync_playwright() as pw:
        root = Path(folder)
        project = root / "Dreaming demo β"
        (project / "src").mkdir(parents=True)
        (project / "src" / "lib.rs").write_text("pub fn sample() {}\n", encoding="utf-8")
        for command in (["init", "-q"], ["add", "src/lib.rs"], ["commit", "-qm", "Start"]):
            subprocess.run(["git", "-c", "user.email=test@example.invalid", "-c", "user.name=Test", *command],
                           cwd=project, env=isolated(root), check=True)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        report["browser"] = browser.version
        try:
            with service(args, root, process_fixture=fixture) as (origin, token):
                original = project_snapshot(project)
                record(args, browser, origin, token, root, report,
                       lambda page, url, case: check(page, url, case, project, original))
            report["complete"] = True
        finally:
            browser.close()
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
