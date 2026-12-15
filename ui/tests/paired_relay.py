"""Browser integration with the repository's isolated protocol executables.
No provider login, real router secrets, or network other than loopback.
"""
import json
import os
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from browser import connect, digest, isolated, options, service


def provider(name):
    exe = Path(os.environ["DREAMING_" + name.upper() + "_FIXTURE"]).resolve(strict=True)
    assert exe.stem.replace("-", "_").startswith(name + "_loopback_")
    return exe


def send(page, prompt, runtime):
    page.keyboard.press("Alt+c")
    expect(page.locator("#chat-provider option[value=codex]")).to_have_count(1)
    page.locator("#chat-provider").select_option(runtime)
    page.locator("#chat-model").fill("fixture")
    page.locator("#message").fill(prompt)
    page.keyboard.press("Control+Enter")
    expect(page.locator(".chat-state .status")).to_have_text("completed", timeout=15000)


def supervisor(args, root, browser):
    page = browser.new_page(viewport={"width":1370, "height":900})
    errors = []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    binary = provider("supervisor")
    with service(args, root, process_fixture=binary, peer=binary) as (origin, code):
        connect(page, origin, code)
        send(page, "Review the worktree changes", "codex")
        send(page, "Check the acceptance criteria", "claude")
        page.locator("#chat-list .row").filter(has_text="Review the worktree").click()
        page.locator('header [data-action=supervisor]').click()
        page.locator("#relay-provider").select_option("codex")
        page.locator("#relay-prompt").fill("Pinned guidance. Only review observed changes.")
        page.locator("#relay-model").fill("fixture")
        page.locator("#observeTranscript").check()
        page.locator("#observeTools").check()
        page.locator("#allowSend").check()
        page.locator('form[data-action="relay.configure"] button').click()
        expect(page.locator("#relay")).to_have_attribute("data-generation", "1")
        expect(page.locator("#chat-list .row")).to_have_count(2)
        page.locator("#relay-question").fill("Which changes need review?")
        page.locator('form[data-action="relay.ask"] button').click()
        expect(page.locator('#private-history [data-role=assistant]')).to_contain_text("Controlled provider response.", timeout=15000)
        page.locator("#relay-observations > summary").click()
        expect(page.locator("#relay-observations")).not_to_contain_text("acceptance criteria")
        page.screenshot(path=args.out / "supervisor.png")
        page.locator('[data-action="relay.expand"]').click()
        page.locator("#relay-peers > summary").click()
        peer = page.locator("#peer-recipient")
        expect(peer.locator("option[value=external]")).to_have_count(1)
        peer.select_option(label="Check the acceptance criteria")
        page.locator("#peer-request").fill("Ask for a bounded result.")
        page.locator('form[data-action="relay.peer"] button').click()
        expect(page.locator("#relay-peers")).to_contain_text("Peer result from provider.", timeout=20000)
        expect(page.locator("#relay-peers")).to_contain_text("consumed", timeout=10000)
        expect(page.locator(".peer-message p").first).to_have_text("Peer result from provider.")
        expect(page.locator("#chat-history")).not_to_contain_text("untrusted_peer_message")
        expect(page.locator(".chat-state .status")).to_have_text("completed",timeout=15000)
        page.locator("#relay-peers article").last.scroll_into_view_if_needed()
        page.screenshot(path=args.out / "delivery.png")
        page.locator('[data-action="relay.disable"]').click()
        expect(page.locator("#relay")).to_have_attribute("data-generation", "2")
        expect(page.locator("#relay-question")).to_have_count(0)
        expect(page.locator("#observeTranscript")).not_to_be_checked()
        expect(page.locator("#allowSend")).not_to_be_checked()
        expect(page.locator("#private-history")).to_contain_text("Which changes need review?")
        page.locator("#chat-list .row").filter(has_text="Check the acceptance").click()
        expect(page.locator("#private-history")).to_have_count(0)
        expect(page.locator("#relay")).to_have_attribute("data-generation", "0")
        project = page.request.get(origin + "/api/v1/workspace").json()["projectId"]
        assert not errors, errors
        page.close()
    return project


