"""Visible chat controls on real Rust/WASM and paired service, scripted stdio only.

Use the process_loopback arguments from core_journey.py. No HTTP responses
are fabricated. The test holds the two approval requests before transmission.
"""
from urllib.parse import urlsplit

from playwright.sync_api import expect
from core_journey import main, visible


def journey(page, origin, case):
    page.goto(origin, wait_until="domcontentloaded")
    draft = page.locator("#message")
    send = page.get_by_role("button", name="Send message", exact=True)
    state = page.locator(".chat-state .status")
    pick = page.locator("#thread-jump")
    jump = page.locator("#thread-go")
    feed = page.locator("#feed")
    find = page.locator("#thread-find")
    answers = page.locator("#chat-history .answer p")
    posts = []
    page.on("request", lambda r: posts.append(urlsplit(r.url).path) if r.method == "POST" else None)

    def fresh(provider):
        page.locator('nav [data-action="chat.new"]').click()
        expect(pick).to_have_count(0)
        page.locator("#chat-provider").select_option(provider)
        page.locator("#chat-model").fill("fixture")
        expect(send).to_have_text("Send")
        visible(send)

    def submit(prompt):
        draft.fill(prompt)
        with page.expect_request("**/api/v1/chat/send"):
            send.click()

    fresh("claude")
    for i in (1, 2):
        submit(f"Project review {i}\n" + ("Keep changes scoped to this project.\n" * 90))
        expect(answers).to_have_count(i)
        expect(state).to_have_text("completed")
    assert posts == ["/api/v1/chat/send"] * 2
    expect(find).to_have_text("Find")
    expect(jump).to_have_text("Jump")
    for button in [find, pick, jump]:
        visible(button)
    expect(pick.locator("option")).to_have_text([
        "Latest message", "Start of transcript", "Request 1", "Answer 1", "Request 2", "Answer 2"
    ])
    note = "Giữ 💡 nháp này"
    draft.fill(note)
    draft.evaluate("t => t.setSelectionRange(4, 8, 'backward')")
    selection = "t => [t.selectionStart,t.selectionEnd,t.selectionDirection]"
    top = feed.evaluate("f=>f.scrollTop")
    assert top > 1500
    pick.select_option(label="Request 1")
    assert feed.evaluate("f=>f.scrollTop") == top
    jump.click()
    expect(feed).to_be_focused()
    assert feed.evaluate("f=>f.scrollTop") < 200
    pick.select_option(label="Answer 1")
    jump.click()
    expect(answers.first).to_be_in_viewport(ratio=.95)
    expect(answers.last).not_to_be_in_viewport()
    expect(draft).to_have_value(note)
    assert draft.evaluate(selection) == [4, 8, "backward"]
    case("turn-directory", "Click Send twice. Browse destinations, then jump to Request 1 and Answer 1.",
         "Only Jump scrolls. The selected answer is visible, draft and backward selection intact.",
         postCount=len(posts))

    find.click()
    expect(jump).to_be_disabled()
    expect(pick).to_be_disabled()
    page.locator("#thread-query").fill("OK")
    expect(page.locator("#thread-quote")).to_have_text("Quote")
    page.locator("#thread-quote").click()
    expect(page.locator("#thread-quote-dialog pre")).to_have_text("OK 字")
    page.locator("#quote-cancel").click()
    page.locator('[data-action="chat.close-find"]').click()
    expect(jump).to_be_enabled()
    expect(pick).to_be_enabled()
    expect(answers.first).to_be_in_viewport()
    case("find-quote", "Use Find, preview Quote, cancel, close search.",
         "Jump is inert during search, then restored at the earlier answer. Nothing sent.")

    page.set_viewport_size({"width": 320, "height": 650})
    for button in [pick, jump, find]:
        visible(button)
    pick.select_option("latest")
    jump.click()
    expect(answers.last).to_be_in_viewport(ratio=.95)
    expect(draft).to_have_value(note)
    assert draft.evaluate(selection) == [4, 8, "backward"]
    assert page.evaluate("document.documentElement.scrollWidth<=innerWidth")
    assert posts == ["/api/v1/chat/send"] * 2
    case("jump-latest", "Jump to the last answer at 320 px.",
         "No extra send. Last answer and navigation visible, draft unchanged.",
         postCount=len(posts))

    page.set_viewport_size({"width": 1370, "height": 900})
    fresh("codex")
    for n, (prompt, action, receipt) in enumerate([
            ("allow", "allow", "Approved once"), ("deny", "decline", "Declined")], 1):
        submit(prompt)
        expect(page.locator(".approval")).to_be_visible()
        expect(pick).to_have_count(0)
        held = []
        pattern = "**/api/v1/chat/approval"
        page.route(pattern, lambda route: held.append(route))
        with page.expect_request(pattern):
            page.locator(f'[data-action="chat.{action}"]').click()
        expect(page.locator("#chat-pending")).to_contain_text("Waiting for confirmation")
        for option in ["allow", "decline", "interrupt"]:
            expect(page.locator(f'[data-action="chat.{option}"]')).to_be_disabled()
        assert len(held) == 1 and held[0].request.post_data_json["allow"] == (action == "allow")
        held[0].continue_()
        page.unroute(pattern)
        expect(state).to_have_text("completed")
        expect(answers).to_have_count(n)
        expect(page.locator(".decision summary").last).to_have_text(receipt)
        assert posts.count("/api/v1/chat/approval") == n
        case("pending-" + action, "Hold the actual " + action + " request, then release it.",
             "Both decision buttons and Stop disabled until readback, correct single receipt.")

    pick.select_option(label="Tool 1")
    tool = page.locator("#chat-history details.tool").first
    before = tool.evaluate("el=>el.open")
    jump.click()
    expect(tool.locator("summary")).to_be_in_viewport()
    assert tool.evaluate("el=>el.open") == before
    assert len(posts) == 6
    case("jump-tool", "Jump to Tool 1.",
         "Tool summary revealed without changing the disclosure or sending any command.")

    page.context.clear_cookies()
    page.locator('header [data-action="refresh"]').click()
    expect(page.locator("#token")).to_be_visible()
    expect(page.locator("#thread-jump,#thread-go,#chat-history")).to_have_count(0)
    assert len(posts) == 6
    case("jump-revoked", "Remove cookies and refresh the workspace.",
         "Unpaired owner cannot see the old navigator or transcript.")


if __name__ == "__main__":
    main(journey, scope="visible chat actions")
