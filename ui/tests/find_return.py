"""Keep the same passage, not just the same pixel, when the reader narrows a chat."""
from playwright.sync_api import expect
from core_journey import main


def journey(page, origin, case):
    page.goto(origin, wait_until="domcontentloaded")
    key = page.keyboard
    page.locator("#workspace").wait_for()
    key.press("Alt+c")
    page.locator("#chat-provider").select_option("claude")
    page.locator("#chat-model").fill("fixture")
    draft = page.locator("#message")
    feed = page.locator("#feed")
    body = page.locator("#chat-history > p.objective")
    note = "Nháp 💡 giữ nguyên"
    passage = "Dòng 061"
    transcript = "\n".join(
        f"Dòng {i:03}\nKiểm tra bản ghi 💡 {i}. Hãy đọc từng bước rồi đối chiếu kết quả trên hai màn hình ở bất kỳ chiều rộng nào."
        for i in range(160)
    )
    draft.fill(transcript)
    key.press("Control+Enter")
    expect(page.locator(".chat-state .status")).to_have_text("completed")
    expect(page.locator(".answer p")).to_have_text("OK 字")
    assert body.text_content() == transcript
    draft.fill(note)
    draft.evaluate("el=>el.setSelectionRange(2,10,'backward')")
    requests = []
    page.on("request", lambda req: requests.append(req.method))
    # Independent oracle: locate the same literal by UTF-16 offset, not a scroll ratio.
    rect = """(p,word)=>{
      const t=p.firstChild, k=t.data.indexOf(word), r=document.createRange();
      if(k<0||t.data.lastIndexOf(word)!==k)throw Error('missing or ambiguous line');
      r.setStart(t,k);r.setEnd(t,k+word.length);
      const line=r.getBoundingClientRect(),feed=p.closest('#feed').getBoundingClientRect();
      if(line.top<Math.max(0,feed.top)||line.bottom>Math.min(innerHeight,feed.bottom)){
        throw Error('reader line is not actually visible: '+line.top);
      }
      return line.top-Math.max(0,feed.top)
    }"""

    for name, width, close in [("narrow", 340, "Escape"), ("wide", 1370, "button")]:
        feed.focus()
        start = body.evaluate("""(p,word)=>{
          const t=p.firstChild, r=document.createRange(), f=p.closest('#feed');
          r.setStart(t,t.data.indexOf(word)); r.collapse(true);
          f.scrollTop+=r.getBoundingClientRect().top-f.getBoundingClientRect().top-18;
          return f.scrollTop
        }""", passage)
        before = body.evaluate(rect, passage)
        assert abs(before-18) <= 1
        page.wait_for_timeout(380)
        key.press("Control+f")
        query = page.locator("#thread-query")
        expect(query).to_be_focused()
        query.fill("Dòng 140")
        expect(page.locator("#thread-hit")).to_be_in_viewport()
        page.wait_for_timeout(230)
        page.set_viewport_size(dict(width=width, height=690 if width < 400 else 900))
        expect(query).to_have_value("Dòng 140")
        page.wait_for_timeout(310)
        if close == "Escape":
            key.press(close)
        else:
            page.locator('[data-action="chat.close-find"]').click()
        expect(query).to_have_count(0)
        expect(feed).to_be_focused()
        assert body.text_content() == transcript
        expect(draft).to_have_value(note)
        assert draft.evaluate("el=>[el.selectionStart,el.selectionEnd,el.selectionDirection]")==[2,10,"backward"]
        page.wait_for_timeout(620)
        end = feed.evaluate("f=>f.scrollTop")
        after = body.evaluate(rect, passage)
        assert abs(before-after) <= 1, dict(start=start,end=end,before=before,after=after)
        expect(page.locator("[data-find-reader]")).to_have_count(0)
        assert not requests
        case(name, "Find line 140 across a viewport change and close with " + close,
             "Line 061 returns to the same reader offset. No transport; existing selection and draft unchanged.",
             before=before, after=after, scrollBefore=start, scrollAfter=end, width=width)

    # Renderer scale control, not a browser menu or Windows DPI check.
    before = body.evaluate(rect, passage)
    launch = page.get_by_role("button", name="Find in chat", exact=True)
    launch.click()
    query.fill("Dòng 140")
    expect(page.locator("#thread-hit")).to_be_in_viewport()
    try:
        page.evaluate("document.documentElement.style.zoom='1.5'")
        assert feed.evaluate("el=>el.currentCSSZoom") == 1.5
        query.fill("Dòng 121")
        expect(page.locator("#thread-hit")).to_be_in_viewport()
        key.press("Escape")
        expect(launch).to_be_focused()
        page.wait_for_timeout(350)
        after = body.evaluate(rect, passage)
        assert abs(before - after) <= 2, dict(before=before, after=after)
        expect(draft).to_have_value(note)
        assert not requests
        case("css-scale", "Change CSS scale mid-search and visit another hit before Esc.",
             "The current hit is visible and the original line returns at 150% CSS scale.",
             before=before, after=after)
    finally:
        page.evaluate("document.documentElement.style.removeProperty('zoom')")

    # Adverse capability: keep the existing scroll fallback on renderers
    # without caret hit-testing. The product, messages and host are unchanged.
    page.evaluate("Object.defineProperty(document,'caretPositionFromPoint',{value:undefined,configurable:true})")
    try:
        feed.focus()
        prior = feed.evaluate("f=>f.scrollTop")
        key.press("Control+f")
        expect(query).to_be_focused()
        query.fill("Dòng 140")
        expect(page.locator("#thread-hit")).to_be_in_viewport()
        expect(page.locator("[data-find-reader]")).to_have_count(0)
        page.set_viewport_size(dict(width=340, height=690))
        key.press("Escape")
        expect(feed).to_be_focused()
        assert abs(prior - feed.evaluate("f=>f.scrollTop")) <= 1
        expect(draft).to_have_value(note)
        assert not requests
        case("fallback", "Remove the browser caret capability for this isolated page.",
             "Closing Find returns to the original pixel, without stale or invented text.", prior=prior)
    finally:
        page.evaluate("delete document.caretPositionFromPoint")


if __name__ == "__main__":
    main(journey, scope="6.1, 6.7")
