"""Real paired Chromium/Rust/WASM chat-send budget acceptance.

Run only after separate reviewed release browser-kit qualification. The existing
compiled process_loopback executable is a controlled stdio protocol fixture;
it never runs a shell, a real model, or a real command. Pairing is not recorded.
This is a Linux browser behavior test, not Windows/IME, provider or timing proof.
"""
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import tempfile
import time
from urllib.parse import urlparse

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service

ASSETS = ("index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm")
SEND = "/api/v1/chat/send"
APPROVAL = "/api/v1/chat/approval"
PROMPT_LIMIT = 65_536
FRAME_LIMIT = 131_072
RAW_NOTE = "Nothing was sent. Message exceeds 65,536 UTF-8 bytes. Shorten the draft."
FRAME_NOTE = "Nothing was sent. The encoded request exceeds 131,072 bytes. Shorten the draft."
CASES = (
    "fresh-utf8-over-keyboard",
    "fresh-escaped-frame-over-pointer",
    "fresh-utf8-exact-accepted",
    "selected-utf8-over-pointer",
    "selected-escaped-correction-accepted",
)
VIEW = {"width": 1280, "height": 900}


class CheckFailure(Exception):
    """Only a short non-payload-bearing oracle label is reported."""


def require(condition, label):
    if not condition:
        raise CheckFailure(label)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def request_path(request):
    return urlparse(request.url).path


def scoped_post(request, origin, path):
    url = urlparse(request.url)
    base = urlparse(origin)
    return (request.method == "POST" and (url.scheme, url.netloc) == (base.scheme, base.netloc)
            and url.path == path)


def read_threads(page, origin):
    # Explicit reader is against the real authenticated host, never a mocked
    # route. It is deliberately outside the browser POST ledger.
    response = page.context.request.get(origin + "/api/v1/chat")
    try:
        require(response.status == 200, "authenticated-chat-readback")
        value = response.json().get("threads")
        require(isinstance(value, list), "real-thread-list")
        return value
    finally:
        response.dispose()


def stable_digest(value):
    return sha(json.dumps(value, ensure_ascii=False, sort_keys=True,
                          separators=(",", ":")).encode("utf-8"))


def ordinary_codex(row, status):
    # Require the actual native snapshot fields, not a UI label or inferred
    # defaults. The paired browser may not gain a routed or editable turn.
    require(row["provider"] == "codex" and row["mode"] == "read-only"
            and row["profile"] is None and row["cockpitPin"] is None
            and row["supervisorFor"] is None and row["archived"] is False
            and row["stopping"] is False and row["status"] == status,
            "authoritative-ordinary-codex-scope")
    require(isinstance(row["id"], str) and bool(row["id"])
            and isinstance(row["turnId"], str) and bool(row["turnId"]),
            "authoritative-thread-turn-identity")


def new_turn_messages(row, prior_messages, prompt, *, awaiting=False):
    messages = row["messages"]
    require(isinstance(messages, list) and
            messages[:len(prior_messages)] == prior_messages,
            "authoritative-prior-message-prefix-changed")
    suffix = messages[len(prior_messages):]
    require(bool(suffix) and suffix[0].get("role") == "user"
            and suffix[0].get("text") == prompt, "authoritative-new-user-message")
    # A controlled native fixture can emit intervening tool and decision
    # history. Only the exact new user and assistant are chat answers.
    chat = [(item.get("role"), item.get("text")) for item in suffix
            if item.get("role") in ("user", "assistant")]
    expected = [("user", prompt)] if awaiting else [("user", prompt), ("assistant", "OK 字")]
    require(chat == expected, "authoritative-new-turn-user-and-answer")
    return suffix


def selected_rows(page):
    return page.locator('#chat-list .row[aria-current="true"]').evaluate_all(
        "rows => rows.map(r => [r.getAttribute('data-id'), r.getAttribute('title')])")


