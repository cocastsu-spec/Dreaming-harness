"""Explicit direct Codex discovery against Rust and a scripted stdio catalog.

No credentials, sampled live models, HTTP stubs or provider turns. A delayed
request uses the real service so a switched provider must reject its reply.
"""
import json
import os
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


def exercise(page, origin, code, case):
    options_url = "**/api/v1/profile-options"
    calls = []
    page.on("request", lambda req: calls.append(req.post_data_json)
            if urlsplit(req.url).path == "/api/v1/profile-options" else None)
    connect(page, origin, code)
    page.keyboard.press("Alt+c")
    discover = page.locator("#chat-discover")
    message = page.locator("#message")
    provider = page.locator("#chat-provider")
    model = page.locator("#chat-model")
    effort = page.locator("#chat-effort")
    submit = page.locator(".chat-composer button.primary")
    note = page.locator("#chat-catalog-note")
    expect(discover).to_be_visible()
    expect(page.locator("input#chat-model")).to_be_visible()
    expect(page.locator("#chat-models")).to_have_count(0)
    message.fill("\nKeep this draft — local β")
    assert calls == []
    if case != "ok":
        discover.click()
        expect(note).to_contain_text({
            "signed-out": "Sign in with your local Codex CLI",
            "empty": "no available models",
            "wrong-id": "unavailable",
        }[case])
        expect(page.locator("select#chat-model")).to_have_count(0)
        expect(submit).to_be_disabled()
        page.locator("#chat-manual").click()
        expect(page.locator("input#chat-model")).to_be_focused()
        expect(submit).to_be_enabled()
        assert message.input_value() == "\nKeep this draft — local β"
        assert len(calls) == 1
        return

    page.set_viewport_size({"width": 360, "height": 740})
    # An unknown manual setting may not become a different listed setting.
    # Changing another field while manual input is still focused commits
    # that edit. Rerendering synchronously would re-enter the WASM listener.
    model.fill("remember-me")
    effort.select_option("high")
    expect(model).to_have_value("remember-me")
    expect(effort).to_have_value("high")
    model.fill("other-provider")
    provider.select_option("claude")
    expect(model).to_have_value("")
    expect(effort).to_have_value("")
    expect(provider).to_have_value("claude")
    provider.select_option("codex")
    expect(discover).to_be_visible()
    assert calls == []
    model.fill("unlisted")
    discover.click()
    expect(note).to_contain_text("Choose a listed model")
    expect(submit).to_be_disabled()
    expect(page.locator("select#chat-model")).to_be_visible()
    assert "unlisted" in model.inner_text()
    assert "PRIVATE-FIXTURE" not in page.locator("body").inner_text()
    model.select_option("alpha")
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    assert effort.locator("option").all_text_contents() == ["Default · medium", "medium", "high"]
    effort.select_option("high")
    expect(submit).to_be_enabled()
    model.select_option("beta")
    assert effort.locator("option").all_text_contents() == ["Default"]
    expect(effort).to_have_value("")
    assert message.input_value() == "\nKeep this draft — local β"
    assert len(calls) == 1
    assert set(calls[0]) == {"projectId", "expectedRevision", "discoverLocalCodex"}
    assert calls[0]["discoverLocalCodex"] is True

    # Keep the new provider authoritative even if the previous list arrives late.
    held = []
    page.route(options_url, lambda route: held.append(route))
    with page.expect_request(options_url):
        discover.click()
    expect(submit).to_be_disabled()
    expect(discover).to_be_disabled()
    expect(page.locator("select#chat-model")).to_have_count(0)
    message.focus()
    page.keyboard.press("Control+Enter")
    expect(page.locator("#chat-list .row")).to_have_count(0)
    provider.select_option("claude")
    expect(discover).to_have_count(0)
    with page.expect_response(options_url) as response:
        held[0].continue_()
    assert response.value.status == 200
    page.unroute(options_url)
    expect(provider).to_have_value("claude")
    expect(page.locator("input#chat-model")).to_have_value("")
    expect(page.locator("#chat-catalog-note, #chat-list .row")).to_have_count(0)
    provider.select_option("codex")
    expect(page.locator("input#chat-model")).to_have_value("")
    assert len(calls) == 2
    page.context.clear_cookies()
    discover.click()
    expect(page.locator("#token")).to_be_visible()
    expect(page.locator("#message, #chat-model, #chat-discover")).to_have_count(0)


def main():
    args = options()
    fixture = Path(os.environ["DREAMING_CATALOG_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-", "_").startswith("catalog_loopback_")
    with tempfile.TemporaryDirectory(prefix="chat-models-") as tmp, sync_playwright() as pw:
        root = Path(tmp)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        errors = []
        for case in ("ok", "signed-out", "empty", "wrong-id"):
            case_root = root / case
            case_root.mkdir()
            page = browser.new_page(viewport={"width": 1280, "height": 840})
            page.on("pageerror", lambda err: errors.append(err.name))
            with service(args, case_root, process_fixture=fixture, catalog_case=case) as (origin, code):
                exercise(page, origin, code, case)
            page.close()
        assert not errors, errors
        report = {
            "candidate": args.revision, "profile": args.profile, "browser": browser.version,
            "serverSha256": digest(args.server), "wasmSha256": digest(args.dist / "dreaming_web_bg.wasm"),
            "catalogFixtureSha256": digest(fixture), "nativeModel": False, "windows": False,
            "passed": ["opening is inert", "local lookup is explicitly scoped",
                       "unknown ID never silently replaced", "hidden metadata omitted",
                       "manual input commits without recursive change",
                       "per-model effort and default", "no-level model clears previous effort",
                       "multiline draft retained", "late result cannot displace Claude",
                       "narrow direct composer", "keyboard send blocked while pending",
                       "revocation clears content", "signed out", "empty", "mismatched response ID"],
        }
        (args.out / "cases.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
        browser.close()
        print("Local direct model checks passed")


if __name__ == "__main__":
    main()