class Router(BaseHTTPRequestHandler):
    efforts = ["high"]
    model = "test%3Aλ"

    def log_message(self, *args):
        pass

    def do_GET(self):
        assert self.headers.get("Authorization") == "Bearer synthetic-grant-marker"
        now = int(time.time())
        resources = {
            "/v1/cockpit/connection": dict(product="cockpit-tools",protocolVersion=1,serviceId="test-service",status="active",
                models=[self.model], capabilities=dict(responses=True,usage=True)),
            "/v1/models": dict(data=[dict(id=self.model, owned_by="configured-upstream", capabilities=["completion","tools"],
                model_info=dict(supported_reasoning_efforts=self.efforts))]),
            "/v1/cockpit/quota": dict(version=1, scope="api_key_account_pool", stale=False, updatedAt=now, accountCount=3,
                availableAccountCount=2, weeklyRemainingPercent=175, weeklyCapacityPercent=300,
                fiveHourRemainingPercent=125,fiveHourCapacityPercent=200),
            "/v1/cockpit/usage?range=week": dict(product="cockpit-tools",protocolVersion=1,updatedAt=now*1000,range="week",
                usage=dict(totalTokens=57,estimatedCostUsd=0.03)),
        }
        payload=json.dumps(resources[self.path]).encode()
        self.send_response(200)
        self.send_header("Content-Type","application/json")
        self.send_header("Content-Length",str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def routed(args, root, browser, project):
    errors = []
    page = browser.new_page(viewport={"width":1370,"height":900},color_scheme="dark")
    page.on("pageerror",lambda exc: errors.append(str(exc)))
    upstream=ThreadingHTTPServer(("127.0.0.1",0),Router)
    threading.Thread(target=upstream.serve_forever,daemon=True).start()
    grant=dict(projectId=project,origin="http://127.0.0.1:"+str(upstream.server_port),
               serviceId="test-service",credentialRef="DREAMING_COCKPIT_KEY_TEST",
               expiresAt=int(time.time())+180,ttlSeconds=60,codex=True)
    try:
        with service(args, root, process_fixture=provider("cockpit"),cockpit=grant) as (origin,code):
            connect(page, origin, code)
            page.locator("#nav-cockpit").click()
            page.locator('[data-action="cockpit.refresh"]').click()
            expect(page.locator("#router-result")).to_have_text("Refreshed",timeout=25000)
            expect(page.locator("#detail-content")).to_contain_text("62.50%")
            expect(page.locator("#detail-content")).to_contain_text("58.33%")
            page.locator('[data-action="cockpit.chat"]').click()
            page.locator("#chat-model").select_option(Router.model)
            page.locator("#chat-effort").select_option("high")
            page.screenshot(path=args.out / "cockpit-pool.png")
            page.locator("#message").fill("Validate the pinned route")
            page.keyboard.press("Control+Enter")
            signal=root / "Dreaming demo β" / "turn-started"
            for _ in range(100):
                if signal.exists():
                    break
                page.wait_for_timeout(60)
            assert signal.exists()
            (signal.parent / "finish-turn").touch()
            expect(page.locator(".chat-state .status")).to_have_text("completed",timeout=10000)
            expect(page.locator("#chat-controls")).to_contain_text(Router.model)
            Router.model="replacement"
            page.wait_for_timeout(5200)
            page.locator('[data-action="cockpit.refresh"]').click()
            expect(page.locator("#detail-content")).to_contain_text("replacement",timeout=25000)
            expect(page.locator("[aria-label='Send message']")).to_be_disabled()
            page.screenshot(path=args.out / "cockpit-removed.png")
            assert not errors,errors
    finally:
        upstream.shutdown()
        upstream.server_close()
        page.close()


def main():
    args=options()
    with tempfile.TemporaryDirectory(prefix="dreaming-paired-") as directory, sync_playwright() as pw:
        root=Path(directory)
        browser=pw.chromium.launch(executable_path=args.chromium,headless=True,chromium_sandbox=True,
                                   args=["--disable-background-networking"],env=isolated(root))
        project=supervisor(args,root,browser)
        routed(args,root,browser,project)
        report={"candidate":args.revision,"server":digest(args.server),"wasm":digest(args.dist/"dreaming_web_bg.wasm"),
                "supervisorFixture":digest(provider("supervisor")),"cockpitFixture":digest(provider("cockpit")),
                "browser":browser.version,"scope":"isolated Rust process fixtures and synthetic loopback router, no native model",
                "passed":["private Supervisor","scoped observations","permission revocation","private thread isolation",
                          "Codex to Claude exchange and receipt","external peer availability","pool quota",
                          "routed chat pin","removed model blocks continuation"]}
        (args.out/"cases.json").write_text(json.dumps(report,indent=2),encoding="utf-8")
        browser.close()


if __name__=="__main__":
    main()
