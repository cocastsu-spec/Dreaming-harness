"""Quick switch literal word filter against ordinary synthetic chat GETs.

Use a separately qualified real Rust/WASM build and isolated Chromium.
No message send, provider, agent, approval, worktree or remote action is
performed. Only the disposable service's ordinary successful chat read
is supplied with invented titles, status, and transcript/ID sentinels.
"""
import json
import tempfile
from pathlib import Path
from unicodedata import normalize

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service


FIRST = "Kiểm tra cửa sổ β"
SECOND = "Kiểm tra bản vá β"
THIRD = "Cửa sổ khác"
ONLY_ID = "opaque-id-alpha-9"
ONLY_TRANSCRIPT = "synthetic-only-transcript-β"
DRAFT = "Giữ nháp của mình β"
REPLACED_BODY_HEADERS = {
    "content-length", "content-type", "content-encoding", "transfer-encoding",
    "trailer", "content-md5", "digest", "content-digest", "repr-digest", "etag",
}


def row(identity, title, status, messages=None):
    return {"id": identity, "provider": "codex", "title": title,
            "turnId": identity + "-turn", "status": status,
            "stopping": False, "messages": messages or []}


def run(page, origin, code):
    origin = origin.rstrip("/")
    endpoint = origin + "/api/v1/chat"
    fixture = None
    reads = []
    forbidden = []
    observing = False

    def readback(route):
        nonlocal fixture
        if route.request.method != "GET":
            forbidden.append(True)
            route.abort()
            return
        real = route.fetch(max_redirects=0)
        assert real.status == 200 and real.url == endpoint
        original = real.json()
        assert original["threads"] == [], "Expected the empty disposable service"
        if fixture is None:
            fixture = [
                row(ONLY_ID, FIRST, "completed", [
                    {"role": "user", "text": ONLY_TRANSCRIPT},
                ]),
                row("fixture-second", SECOND, "failed"),
                row("fixture-third", THIRD, "completed"),
            ]
        reads.append(True)
        # This is a delivery-only projection of the successful ordinary GET;
        # preserve every host field other than the invented thread array.
        headers = {name: value for name, value in real.headers.items()
                   if name.lower() not in REPLACED_BODY_HEADERS}
        headers["content-type"] = "application/json"
        route.fulfill(status=real.status, headers=headers,
                      json={**original, "threads": fixture})

    def guard(route):
        req = route.request
        if not (req.url == origin or req.url.startswith(origin + "/")):
            forbidden.append(True)
            route.abort()
        elif observing and req.method not in ("GET", "HEAD"):
            forbidden.append(True)
            route.abort()
        else:
            route.fallback()

    # Last-registered guard sees traffic first; matching GETs fall through
    # to the more specific synthetic readback route. Pairing is real setup.
    page.route(endpoint, readback)
    page.route("**/*", guard)
    connect(page, origin, code)
    observing = True
    rail = page.locator("#chat-list")
    expect(rail.locator("button.row")).to_have_count(3)
    header = page.locator("#mission-title")
    query = page.locator("#search")
    results = page.locator("#matches [role=option]:visible")
    selected = page.locator("#matches [aria-selected=true]")

    def mark():
        return page.evaluate(
            "performance.getEntriesByName('dreaming:chat-readback').at(-1)?.startTime ?? -1"
        )

    def later_readback(previous):
        page.wait_for_function(
            "n => (performance.getEntriesByName('dreaming:chat-readback').at(-1)?.startTime ?? -1) > n",
            arg=previous,
        )

    def visible_titles(expected):
        expect(results).to_have_count(len(expected))
        assert sorted(results.evaluate_all(
            "rows => rows.map(row => row.getAttribute('title'))"
        )) == sorted(expected)

    before = mark()
    rail.get_by_role("button", name=FIRST, exact=True).click()
    expect(header).to_have_text(FIRST)
    later_readback(before)
    draft = page.locator("#message")
    expect(draft).to_be_visible()
    draft.fill(DRAFT)
    draft.evaluate("e => e.setSelectionRange(2, 8, 'backward')")
    page.keyboard.press("Control+k")
    expect(query).to_be_focused()
    expect(page.locator("#palette-hint")).to_have_text("Title + status")
    visible_titles([FIRST, SECOND, THIRD])
    before_filter = len(reads)

    # Keep the existing contiguous, Unicode-normalized title lookup.
    query.fill(normalize("NFD", "CỬA SỔ"))
    visible_titles([FIRST, THIRD])
    # Any order, noncontiguous literal words, and a visible status are
    # conjunctive. Both of these used to match no row as one long phrase.
    query.fill(normalize("NFD", "COMPLETED β KIỂM CỬA"))
    visible_titles([FIRST])
    expect(selected).to_have_attribute("title", FIRST)
    query.fill(normalize("NFD", "bản β FAILED"))
    visible_titles([SECOND])
    expect(selected).to_have_attribute("title", SECOND)
    expect(header).to_have_text(FIRST)  # browsing never opens a result

    # All words are required; fields outside the original title and status
    # pair must remain unsearchable.
    for missing in ("completed bản", "cửa no-match-fixture",
                    ONLY_ID, ONLY_TRANSCRIPT):
        query.fill(missing)
        visible_titles([])
        expect(page.locator("#no-matches")).to_have_text("No matches.")
        page.keyboard.press("Enter")
        expect(query).to_be_focused()
        expect(header).to_have_text(FIRST)

    query.fill("    ")
    visible_titles([FIRST, SECOND, THIRD])
    page.get_by_role("button", name="Clear search", exact=True).click()
    expect(query).to_have_value("")
    expect(query).to_be_focused()
    visible_titles([FIRST, SECOND, THIRD])
    assert len(reads) == before_filter, "filtering caused a chat read"
    page.keyboard.press("Escape")
    expect(draft).to_be_focused()
    expect(draft).to_have_value(DRAFT)
    assert draft.evaluate(
        "e => [e.selectionStart,e.selectionEnd,e.selectionDirection]"
    ) == [2, 8, "backward"]
    expect(header).to_have_text(FIRST)

    # A separate explicit navigation can open the result. No Send or
    # approval gesture is performed; the ordinary readback is expected.
    page.keyboard.press("Control+k")
    query.fill("failed bản")
    visible_titles([SECOND])
    before = mark()
    page.keyboard.press("Enter")
    expect(page.locator("#mission-search")).to_have_count(0)
    expect(header).to_have_text(SECOND)
    later_readback(before)
    assert not forbidden, "ordinary navigation tried unexpected traffic"
    return ["contiguous-unicode-lookup-retained",
            "all-literal-words-across-title-and-status",
            "no-match-and-hidden-fields-remain-unsearchable",
            "clear-and-cancel-retain-focus-draft-selection",
            "explicit-enter-ordinary-navigation"], forbidden


def main():
    args = options()
    with tempfile.TemporaryDirectory(prefix="dreaming-palette-terms-") as folder, sync_playwright() as pw:
        root = Path(folder)
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
            chromium_sandbox=True, args=["--disable-background-networking"], env=isolated(root))
        try:
            with service(args, root) as (origin, code):
                context = browser.new_context(viewport={"width":1280, "height":850},
                    service_workers="block")
                try:
                    cases, forbidden = run(context.new_page(), origin, code)
                finally:
                    context.close()
                assert not forbidden
                (args.out/"cases.json").write_text(json.dumps({
                    "sourceTreeLabel": args.revision, "profile": args.profile,
                    "serverSha256": digest(args.server),
                    "wasmSha256": digest(args.dist/"dreaming_web_bg.wasm"),
                    "cssSha256": digest(args.dist/"app.css"),
                    "driverSha256": digest(Path(__file__)),
                    "browser": browser.version, "cases": cases,
                    "scope": "Disposable paired real host, synthetic ordinary chat readback and visible literal title/status filtering; no actual providers, auth-boundary, latency, or Windows qualification."
                }, indent=2)+"\n", encoding="utf-8")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
