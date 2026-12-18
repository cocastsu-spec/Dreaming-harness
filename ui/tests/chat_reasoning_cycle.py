"""Paired Chromium + Rust server + synthetic stdio metadata. No live provider."""
import json
from pathlib import Path
import sys
import tempfile
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from browser import digest, isolated, options, service
from core_journey import record


ACTOR = r'''
import json
import os
from pathlib import Path
import sys
assert sys.argv[1:4] == ["app-server", "--listen", "stdio://"]
assert 'sandbox_mode="read-only"' in sys.argv
assert 'approval_policy="never"' in sys.argv
assert Path.cwd().name.startswith(".catalog-")
phase = Path(__file__).with_name("phase").read_text().strip()


def recv(method):
    frame = json.loads(sys.stdin.readline())
    assert frame["method"] == method
    return frame


def send(frame, data):
    print(json.dumps({"id": frame["id"], "result": data}), flush=True)


send(recv("initialize"), {"codexHome": os.environ["CODEX_HOME"], "userAgent": "fixture"})
recv("initialized")
account = recv("account/read")
assert account["params"] == {"refreshToken": False}
send(account, {"requiresOpenaiAuth": True, "account": {"type": "chatgpt"}})
config = recv("config/read")
assert Path(config["params"]["cwd"]) == Path.cwd()
send(config, {"config": {
    "model_provider": "openai", "allow_login_shell": False,
    "shell_environment_policy": {"inherit": "core", "ignore_default_excludes": False,
                                 "experimental_use_profile": False},
    "web_search": "disabled", "mcp_servers": {},
    "features": {"hooks": False, "apps": False, "multi_agent": False},
    "sandbox_workspace_write": {"exclude_slash_tmp": True, "exclude_tmpdir_env_var": True,
                                "network_access": False, "writable_roots": []},
}})
models = recv("model/list")
assert models["params"] == {"cursor": None, "limit": 32, "includeHidden": False,
                             "modelProvider": "openai"}


def row(slug, levels, default):
    return {"model": slug, "id": "opaque-" + slug, "hidden": False,
            "displayName": "Fixture model", "defaultReasoningEffort": default,
            "supportedReasoningEfforts": [{"reasoningEffort": value} for value in levels]}


levels = ["medium", "minimal"] if phase == "withdraw" else ["xhigh", "minimal", "medium"]
send(models, {"data": [row("alpha", levels, "medium"), row("beta", ["high"], "high"),
                       row("gamma", ["minimal", "xhigh"], None)], "nextCursor": None})
'''


