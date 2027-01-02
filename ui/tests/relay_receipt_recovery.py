"""Real paired host + local stdio fixture. One injected read failure; no live accounts."""
import hashlib
import json
import tempfile
import time
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from paired_relay import provider


def exercise(browser, root, args):
    fixture = provider("supervisor")
    with service(args, root, process_fixture=fixture) as (origin, token):
        # Only fixture preparation may write. Exercise uses another page with
        # the same disposable pairing so no setup events pollute its counters.
        seed = browser.new_context()
        page = seed.new_page()
        connect(page, origin, token)
        api = seed.request
        def read():
            rsp = api.get(origin + "/api/v1/chat")
            assert rsp.ok, rsp.status
            return rsp.json()
        project = read()["projectId"]
        def post(path, **fields):
            url = origin + "/api/v1/" + path
            rsp = api.post(url, headers={"Origin": origin}, data={"projectId": project, **fields})
            assert rsp.ok, (path, rsp.status, rsp.text()[:350])
            return rsp.json()
        def wait_state(match):
            deadline = time.monotonic() + 20
            while time.monotonic() < deadline:
                data = read()
                if match(data):
                    return data
                time.sleep(.08)
            raise AssertionError("Fixture did not settle")
        ids = []
        for runtime in ["codex", "claude"]:
            tid = post("chat/send", provider=runtime, model="fixture", prompt="Seed "+runtime,
                       requestId="relay-test-"+runtime)["selectedThreadId"]
            ids.append(tid)
            wait_state(lambda d: any(t["id"] == tid and t["status"] == "completed" for t in d["threads"]))
        post("messages/send", senderThreadId=ids[1], recipientThreadId=ids[0],
             requestId="fixture-exchange", prompt="Ask for a bounded reply.",
             expectedArchiveV1={"senderRevision": 0, "recipientRevision": 0})
        stable = wait_state(lambda d: sorted(m["stage"] for m in d["inbox"]) == ["consumed", "replied"]
                            and all(t["status"] == "completed" for t in d["threads"]))
        incoming = next(m for m in stable["inbox"] if m["recipientThreadId"] == ids[1])
        starts_file = root / "supervisor-loopback-history" / "fixture-started-turns.log"
        starts_before = starts_file.read_bytes()
        ctx = browser.new_context(storage_state=seed.storage_state(), viewport={"width": 1400, "height": 900})
        ob = ctx.new_page()
        writes, errors = [], []
        ob.on("request", lambda r: writes.append(r.method) if r.method not in ("GET", "HEAD", "OPTIONS") else None)
        ob.on("pageerror", lambda e: errors.append(str(e)))
        ob.goto(origin, wait_until="domcontentloaded")
        ob.locator("#chat-list .row").filter(has_text="Seed claude").click()
        ob.locator('header [data-action="supervisor"]').click()
        ob.locator("#relay-peers > summary").click()
        ob.locator("#relay-inbox-toggle").click()
        body = ob.locator("#relay-inbox-body")
        expect(body.locator("article")).to_contain_text(incoming["text"])
        field = ob.locator("#relay-prompt")
        field.fill("unsent local notes")
        field.evaluate("(el) => {el.setSelectionRange(2, 7, 'backward'); window.originalRelayPrompt=el}")
        inbox = ob.locator("#relay-inbox")
        inbox.evaluate("(el) => {window.originalInbox=el}")
        refresh_button = ob.get_by_role("button", name="Refresh activity", exact=True)
        mark = "() => performance.getEntriesByName('dreaming:chat-readback').at(-1)?.startTime ?? -1"
        def refresh(status):
            before = ob.evaluate(mark)
            with ob.expect_response(lambda r: urlsplit(r.url).path == "/api/v1/chat" and r.request.method == "GET") as res:
                refresh_button.click()
            response = res.value
            assert response.status == status
            ob.wait_for_function("(last) => (" + mark + ")() > last", arg=before)
            return response.body(), response.request.header_value("x-dreaming-chat-prefix")
        refresh(200)
        good = refresh(200)
        ob.route("**/api/v1/chat", lambda rt: rt.fulfill(status=503, content_type="application/json",
                 body='{"error":"temporary fixture read error"}'), times=1)
        refresh(503)
        expect(body.locator("article")).to_have_count(0)
        expect(body).to_contain_text("unavailable")
        expect(ob.locator("#relay-error")).to_contain_text("503")
        assert refresh(200) == good, "Recovery did not return identical real host bytes/prefix"
        expect(body.locator("article")).to_contain_text(incoming["text"], timeout=3000)
        expect(ob.locator("#relay-error")).to_be_empty()
        expect(refresh_button).to_be_focused()
        assert inbox.evaluate("(el) => el === window.originalInbox && el.open")
        assert field.evaluate("(el) => el===window.originalRelayPrompt && el.value==='unsent local notes' && "
                              "el.selectionStart===2 && el.selectionEnd===7 && el.selectionDirection==='backward'")
        row = body.locator("article")
        row.evaluate("(el) => {window.originalRow=el}")
        assert refresh(200) == good
        assert row.evaluate("(el) => el===window.originalRow"), "Equal healthy read repainted receipt"
        # A different project in the response, even with the same recipient,
        # must never restore another project's receipts into this panel.
        wrong = json.loads(good[0])
        wrong["projectId"] = project + "-other"
        for receipt in wrong["inbox"]:
            receipt["text"] = "different project marker"
        ob.route("**/api/v1/chat", lambda rt: rt.fulfill(status=200, content_type="application/json",
                 body=json.dumps(wrong)), times=1)
        refresh(200)
        expect(body).to_contain_text("unavailable")
        expect(body.locator("article")).to_have_count(0)
        expect(ob.locator("#relay-error")).to_contain_text("another project")
        assert "different project marker" not in body.inner_text()
        # A denied refresh must remove the panel rather than reproject any receipt.
        ob.route("**/api/v1/chat", lambda rt: rt.fulfill(status=403, body="Denied"), times=1)
        with ob.expect_response(lambda r: urlsplit(r.url).path == "/api/v1/chat" and r.status == 403):
            refresh_button.click()
        expect(ob.locator("#relay")).to_have_count(0)
        assert not writes and not errors, (writes, errors)
        assert starts_file.read_bytes() == starts_before
        assert read()["inbox"] == stable["inbox"], "Reading changed the fixture receipt history"
        ctx.close()
        seed.close()
        return dict(tree=args.revision, server=digest(args.server), wasm=digest(args.dist/"dreaming_web_bg.wasm"),
                    fixture=digest(fixture), chromium=browser.version, equalBody=hashlib.sha256(good[0]).hexdigest(),
                    writes=len(writes), newFixtureStarts=0, result="PASS", scope="paired Linux synthetic stdio")


if __name__ == "__main__":
    args = options()
    with tempfile.TemporaryDirectory() as td, sync_playwright() as pw:
        root = Path(td)
        browser = pw.chromium.launch(headless=True, chromium_sandbox=True, executable_path=args.chromium,
                                     args=["--disable-background-networking"], env=isolated(root))
        report = exercise(browser, root, args)
        browser.close()
        (args.out/"cases.json").write_text(json.dumps(report, indent=2))