def settled_form(page, expected_threads):
    message = page.locator("#message")
    note = page.locator("#chat-send-budget-note")
    send = page.get_by_role("button", name="Send message", exact=True)
    expect(message).to_be_editable()
    expect(send).to_be_enabled()
    expect(note).to_be_hidden()
    expect(page.locator("#chat-pending")).to_be_empty()
    expect(page.locator("#chat-error")).to_be_empty()
    expect(page.locator(".approval")).to_have_count(0)
    require(page.locator("#chat-list .row").count() == expected_threads, "settled-visible-thread-count")
    require(note.get_attribute("role") == "alert", "local-alert-role")
    require("chat-send-budget-note" in
            (message.get_attribute("aria-describedby") or "").split(), "local-alert-description")
    return message, note, send


def visible_note(note, text):
    # Requiring actual text after an initially hidden and empty note prevents
    # a stale message from qualifying a new input or interaction.
    expect(note).to_have_text(text)
    expect(note).to_be_visible()
    expect(note).to_be_in_viewport()
    require(note.get_attribute("hidden") is None, "alert-not-hidden")


def draft_fill(message, value):
    message.fill(value)
    # Avoid Playwright reporting the whole 64-KiB value on assertion failure.
    require(message.input_value() == value, "committed-draft-exact")
    message.focus()
    proof = message.evaluate("""e => {
        e.setSelectionRange(1, 9, "backward");
        window.__budgetOriginalComposer = e;
        return [e.selectionStart, e.selectionEnd, e.selectionDirection];
    }""")
    require(proof == [1, 9, "backward"], "draft-selection-precondition")


def note_cleared(note):
    expect(note).to_be_hidden()
    require(note.text_content() == "", "local-alert-cleared")


def trigger(page, send, way):
    page.evaluate("window.__budgetTrusted = []")
    if way == "keyboard":
        # Genuine Playwright key events on the focused application textarea.
        page.keyboard.press("Control+Enter")
    elif way == "pointer":
        send.click()
    else:
        raise CheckFailure("unknown-trigger")
    events = page.evaluate("window.__budgetTrusted")
    require(events == [way], "one-trusted-send-interaction")


def bounded_barrier(page):
    # Two animation opportunities and a small observation window, not a
    # performance benchmark. A browser request is counted when dispatched,
    # before a possible failure. Background GETs are legitimate.
    page.evaluate("new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))")
    page.wait_for_timeout(350)