def exercise(page, origin, case, phase):
    page.goto(origin, wait_until="domcontentloaded")
    page.get_by_role("button", name="New chat", exact=True).click()
    posts = []
    page.on("request", lambda req: posts.append(urlsplit(req.url).path)
            if req.method == "POST" else None)
    discover = page.locator("#chat-discover")
    cycle = page.locator("#chat-effort-next")
    model = page.locator("#chat-model")
    effort = page.locator("#chat-effort")
    message = page.locator("#message")
    send = page.get_by_role("button", name="Send message", exact=True)
    draft = "Giữ nguyên tiếng Việt: sửa tệp β.\nChưa gửi dòng này."
    message.fill(draft)

    def refresh():
        with page.expect_response("**/api/v1/profile-options") as response:
            discover.click()
        assert response.value.status == 200
        expect(page.locator("select#chat-model")).to_be_visible()

    def stale_binding(previous, current):
        # Unit-style negative delivered via the real event delegate. No
        # catalog, application state, server response, or provider is forged.
        now = cycle.get_attribute("data-id")
        assert now and previous and now != previous
        cycle.evaluate("(el, token) => el.setAttribute('data-id', token)", previous)
        cycle.click()
        expect(effort).to_have_value(current)
        cycle.evaluate("(el, token) => el.setAttribute('data-id', token)", now)

    expect(cycle).to_have_count(0)
    refresh()
    model.select_option("alpha")
    expect(effort).to_have_value("")
    assert effort.locator("option").all_text_contents() == [
        "Default · medium", "minimal", "medium", "xhigh"
    ]
    print("CATALOG_OK: real server accepted sparse stdio catalog", flush=True)
    expect(cycle).to_have_attribute("type", "button")
    expect(cycle).to_have_accessible_name("Next reasoning: xhigh. Current: catalog default medium")
    old_default = cycle.get_attribute("data-id")
    message.evaluate("e => e.setSelectionRange(2, 7, 'backward')")
    cycle.click()
    expect(effort).to_have_value("xhigh")
    expect(cycle).to_be_focused()
    expect(cycle).to_contain_text("Next reasoning: minimal")
    page.wait_for_timeout(600)
    case("pointer", "Click Next reasoning on the catalog default", "medium default to xhigh, no send")
    page.keyboard.press("Enter")
    expect(effort).to_have_value("minimal")
    expect(cycle).to_be_focused()
    page.wait_for_timeout(600)
    case("wrap", "Press Enter on the focused Next reasoning button", "xhigh wraps to minimal, not unlisted values")
    page.keyboard.press("Enter")
    expect(effort).to_have_value("medium")
    stale_binding(old_default, "medium")
    assert message.evaluate("e => [e.selectionStart, e.selectionEnd, e.selectionDirection]") == [2, 7, "backward"]
    expect(message).to_have_value(draft)
    assert posts == ["/api/v1/profile-options"]
    page.wait_for_timeout(500)
    case("current-and-draft", "Cycle again, then check an old rendered selection", "Only listed effort changes; draft and selection survive")

    old_catalog = cycle.get_attribute("data-id")
    refresh()
    expect(effort).to_have_value("medium")
    stale_binding(old_catalog, "medium")
    cycle.click()
    expect(effort).to_have_value("xhigh")
    before_withdrawal = cycle.get_attribute("data-id")
    phase.write_text("withdraw", encoding="utf-8")
    refresh()
    expect(effort.locator("option:checked")).to_contain_text("xhigh · Not listed")
    expect(cycle).to_have_count(0)
    expect(send).to_be_disabled()
    page.wait_for_timeout(600)
    case("withdraw", "Explicitly refresh after provider fixture removes xhigh", "Stale selection cannot cycle or send")
    model.select_option("beta")
    expect(page.get_by_text("No other listed effort", exact=True)).to_be_visible()
    expect(cycle).to_have_count(0)
    page.wait_for_timeout(500)
    case("unavailable", "Choose the model with one listed effort", "No alternate option; explanation is visible")
    model.select_option("gamma")
    expect(cycle).to_have_accessible_name("Next reasoning: minimal. Current: Default")
    stale_binding(before_withdrawal, "")
    cycle.focus()
    page.keyboard.press("Enter")
    expect(effort).to_have_value("minimal")
    expect(cycle).to_be_focused()
    expect(message).to_have_value(draft)
    assert posts == ["/api/v1/profile-options"] * 3
    expect(page.locator("#chat-list .row")).to_have_count(0)
    page.wait_for_timeout(550)
    case("no-default", "Choose a model with no reported default and press Enter",
         "Picks first listed value; three catalog-only POSTs, zero turn or mutation",
         catalogPosts=3, mutationPosts=0)


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="reasoning-cycle-") as folder, sync_playwright() as p:
        root = Path(folder).resolve()
        (root / ".codex").mkdir()
        fixture_dir = root / "fixture-bin"
        fixture_dir.mkdir(mode=0o700)
        phase = fixture_dir / "phase"
        phase.write_text("sparse", encoding="utf-8")
        actor = fixture_dir / "metadata-actor"
        actor.write_text(f"#!{Path(sys.executable).resolve(strict=True)}\n" + ACTOR, encoding="utf-8")
        actor.chmod(0o700)
        browser = p.chromium.launch(executable_path=args.chromium, headless=True,
                                    chromium_sandbox=True, args=["--disable-background-networking"],
                                    env=isolated(root))
        report = {"candidate": args.revision, "profile": args.profile, "browser": browser.version,
                  "serverSha256": digest(args.server), "wasmSha256": digest(args.dist / "dreaming_web_bg.wasm"),
                  "syntheticStdio": True, "liveProvider": "NOT_RUN", "windows": "NOT_RUN",
                  "complete": False, "cases": []}
        try:
            with service(args, root, process_fixture=actor) as (origin, code):
                record(args, browser, origin, code, root, report,
                       lambda page, origin, case: exercise(page, origin, case, phase))
            report["complete"] = True
        finally:
            browser.close()
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
