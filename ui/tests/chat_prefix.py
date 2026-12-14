"""Validate reuse in a real paired client. No mocked HTTP or live provider."""
import json
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from core_p20 import send, verify
from p20_provider import install_fixture


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-prefix-") as tmp, sync_playwright() as pw:
        root = Path(tmp)
        fixture = install_fixture(root)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                     args=["--disable-background-networking"], env=isolated(root))
        context = browser.new_context(viewport={"width": 1440, "height": 900})
        page = context.new_page()
        errors = []
        page.on("pageerror", lambda _: errors.append(True))
        with service(args, root, process_fixture=fixture) as (origin, code):
            connect(page, origin, code)
            endpoint = origin.rstrip("/") + "/api/v1/chat"
            header = "x-dreaming-chat-prefix"
            # Observe requests made by the real WASM application only. Never
            # return a credential, message, or validator in the test report.
            responses = []
            page.on("response", lambda r: responses.append(r) if r.url == endpoint else None)
            page.keyboard.press("Alt+c")
            page.locator("#chat-model").fill("fixture")
            send(page, "alpha")
            status = page.locator("#chat-controls .status")
            expect(status).to_have_attribute("data-state", "completed")
            answers = page.locator("#chat-history .answer p")
            first = answers.first.inner_text()
            verify(len(first) == 49152 and first.endswith("alpha"), "Seed transcript mismatch")
            full = context.request.get(endpoint, headers={header: "v1"}).json()
            prefix = full.pop("messagePrefix")
            verify(not prefix["reused"] and prefix["counts"] == [3], "Missing full prefix")
            verify(context.request.get(endpoint).json() == full, "Legacy client lost messages")
            reuse = {header: prefix["id"]}
            abbreviated = context.request.get(endpoint, headers=reuse)
            verify(abbreviated.headers["cache-control"] == "no-store", "Private response cached")
            delta = abbreviated.json()
            verify(delta["messagePrefix"]["reused"] and delta["threads"][0]["messages"] == [],
                   "Matching prefix did not suppress settled rows")
            responses.clear()
            send(page, "foreground")
            expect(status).to_have_attribute("data-state", "running")
            expect(status).to_have_attribute("data-state", "completed")
            expect(answers).to_have_count(2)
            last = "".join(f"[f{i:02}]" for i in range(20))
            verify(answers.first.inner_text() == first and answers.last.inner_text() == last,
                   "Original or streamed answer was lost, repeated, or reordered")
            sizes = []
            for response in list(responses):
                doc = response.json()
                if doc["messagePrefix"]["reused"] and doc["threads"][0]["status"] == "running":
                    verify(response.request.headers[header] == doc["messagePrefix"]["id"], "Wrong base")
                    tail = doc["threads"][0]["messages"]
                    if tail:
                        verify(len(tail) == 1 and tail[0]["role"] == "assistant" and
                               last.startswith(tail[0]["text"]), "Not a complete replacement tail")
                        sizes.append(len(response.body()))
            verify(sizes and max(sizes) < len(first), "No compact live reads by the WASM client")
            fresh = context.request.get(endpoint, headers=reuse).json()
            verify(not fresh["messagePrefix"]["reused"] and
                   fresh["threads"][0]["messages"][-1]["text"] == last, "Old turn was reused")
            context.clear_cookies()
            verify(context.request.get(endpoint, headers=reuse).status == 401, "Validator authorized")
            verify(not errors, "Unexpected page errors")
            report = {"candidate": args.revision, "profile": args.profile, "browser": browser.version,
                      "serverSha256": digest(args.server), "wasmSha256": digest(args.dist / "dreaming_web_bg.wasm"),
                      "fixtureSha256": digest(fixture), "nativeModel": False, "compactLiveReads": len(sizes),
                      "largestCompactBytes": max(sizes),
                      "passed": ["legacy read", "settled prefix reuse", "full ordered answers",
                                 "WASM requested compact tails", "stale turn sent in full", "cookie revoked"]}
            (args.out / "cases.json").write_text(json.dumps(report, indent=2) + "\n")
        browser.close()


if __name__ == "__main__":
    main()