def run(page, origin, report, stage, zero, blocked_network):
    ledger, unexpected, page_errors = [], [], []
    request_ids = set()
    base = urlparse(origin)

    def observe_request(request):
        url = urlparse(request.url)
        if (url.scheme, url.netloc) != (base.scheme, base.netloc):
            unexpected.append("non-local-request")
        elif request.method == "POST":
            # Paths only, no request data, cookies or headers.
            ledger.append(url.path if url.path.startswith("/api/v1/") else "other-local-post")

    page.on("request", observe_request)
    page.on("pageerror", lambda _error: page_errors.append("pageerror"))
    page.goto(origin, wait_until="domcontentloaded")
    expect(page.locator("nav")).to_be_visible()
    page.keyboard.press("Alt+c")
    page.locator("#chat-provider").select_option("codex")
    page.locator("#chat-model").fill("fixture")
    message, note, send = settled_form(page, 0)
    require(message.input_value() == "", "initial-empty-new-draft")
    require(read_threads(page, origin) == [], "initial-empty-real-thread-inventory")
    require(ledger == [], "no-setup-posts")

    page.evaluate("""() => {
        window.__budgetTrusted = [];
        document.addEventListener("keydown", e => {
            if (e.isTrusted && e.ctrlKey && !e.metaKey && e.key === "Enter" &&
                    e.target?.id === "message") window.__budgetTrusted.push("keyboard");
        }, true);
        document.addEventListener("click", e => {
            if (e.isTrusted && e.target instanceof Element &&
                    e.target.closest('button[data-action="chat.send"]')) {
                window.__budgetTrusted.push("pointer");
            }
        }, true);
    }""")

    def accept_case(case_id, started, actual):
        require(not unexpected and not blocked_network and not page_errors,
                "unexpected-network-or-renderer-error")
        report["cases"].append({
            "id": case_id, "verdict": "PASS", "actual": actual,
            "startSeconds": round(started - zero, 3),
            "endSeconds": round(time.monotonic() - zero, 3),
        })

    def reject(case_id, value, expected_note, way, count):
        stage[0] = case_id
        started = time.monotonic()
        # Filling a new committed value must clear any previous local message.
        before_fill = len(ledger)
        message, note, send = settled_form_after_input(page, value, count)
        require(len(ledger) == before_fill, "draft-input-issued-post")
        before = read_threads(page, origin)
        before_hash = stable_digest(before)
        before_rows = selected_rows(page)
        before_post = len(ledger)
        before_pending = page.locator("#chat-pending").text_content()
        before_error = page.locator("#chat-error").text_content()
        before_history = stable_digest(page.locator("#chat-history").text_content())
        require(len(before) == count and len(before_rows) == (1 if count else 0),
                "expected-selection-and-thread-inventory")
        trigger(page, send, way)
        visible_note(note, expected_note)
        bounded_barrier(page)
        require(len(ledger) == before_post, "local-budget-rejection-issued-post")
        require(message.input_value() == value, "rejected-draft-changed")
        require(message.evaluate("""e => e === window.__budgetOriginalComposer &&
            e.isConnected && e.selectionStart === 1 && e.selectionEnd === 9 &&
            e.selectionDirection === "backward" """), "rejected-live-composer-or-selection-changed")
        if way == "keyboard":
            expect(message).to_be_focused()
        expect(send).to_be_enabled()
        require(page.locator("#chat-pending").text_content() == before_pending,
                "local-veto-changed-pending")
        require(page.locator("#chat-error").text_content() == before_error,
                "local-veto-changed-authoritative-error")
        require(selected_rows(page) == before_rows and
                page.locator("#chat-list .row").count() == count, "local-veto-changed-chat-selection")
        require(stable_digest(page.locator("#chat-history").text_content()) == before_history,
                "local-veto-changed-chat-history")
        require(stable_digest(read_threads(page, origin)) == before_hash,
                "local-veto-changed-authoritative-thread-inventory")
        accept_case(case_id, started, dict(
            inputUtf8Bytes=len(value.encode("utf-8")), inputSha256=sha(value.encode("utf-8")),
            jsonStringUtf8Bytes=len(json.dumps(value, ensure_ascii=False).encode("utf-8")),
            trustedInteraction=way, visibleAlert=expected_note, apiPosts=0,
            composerNodeAndSelectionUnchanged=True, draftUnchanged=True,
            pendingAndAuthoritativeErrorUnchanged=True, selectedChatUnchanged=True,
            authoritativeThreadInventoryUnchanged=True, observedNoPostWindowMs=350,
        ))

    def admitted(case_id, value, way, expected_before, thread_id):
        stage[0] = case_id
        started = time.monotonic()
        before_fill = len(ledger)
        message, note, send = settled_form_after_input(page, value, len(expected_before))
        require(len(ledger) == before_fill, "correction-input-issued-post")
        require(read_threads(page, origin) == expected_before, "admission-prior-thread-readback")
        prior_row = expected_before[0] if expected_before else None
        if prior_row is not None:
            ordinary_codex(prior_row, "completed")
            require(prior_row["id"] == thread_id and prior_row["approval"] is None,
                    "selected-prior-thread-ready")
        prior_messages = prior_row["messages"] if prior_row is not None else []
        prior_turn = prior_row["turnId"] if prior_row is not None else None
        prior_answers = [item["text"] for item in prior_messages if item["role"] == "assistant"]
        answers = page.locator("#chat-history .answer > p")
        expect(answers).to_have_count(len(prior_answers))
        if prior_answers:
            expect(answers).to_have_text(prior_answers)
        raw_utf8 = value.encode("utf-8")
        require(0 < len(raw_utf8) <= PROMPT_LIMIT, "valid-prompt-case-precondition")
        before_post = len(ledger)
        with page.expect_response(lambda r: scoped_post(r.request, origin, SEND)) as reply:
            with page.expect_request(lambda r: scoped_post(r, origin, SEND)) as sent:
                trigger(page, send, way)
        require(reply.value.status == 200, "valid-send-not-admitted")
        req = sent.value
        raw = req.post_data_buffer
        require(isinstance(raw, bytes) and 0 < len(raw) <= FRAME_LIMIT,
                "actual-request-frame-budget")
        wire = json.loads(raw)
        require(isinstance(wire, dict) and wire.get("prompt") == value,
                "actual-request-prompt-not-exact")
        require(wire.get("provider") == "codex" and wire.get("mode") in (None, "read-only")
                and wire.get("profile") is None and wire.get("routerInstanceId") is None,
                "unexpected-route-or-authority")
        require(wire.get("threadId") == thread_id and isinstance(wire.get("requestId"), str)
                and bool(wire["requestId"]) and isinstance(wire.get("projectId"), str)
                and bool(wire["projectId"]), "actual-request-destination")
        require(wire["requestId"] not in request_ids, "reused-accepted-request-id")
        request_ids.add(wire["requestId"])
        if thread_id is None:
            require(wire.get("model") == "fixture", "new-send-fixture-model")
        require(ledger[before_post:] == [SEND], "extra-send-or-other-post")
        # The mounted composer may disappear during approval; absence or a
        # hidden alert is valid, but a visible budget rejection is not.
        require(not note.is_visible(), "valid-send-visible-budget-alert")

        # Unknown ordinary prompts intentionally ask for a synthetic command
        # decision in process_loopback. Never approve. The fixture checks the
        # decline JSON, never executes the command, then emits its exact answer.
        approval = page.locator(".approval")
        expect(approval).to_be_visible()
        expect(approval.locator(".approval-command")).to_have_text("test")
        # Bind this exact visible fixture decision to the real current
        # authoritative host approval, and distinguish a new turn from any
        # older answer with the identical fixture text.
        pending = read_threads(page, origin)
        require(len(pending) == 1, "approval-thread-count")
        pending_row = pending[0]
        ordinary_codex(pending_row, "approval")
        active_id = pending_row["id"]
        active_turn = pending_row["turnId"]
        require(active_turn != prior_turn and
                (thread_id is None or active_id == thread_id), "approval-new-current-turn")
        approval_id = pending_row["approval"]["id"]
        require(isinstance(approval_id, str) and bool(approval_id), "actual-approval-id")
        pending_selection = selected_rows(page)
        require(len(pending_selection) == 1 and pending_selection[0][0] == active_id,
                "approval-selected-current-thread")
        new_turn_messages(pending_row, prior_messages, value, awaiting=True)
        expect(answers).to_have_count(len(prior_answers))
        require(ledger[before_post:] == [SEND], "unexpected-command-before-decline")
        decline = page.locator('[data-action="chat.decline"]')
        expect(decline).to_be_enabled()
        with page.expect_response(lambda r: scoped_post(r.request, origin, APPROVAL)) as decision:
            with page.expect_request(lambda r: scoped_post(r, origin, APPROVAL)) as declined:
                decline.click()
        require(decision.value.status == 200, "fixture-decision-not-accepted")
        decline_raw = declined.value.post_data_buffer
        require(isinstance(decline_raw, bytes), "actual-decline-request-body")
        decline_wire = json.loads(decline_raw)
        exact_decline = {"projectId": wire["projectId"], "threadId": active_id,
                         "turnId": active_turn, "id": approval_id, "allow": False}
        require(decline_wire == exact_decline and decline_wire["allow"] is False,
                "actual-decline-not-bound-to-current-approval")
        expect(page.locator(".chat-state .status")).to_have_text("completed")
        expect(page.locator(".approval")).to_have_count(0)
        expect(answers).to_have_count(len(prior_answers) + 1)
        expect(answers).to_have_text(prior_answers + ["OK 字"])
        answer = answers.last
        expect(answer).to_have_text("OK 字")
        answer.scroll_into_view_if_needed()
        expect(answer).to_be_in_viewport()
        expect(page.locator("#message")).to_be_editable()
        require(page.locator("#message").input_value() == "", "accepted-draft-not-cleared")
        expect(page.locator("#chat-pending")).to_be_empty()
        expect(page.locator("#chat-error")).to_be_empty()
        bounded_barrier(page)
        require(ledger[before_post:] == [SEND, APPROVAL], "unexpected-command-replay")
        actual = read_threads(page, origin)
        require(len(actual) == 1, "actual-completed-thread")
        final_row = actual[0]
        ordinary_codex(final_row, "completed")
        selected = selected_rows(page)
        actual_id = final_row["id"]
        require(actual_id == active_id and final_row["turnId"] == active_turn
                and final_row["turnId"] != prior_turn and len(selected) == 1
                and selected[0][0] == actual_id, "real-new-turn-completion-and-selection")
        if thread_id is not None:
            require(actual_id == thread_id, "follow-up-created-a-new-thread")
        suffix = new_turn_messages(final_row, prior_messages, value)
        require(final_row["messages"][:len(pending_row["messages"])] == pending_row["messages"],
                "authoritative-approval-message-prefix-changed")
        decisions = [entry.get("text") for entry in suffix if entry.get("role") == "system"]
        require(decisions == [f"Declined request {approval_id}"],
                "authoritative-decline-not-exact")
        require(final_row["approval"] is None, "authoritative-approval-not-cleared")
        # Re-check count/text after the real readback/quiet boundary too.
        expect(answers).to_have_count(len(prior_answers) + 1)
        expect(answers).to_have_text(prior_answers + ["OK 字"])
        expect(answers.last).to_be_in_viewport()
        users = [m.get("text") for m in final_row["messages"] if m.get("role") == "user"]
        accept_case(case_id, started, dict(
            inputUtf8Bytes=len(raw_utf8), inputSha256=sha(raw_utf8),
            actualRequestUtf8Bytes=len(raw), requestSha256=sha(raw),
            actualRequestMatchesPrompt=True, trustedInteraction=way,
            sendHttpStatus=reply.value.status, fixtureDeclineHttpStatus=decision.value.status,
            sendPosts=1, fixtureDeclinePosts=1, unexpectedPosts=0,
            authoritativeThreadCount=1, newThreadConfirmed=thread_id is None,
            sameSelectedThread=True if thread_id is not None else None,
            exactAuthoritativePriorPrefix=True, exactNewUserAndAssistant=True,
            exactAuthoritativeDecline=True, currentTurnDistinct=True,
            actualDeclineRequestSha256=sha(decline_raw), currentTurnSha256=sha(active_turn.encode("utf-8")),
            priorDomAnswers=len(prior_answers), finalDomAnswers=answers.count(),
            ordinaryCodexReadOnly=True, userMessages=len(users),
            observedNewAnswer="OK 字", status="completed", unsentDraftCleared=True,
        ))
        return actual, actual_id

    # ế is a precomposed three-byte scalar, not a simulated IME composition.
    base_prompt = "ế" * 21_845
    exact_prompt = base_prompt + "a"
    raw_over = base_prompt + "ab"
    escaped_over = "\\" * PROMPT_LIMIT
    escaped_correction = "\\" * 60_000
    require(len(base_prompt.encode("utf-8")) == 65_535 and
            len(exact_prompt.encode("utf-8")) == PROMPT_LIMIT and
            len(raw_over.encode("utf-8")) == PROMPT_LIMIT + 1, "unicode-boundary-precondition")
    require(len(escaped_over.encode("utf-8")) == PROMPT_LIMIT and
            len(json.dumps(escaped_over).encode("utf-8")) == FRAME_LIMIT + 2,
            "escaped-frame-boundary-precondition")
    reject(CASES[0], raw_over, RAW_NOTE, "keyboard", 0)
    reject(CASES[1], escaped_over, FRAME_NOTE, "pointer", 0)
    before, thread_id = admitted(CASES[2], exact_prompt, "keyboard", [], None)
    reject(CASES[3], raw_over, RAW_NOTE, "pointer", 1)
    admitted(CASES[4], escaped_correction, "keyboard", before, thread_id)
    require(ledger == [SEND, APPROVAL, SEND, APPROVAL], "whole-run-post-ledger")
    require(not page_errors and not unexpected and not blocked_network,
            "whole-run-network-or-renderer-error")
    report["wholeRun"] = dict(browserPosts=ledger, errorCount=len(page_errors),
                              unexpectedRequestCount=len(unexpected),
                              blockedNonLocalRequestCount=len(blocked_network))
    require([case["id"] for case in report["cases"]] == list(CASES), "complete-case-order")


def settled_form_after_input(page, value, expected_threads):
    # Existing mounted note may be visible from the preceding rejection.
    # Clear it by typing a different value into the actual textarea.
    message = page.locator("#message")
    expect(message).to_be_editable()
    draft_fill(message, value)
    note = page.locator("#chat-send-budget-note")
    note_cleared(note)
    return settled_form(page, expected_threads)


def local_only(context, origin, blocked):
    """Never fabricate a local response; prevent any unexpected egress."""
    base = urlparse(origin)

    def route_guard(route):
        url = urlparse(route.request.url)
        if (url.scheme, url.netloc) != (base.scheme, base.netloc):
            blocked.append("non-local-request")
            route.abort()
        else:
            route.continue_()

    context.route("**/*", route_guard)


def main():
    args = options()
    require(args.profile == "release", "release-build-required")
    require(re.fullmatch(r"[0-9a-f]{40}", args.revision), "exact-candidate-tree-required")
    fixture = Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
    require(fixture.stem.replace("-", "_").startswith("process_loopback_"),
            "reviewed-process-loopback-fixture-required")
    report = dict(candidateTree=args.revision, profile=args.profile, platform=platform.platform(),
                  scope="Real paired Linux Chromium + Rust + WASM + isolated stdio fixture only",
                  driverSha256=digest(Path(__file__)), helperSha256=digest(Path(__file__).with_name("browser.py")),
                  serverSha256=digest(args.server), fixtureSha256=digest(fixture),
                  assets={name: digest(args.dist / name) for name in ASSETS},
                  cases=[], complete=False, observation="Uncut video; approximate case offsets, never timing proof")
    stage = ["setup"]
    try:
        with tempfile.TemporaryDirectory(prefix="dreaming-send-budget-") as folder, sync_playwright() as pw:
            root = Path(folder)
            browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                         chromium_sandbox=True, args=["--disable-background-networking"],
                                         env=isolated(root))
            report["browser"] = browser.version
            try:
                with service(args, root, process_fixture=fixture) as (origin, token):
                    # Exactly the established paired journey pattern: no
                    # recording/tracing for login or pairing, cookie memory only.
                    auth = browser.new_page()
                    blocked_network = []
                    local_only(auth.context, origin, blocked_network)
                    context = None
                    page = None
                    try:
                        connect(auth, origin, token)
                        context = browser.new_context(viewport=VIEW,
                            record_video_dir=root, record_video_size=VIEW,
                            color_scheme="light")
                        require(not blocked_network, "unexpected-pairing-network")
                        context.add_cookies(auth.context.cookies(origin + "/api/v1/chat"))
                        local_only(context, origin, blocked_network)
                    finally:
                        auth.close()
                    try:
                        zero = time.monotonic()
                        page = context.new_page()
                        page.set_default_timeout(8_000)
                        run(page, origin, report, stage, zero, blocked_network)
                    finally:
                        context.close()
                        if page is not None:
                            video = args.out / "journey.webm"
                            page.video.save_as(video)
                            report["video"] = dict(file=video.name, bytes=video.stat().st_size,
                                sha256=digest(video), viewport=VIEW,
                                timebase="approximate monotonic offsets from new recorded page creation, not latency")
                            require(report["video"]["bytes"] > 0, "empty-video")
            finally:
                browser.close()
        require(len(report["cases"]) == len(CASES) and "video" in report, "incomplete-run")
        report["complete"] = True
    except Exception as exc:
        # No huge submitted string, headers, pairing data or external identity
        # in errors/artifacts. A partial recording must not become PASS.
        report["failure"] = dict(stage=stage[0], category=type(exc).__name__,
            oracle=str(exc) if isinstance(exc, CheckFailure) else "browser-or-fixture-error")
        raise SystemExit("Chat send budget journey incomplete; see private cases.json") from None
    finally:
        (args.out / "cases.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n",
                                            encoding="utf-8")


if __name__ == "__main__":
    main()
