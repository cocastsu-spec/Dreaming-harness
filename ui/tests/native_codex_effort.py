"""Real paired native Codex effort metadata acceptance; no provider turns.

Uses the existing isolated browser.service, paired_relay.Router loopback and
catalog_loopback stdio test executable. Only one disposable Profile metadata
create is allowed in the Save journey. Other journeys never save. No workspace
preset, launch, Send, tools, permissions, credentials, HTTP interception,
fabricated DOM events, screenshots, traces or raw private logs.
"""
import json
import os
import platform
import re
import threading
import time
from collections import Counter
from contextlib import contextmanager
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

from playwright.sync_api import Error as BrowserError
from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from paired_relay import Router

TIMEOUT = 8000
REFRESH_TIMEOUT = 25000
QUIET_MS = 250
SETTLE_MS = 500
NATIVE = ["none", "minimal", "low", "medium", "high", "xhigh"]
# The accepted unlisted-manual branch intentionally keeps its legacy three.
# A known catalog model may offer any of the separate six native levels.
MANUAL = ["low", "medium", "high"]
RAW_HIGH = ["high", "ultra", "deep"]
RAW_WITHDRAWN = ["ultra", "deep"]
RAW_ALL = [*NATIVE, "ultra", "deep"]
UNKNOWN_MODEL = "native-effort-manual-unknown"
PROFILE_ID = "t7-native-effort-metadata"
PROFILE_NAME = "T7 native effort metadata"
DRAFT = "Synthetic profile metadata only. Do not execute."
PAIR = "/api/v1/pair"
WORKSPACE = "/api/v1/workspace"
CHAT = "/api/v1/chat"
EVENTS = "/api/v1/events"
COCKPIT = "/api/v1/cockpit/refresh"
OPTIONS = "/api/v1/profile-options"
DETAIL = "/api/v1/profile-detail"
COMMANDS = "/api/v1/commands"
EDITOR = "#profile-editor"
RUNTIME = 'input[name="runtime"][value="codex"]'
REFRESH = 'header [data-action="refresh"]'
PINNED = {
    "browser.py": "7295a7bf7c7c6520dc2c81a9a231ae801119aaf9ba8beda4be4201cfb9279ada",
    "paired_relay.py": "d44850fa9b7003797ae375ff86448a183611008bf300d79cdc8f06ff117cb7a6",
    "cockpit_effort.py": "4e56ddd38bdb4e2c672f7fa4af299f59dd608a6186cab5c588a44c8ec85945db",
    "catalog_journey.py": "38df398ee3d56221dc9801cdf029bff35a1a613b88ef44447a1262698f45780b",
    "profile_model_browser.py": "66e2b207eaa833df239554354f7cb271e8c66cbfeb7ae5d4cac44674f03b0b3b",
}
FIXTURE_SOURCE = {
    "crates/providers/tests/catalog_loopback.rs": "33c2bf598277bcc5b17b5b601d8c65e1600421194d5e0e03d438c9db60ce5501",
    "crates/providers/tests/catalog_cases/empty_pages.rs": "29e4e3833e0064965f8726a2906997734881b61f701168db2f193aecba378b30",
}


class Missing(Exception):
    """A fixed non-sensitive reason that the authorized venue is absent."""


class Oracle(Exception):
    """Actual evidence contradicts the required behavior."""


def check(condition, code):
    if not condition:
        raise Oracle(code)


def require(condition, code):
    if not condition:
        raise Missing(code)


def exact(origin, event, path, method):
    req = getattr(event, "request", event)
    return req.url == origin + path and req.method == method


def body(req):
    # Only call for the current explicitly authorized synthetic metadata
    # request. Do not log or persist its contents or unrelated requests.
    value = req.post_data_json
    check(isinstance(value, dict), "metadata-request-not-an-object")
    return value


def previous_mark(page, name="dreaming:readback-dom"):
    return page.evaluate_handle("name => performance.getEntriesByName(name).at(-1)", name)


def completed_mark(page, previous, name="dreaming:readback-dom"):
    page.wait_for_function("""({prior, name}) => {
        const now = performance.getEntriesByName(name).at(-1);
        return !!now && now !== prior;
    }""", arg={"prior": previous, "name": name}, timeout=TIMEOUT)
    if name == "dreaming:readback-dom":
        expect(page.locator("#busy")).to_have_text("")


class Requests:
    """Continuously observe actual page request issuance, not response counts."""
    PATHS = {PAIR, WORKSPACE, CHAT, EVENTS, COCKPIT, OPTIONS, DETAIL, COMMANDS}

    def __init__(self, page, origin):
        self.page, self.origin = page, origin
        self.events = []
        self.intents = []
        self.create_scope = None
        self.discover_scope = None
        self.ordinary_scope = None
        page.on("request", self.record)

    def record(self, request):
        u = urlsplit(request.url)
        endpoint = f"{u.scheme}://{u.netloc}"
        category = ("outside-or-other-scheme" if endpoint != self.origin
                    else u.path if u.path in self.PATHS
                    else "other-api" if u.path.startswith("/api/") else "asset")
        self.events.append((request.method, category, request.resource_type))
        # Pairing/auth bodies are never read. Classify only these two known
        # synthetic metadata routes to fixed labels, retain no request body.
        if request.method == "POST" and category in (OPTIONS, COMMANDS):
            try:
                data = request.post_data_json
                if category == OPTIONS:
                    if self.ordinary_scope is not None and data == self.ordinary_scope:
                        label = "ordinary-options"
                    elif self.discover_scope is not None and data == self.discover_scope:
                        label = "explicit-discovery"
                    else:
                        label = "unexpected-options"
                else:
                    if (self.create_scope is not None and isinstance(data, dict)
                            and set(data) == set(self.create_scope) | {"requestId"}
                            and all(data.get(k) == v for k, v in self.create_scope.items())
                            and isinstance(data.get("requestId"), str) and data["requestId"].strip()):
                        label = "explicit-profile-create"
                    else:
                        label = "unexpected-command"
            except Exception:
                label = "unclassified-metadata-post"
            self.intents.append(label)

    @contextmanager
    def arm_create(self, scope):
        check(self.create_scope is None, "create-window-already-armed")
        self.create_scope = scope
        try:
            yield
        finally:
            self.create_scope = None

    @contextmanager
    def arm_options(self, scope):
        check(self.ordinary_scope is None, "ordinary-options-window-already-armed")
        self.ordinary_scope = scope
        try:
            yield
        finally:
            self.ordinary_scope = None

    @contextmanager
    def arm_discovery(self, scope):
        check(self.discover_scope is None, "discovery-window-already-armed")
        self.discover_scope = scope
        try:
            yield
        finally:
            self.discover_scope = None

    def quiet(self):
        for attempt in range(6):
            first = len(self.events)
            self.page.wait_for_timeout(QUIET_MS)
            if len(self.events) == first:
                return first, attempt + 1
        raise Missing("no-bounded-request-free-precondition")

    @staticmethod
    def evidence(vector):
        return [{"method": m, "pathClass": p, "resourceType": r, "count": n}
                for (m, p, r), n in sorted(vector.items())]

    def window(self, action, expected=(), *, refresh_followups=False):
        """Exact route multiset for one explicit action; always count all.

        Local windows expect zero. Workspace readback/Save may have existing
        documented GET chat/events follow-ups; expose their full tuple
        multiplicities, do not subtract them or accept any additional write.
        """
        first, attempts = self.quiet()
        wanted = Counter(expected)
        try:
            result = action()
        finally:
            self.page.wait_for_timeout(SETTLE_MS)
            actual = Counter(self.events[first:])
            coarse = Counter()
            for (method, path, _resource), n in actual.items():
                coarse[(method, path)] += n
            if refresh_followups:
                check(all(k in wanted or k in {("GET", EVENTS), ("GET", CHAT)}
                          for k in coarse), "unexpected-explicit-action-request")
                check(all(coarse[k] == n for k, n in wanted.items()),
                      "explicit-action-request-count")
            else:
                check(coarse == wanted, "unexpected-or-missing-action-request")
        return result, {"quietAttempts": attempts, "tuples": self.evidence(actual),
                        "quietMs": QUIET_MS, "postActionMs": SETTLE_MS}

    def local(self, action):
        return self.window(action)

    def post_contract(self, expected, *, complete):
        # Continuous issuance from initial navigation, including exactly one
        # normal pairing POST count (never its body). An extra POST during
        # quiet retries, heartbeat sleep or between actions is still FAIL.
        # On a HOLD/incomplete journey allow only a prefix within the
        # authorized maxima; do not force an unrun action to occur.
        actual = Counter(self.events)
        posts = Counter()
        for (method, path, _resource), n in actual.items():
            if method == "POST":
                posts[path] += n
            if path == "outside-or-other-scheme" or method not in ("GET", "POST"):
                raise Oracle("unexpected-global-network-issuance", self.evidence(actual))
        post_vector = Counter({k: n for k, n in actual.items() if k[0] == "POST"})
        intents = Counter(self.intents)
        # Save/known/unavailable only ordinary OPTIONS. One discovery is
        # allowed only for a case with two OPTIONS and no COMMANDS or
        # Cockpit refreshes. On incomplete/HOLD paths, even a metadata POST
        # that consumes an ordinary route slot is checked by intent.
        can_discover = (expected.get(OPTIONS, 0) == 2 and not expected.get(COMMANDS, 0)
                        and not expected.get(COCKPIT, 0))
        intent_maximum = {
            "ordinary-options": expected.get(OPTIONS, 0) - int(can_discover),
            "explicit-discovery": int(can_discover),
            "explicit-profile-create": expected.get(COMMANDS, 0),
        }
        if any(n > intent_maximum.get(label, 0) for label, n in intents.items()):
            raise Oracle("unexpected-global-metadata-intent", self.evidence(post_vector))
        if complete and intents != Counter({label: n for label, n in intent_maximum.items() if n}):
            raise Oracle("global-metadata-intent-incomplete", self.evidence(post_vector))
        if any(n > expected.get(path, 0) for path, n in posts.items()):
            raise Oracle("unexpected-global-post-issuance", self.evidence(post_vector))
        if complete and posts != Counter(expected):
            raise Oracle("global-post-issuance-incomplete", self.evidence(post_vector))
        return {"tuples": self.evidence(post_vector), "redactedMetadataIntents": dict(intents)}


@contextmanager
def metadata_router(efforts):
    """Existing real loopback metadata fixture, no fake app/HTTP response.

    Only synthetic upstream GETs from the Rust host. Maintain an epoch
    witness for actual /v1/models observations; no header, body or key log.
    """
    lock = threading.Lock()
    state = {"epoch": 0, "efforts": tuple(efforts), "models": []}

    class MetadataRouter(Router):
        def do_GET(self):
            with lock:
                self.efforts = list(state["efforts"])
                if self.path == "/v1/models":
                    state["models"].append((state["epoch"], tuple(self.efforts)))
            super().do_GET()

    server = ThreadingHTTPServer(("127.0.0.1", 0), MetadataRouter)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()

    def change(levels):
        with lock:
            state["epoch"] += 1
            state["efforts"] = tuple(levels)
            return state["epoch"]

    def observed(epoch, levels):
        with lock:
            return (epoch, tuple(levels)) in state["models"]

    try:
        yield {"origin": f"http://127.0.0.1:{server.server_port}",
               "change": change, "observed": observed}
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


def new_page(browser, origin, token):
    context = browser.new_context(viewport={"width": 1440, "height": 900})
    page = context.new_page()
    page.set_default_timeout(TIMEOUT)
    page.set_default_navigation_timeout(TIMEOUT)
    errors = []
    page.on("pageerror", lambda _: errors.append(True))
    requests = Requests(page, origin)
    try:
        connect(page, origin, token)
        expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
    except Exception:
        try:
            requests.post_contract({PAIR: 1}, complete=False)
        finally:
            context.close()
        raise
    return context, page, requests, errors


def workspace_readback(page, origin, requests):
    def read():
        prior = previous_mark(page)
        try:
            with page.expect_response(lambda r: exact(origin, r, WORKSPACE, "GET"),
                                      timeout=TIMEOUT) as response:
                page.locator(REFRESH).click()
            check(response.value.status == 200, "workspace-not-200")
            completed_mark(page, prior)
            expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
            result = response.value.json()
            check(isinstance(result["projectId"], str)
                  and isinstance(result["revision"], int), "workspace-identity")
            return result
        finally:
            prior.dispose()
    return requests.window(read, [("GET", WORKSPACE)], refresh_followups=True)


def boot_project(args, browser, root):
    # Separate initial host without any provider fixture or Cockpit grant.
    # A real authenticated workspace readback supplies only its project ID.
    with service(args, root) as (origin, token):
        context, page, requests, errors = new_page(browser, origin.rstrip("/"), token)
        completed = False
        try:
            snapshot, _ = workspace_readback(page, origin.rstrip("/"), requests)
            require(not snapshot["missions"], "fresh-project-required")
            check(not errors, "boot-page-error")
            completed = True
            return snapshot["projectId"]
        finally:
            try:
                page.wait_for_timeout(SETTLE_MS)
                requests.post_contract({PAIR: 1}, complete=completed)
            finally:
                context.close()


def raw_model(router, levels):
    require(router.get("source") == "cockpit-tools"
            and router.get("status") in ("available", "partial")
            and isinstance(router.get("instanceId"), str)
            and router["catalog"].get("stale") is False
            and router["catalog"].get("error") is None,
            "fresh-actual-cockpit-catalog-required")
    found = [row for row in router["catalog"]["data"] if row["id"] == Router.model]
    require(len(found) == 1, "fixture-model-not-in-actual-catalog")
    check(found[0]["reasoningEfforts"] == list(levels), "raw-metadata-changed")
    return found[0]


def router_refresh(page, origin, requests, fixture, epoch, levels, project, *, previous=None):
    # Always use the actual Cockpit control on the paired page.
    if page.locator("#router-result").count() != 1:
        require(page.locator("#nav-cockpit").count() == 1, "missing-nav-cockpit-current-selector")
        requests.local(lambda: page.locator("#nav-cockpit").click())
    require(page.locator('[data-action="cockpit.refresh"]').count() == 1,
            "missing-cockpit-refresh-current-selector")

    def refresh():
        with page.expect_response(lambda r: exact(origin, r, COCKPIT, "POST"),
                                  timeout=REFRESH_TIMEOUT) as response:
            page.locator('[data-action="cockpit.refresh"]').click()
        check(response.value.status == 200, "cockpit-refresh-not-200")
        check(body(response.value.request) == {"projectId": project}, "cockpit-refresh-scope")
        expect(page.locator("#router-result")).to_have_text("Refreshed", timeout=REFRESH_TIMEOUT)
        data = response.value.json()
        raw_model(data, levels)
        require(fixture["observed"](epoch, levels), "no-genuine-upstream-model-observation")
        if previous is not None:
            check(data["instanceId"] == previous["instanceId"], "router-instance-replaced")
            require(data["catalog"]["observedAt"] > previous["catalog"]["observedAt"],
                    "no-new-router-heartbeat")
        return data

    data, refresh_window = requests.window(refresh, [("POST", COCKPIT)])
    # The advisory raw metadata must remain visible, including unknown names.
    # The selector assertion is independent and deliberately scoped to #reasoning.
    section = page.locator("#detail-content .router-section").first
    require(section.count() == 1 and section.locator("details").count() == 1,
            "missing-advisory-current-selector")
    def advisory():
        row = section.locator("details")
        row.locator("summary").click()
        expect(row.locator("code")).to_have_text(Router.model)
        reasoning = row.locator(":scope > p").filter(has_text=re.compile(r"^Reasoning:"))
        if levels:
            expect(reasoning).to_have_count(1)
            expect(reasoning).to_be_visible()
            check(reasoning.text_content() == "Reasoning: " + ", ".join(levels),
                  "visible-raw-reasoning-not-exact")
        else:
            # A known-empty raw row must not retain any old reasoning text.
            expect(reasoning).to_have_count(0)
        row.locator("summary").click()

    _, advisory_window = requests.local(advisory)
    return data, {"refresh": refresh_window, "advisory": advisory_window,
                  "upstreamObserved": True}


def ordinary_options(reply, request, snapshot, levels=None, *, configured=True):
    check(body(request) == {"projectId": snapshot["projectId"],
                            "expectedRevision": snapshot["revision"]},
          "ordinary-profile-options-request")
    check(reply["projectId"] == snapshot["projectId"]
          and reply["revision"] == snapshot["revision"], "ordinary-profile-options-scope")
    require("localCodex" not in reply, "ordinary-native-fallback-not-established")
    matches = [r for r in reply["runtimes"] if r["id"] == "codex"]
    require(len(matches) == 1, "codex-runtime-row-required")
    row = matches[0]
    if configured:
        require(row["available"] is True and row["status"] == "cli_configured",
                "configured-fixture-runtime-required")
    else:
        require(row["available"] is False and row["status"] != "cli_configured",
                "unconfigured-runtime-required")
    if levels is not None:
        raw_model(reply["router"], levels)
    return reply


def open_profiles(page, requests):
    require(page.locator('nav [data-action="profiles"]').count() == 1,
            "missing-profiles-current-selector")
    if page.locator('aside [data-action="profile.create"]').count() != 1:
        requests.local(lambda: page.locator('nav [data-action="profiles"]').click())


def open_editor(page, origin, requests, snapshot, levels=None, *, configured=True):
    open_profiles(page, requests)
    require(page.locator('aside [data-action="profile.create"]').count() == 1,
            "missing-create-current-selector")

    def open_form():
        prior = previous_mark(page, "dreaming:choices-dom")
        try:
            authorized = {"projectId": snapshot["projectId"], "expectedRevision": snapshot["revision"]}
            with requests.arm_options(authorized), \
                    page.expect_response(lambda r: exact(origin, r, OPTIONS, "POST"),
                                         timeout=TIMEOUT) as response:
                page.locator('aside [data-action="profile.create"]').click()
            check(response.value.status == 200, "ordinary-options-not-200")
            data = ordinary_options(response.value.json(), response.value.request, snapshot,
                                    levels, configured=configured)
            completed_mark(page, prior, "dreaming:choices-dom")
            modal = page.locator(EDITOR)
            expect(modal).to_be_visible()
            require(modal.locator(RUNTIME).count() == 1, "missing-codex-radio-current-selector")
            return data
        finally:
            prior.dispose()

    options_data, opening = requests.window(open_form, [("POST", OPTIONS)])
    return page.locator(EDITOR), options_data, opening


def options_rows(modal):
    require(modal.locator("select#reasoning").count() == 1,
            "missing-reasoning-select-current-selector")
    return modal.locator("#reasoning option").evaluate_all(
        "rows => rows.map(r => ({value:r.value, disabled:r.disabled, selected:r.selected}))")


def exact_levels(modal, levels, *, selected=""):
    rows = options_rows(modal)
    check([r["value"] for r in rows if not r["disabled"]] == ["", *levels],
          "enabled-reasoning-levels-not-exact")
    check(sum(r["selected"] for r in rows) == 1, "reasoning-selection-not-unique")
    check(modal.locator("#reasoning").input_value() == selected,
          "reasoning-selection-changed")
    if selected:
        check(any(r["selected"] and r["value"] == selected and not r["disabled"]
                  for r in rows), "expected-explicit-level-not-enabled")
    check(not any(not r["disabled"] and r["value"] in ("ultra", "deep")
                  for r in rows), "unsupported-native-reasoning-enabled")


def saved_disabled(modal, selected, levels):
    rows = options_rows(modal)
    expect(modal.locator("select#reasoning")).to_be_enabled()
    check([r for r in rows if r["value"] == ""] ==
          [{"value": "", "disabled": False, "selected": False}],
          "default-not-available-unselected")
    check([r["value"] for r in rows if not r["disabled"]] == ["", *levels],
          "withdrawn-options-not-exact")
    retained = [r for r in rows if r["selected"]]
    check(retained == [{"value": selected, "disabled": True, "selected": True}]
          and modal.locator("#reasoning").input_value() == selected,
          "saved-level-not-retained-disabled")


def prepare_metadata(page, modal, requests):
    """Ordinary native radio only; no preset or authority-bearing control."""
    require(modal.locator("input#new-id").count() == 1
            and modal.locator("input#profile-name").count() == 1
            and modal.locator("#profile-prompt").count() == 1,
            "missing-create-metadata-current-selector")

    def edit():
        modal.locator("#new-id").fill(PROFILE_ID)
        modal.locator("#profile-name").fill(PROFILE_NAME)
        modal.locator("#profile-prompt").fill(DRAFT)
        require(modal.locator(RUNTIME).is_enabled(), "native-radio-not-enabled")
        modal.locator(RUNTIME).click()
        expect(modal.locator(RUNTIME)).to_be_checked()
        require(modal.locator("input#model").count() == 1,
                "native-fallback-input-not-present")
        # Choosing runtime may default to mission worktree. Set none by
        # ordinary native keys without granting any path or provisioning.
        tree = modal.locator("select#worktree")
        require(tree.locator('option[value="none"]:not([disabled])').count() == 1,
                "no-worktree-choice-unavailable")
        if tree.input_value() != "none":
            tree.focus()
            page.keyboard.press("Home")
        expect(tree).to_have_value("none")
        provider = modal.locator("#provider_instance")
        if provider.input_value() != "codex":
            provider.fill("codex")
        # Default lead / supervised. Never edit grants, skills, role or mode.
        expect(modal.locator('[data-field="profile-role"]')).to_have_value("lead")
        expect(modal.locator('[data-field="profile-mode"]')).to_have_value("supervised")
        check_native_metadata(modal)

    _, evidence = requests.local(edit)
    return evidence


def check_native_metadata(modal):
    expect(modal.locator(RUNTIME)).to_be_checked()
    expect(modal.locator("#provider_instance")).to_have_value("codex")
    expect(modal.locator("#environment")).to_have_value("project")
    expect(modal.locator("#worktree")).to_have_value("none")
    expect(modal.locator('[data-field="profile-role"]')).to_have_value("lead")
    expect(modal.locator('[data-field="profile-mode"]')).to_have_value("supervised")
    expect(modal.locator("#profile-supervises")).not_to_be_checked()
    expect(modal.locator("#grant-items fieldset, #skill-items fieldset")).to_have_count(0)
    expect(modal.locator("#profile-prompt")).to_have_value(DRAFT)


class DraftWitness:
    def __init__(self, modal):
        self.modal = modal
        self.node = modal.locator("#profile-prompt").element_handle()
        check(self.node is not None, "draft-node-missing")
        self.selection = None

    def __enter__(self):
        return self

    def establish_native_selection(self, page):
        # Actual textarea keyboard selection (not setSelectionRange or
        # injected caret), then read the exact offsets/direction only.
        self.modal.locator("#profile-prompt").focus()
        page.keyboard.press("Control+Home")
        for _ in range(5):
            page.keyboard.press("Shift+ArrowRight")
        selected = self.node.evaluate("e => [e.selectionStart,e.selectionEnd,e.selectionDirection]")
        require(selected == [0, 5, "forward"], "native-draft-selection-precondition")
        self.selection = selected

    def same(self):
        check(self.node.evaluate("e => e.isConnected && e === document.getElementById('profile-prompt')"),
              "draft-replaced")
        expect(self.modal.locator("#profile-prompt")).to_have_value(DRAFT)
        if self.selection is not None:
            check(self.node.evaluate("e => [e.selectionStart,e.selectionEnd,e.selectionDirection]")
                  == self.selection, "draft-selection-changed")
        expect(self.modal.locator("#grant-items fieldset, #skill-items fieldset")).to_have_count(0)
        expect(self.modal.locator("#profile-supervises")).not_to_be_checked()

    def __exit__(self, *_):
        self.node.dispose()


def browse_model(modal, model_id):
    toggle = modal.locator("#profile-catalog-toggle")
    require(toggle.count() == 1, "missing-native-catalog-current-selector")
    toggle.click()
    rows = modal.locator(".profile-model-choice")
    ids = [rows.nth(i).get_attribute("data-id") for i in range(rows.count())]
    require(ids.count(model_id) == 1, "requested-model-not-in-visible-catalog")
    row = rows.nth(ids.index(model_id))
    expect(row).to_be_visible()
    row.click()
    expect(modal.locator("#model")).to_have_value(model_id)


def choose_last_level(page, modal, expected):
    level = modal.locator("#reasoning")
    expect(level).to_be_enabled()
    level.focus()
    page.keyboard.press("End")
    expect(level).to_have_value(expected)
    expect(level).to_be_focused()


def manual_model(page, modal, model_id):
    require(modal.locator("input#model").count() == 1, "manual-input-not-current")
    field = modal.locator("input#model")
    field.fill(model_id)
    # Actual blur causes the model change path; no fake event.
    page.keyboard.press("Tab")
    expect(modal.locator("#model")).to_have_value(model_id)


def cancel_editor(page, modal, requests):
    _, window = requests.local(lambda: modal.get_by_role("button", name="Cancel", exact=True).click())
    expect(page.locator(EDITOR)).to_have_count(0)
    return window


def save_profile(page, origin, requests, modal, snapshot):
    expected = {"role": "lead", "provider_instance": "codex", "runtime": "codex",
                "model": Router.model, "reasoning": "high", "system_prompt": DRAFT,
                "skills": [], "grants": [], "mode": "supervised", "environment": "project",
                "worktree": "none", "supervisor_default": False}

    # Missing prerequisites are checked before any measured Save action.
    require(modal.locator("input#model").count() == 1,
            "saved-case-not-cockpit-native-fallback")
    require(not any(row["id"] == PROFILE_ID for row in snapshot["profiles"]),
            "metadata-id-already-present")
    control = modal.get_by_role("button", name="Save profile", exact=True)
    require(control.count() == 1 and control.is_enabled(), "metadata-save-control-not-enabled")
    check_native_metadata(modal)
    expect(modal.locator("#model")).to_have_value(Router.model)
    exact_levels(modal, ["high"], selected="high")

    def save():
        prior = previous_mark(page)
        try:
            authorized = {"action": "profile.create", "projectId": snapshot["projectId"],
                          "expectedRevision": snapshot["revision"],
                          "payload": {"id": PROFILE_ID, "name": PROFILE_NAME,
                                      "profileVersion": 0, "profile": expected}}
            with requests.arm_create(authorized), \
                    page.expect_response(lambda r: exact(origin, r, COMMANDS, "POST"),
                                         timeout=TIMEOUT) as response:
                modal.get_by_role("button", name="Save profile", exact=True).click()
            packet = body(response.value.request)
            check(packet["action"] == "profile.create" and packet["projectId"] == snapshot["projectId"]
                  and packet["expectedRevision"] == snapshot["revision"]
                  and isinstance(packet["requestId"], str) and packet["requestId"].strip()
                  and set(packet) == {"action", "projectId", "expectedRevision", "requestId", "payload"},
                  "create-command-not-exact")
            check(packet["payload"] == {"id": PROFILE_ID, "name": PROFILE_NAME,
                                       "profileVersion": 0, "profile": expected},
                  "create-profile-metadata-differs")
            check(response.value.status == 200, "metadata-save-not-200")
            completed_mark(page, prior)
            retained = response.value.json()
            check(retained["projectId"] == snapshot["projectId"]
                  and retained["revision"] == snapshot["revision"] + 1
                  and retained["missions"] == snapshot["missions"] == [],
                  "save-readback-revision-or-mission-differs")
            rows = [p for p in retained["profiles"] if p["id"] == PROFILE_ID]
            check(len(rows) == 1 and len(retained["profiles"]) == len(snapshot["profiles"]) + 1
                  and rows[0]["version"] == 1 and rows[0]["model"] == Router.model
                  and rows[0]["name"] == PROFILE_NAME, "saved-summary-not-exact")
            expect(page.locator(EDITOR)).to_have_count(0)
            return retained
        finally:
            prior.dispose()

    saved, window = requests.window(save, [("POST", COMMANDS)], refresh_followups=True)
    return saved, expected, window


def reopen_profile(page, origin, requests, snapshot, expected, levels):
    open_profiles(page, requests)
    row = page.locator("aside article").filter(has_text=PROFILE_NAME)
    require(row.count() == 1, "saved-profile-row-not-unique")

    def reopen():
        prior = previous_mark(page, "dreaming:choices-dom")
        try:
            authorized = {"projectId": snapshot["projectId"], "expectedRevision": snapshot["revision"]}
            with requests.arm_options(authorized), \
                    page.expect_response(lambda r: exact(origin, r, DETAIL, "POST"),
                                         timeout=TIMEOUT) as detail, \
                    page.expect_response(lambda r: exact(origin, r, OPTIONS, "POST"),
                                         timeout=TIMEOUT) as options_response:
                row.locator('[data-action="profile.edit"]').click()
            check(detail.value.status == 200 and options_response.value.status == 200,
                  "real-reopen-not-200")
            check(body(detail.value.request) == {"projectId": snapshot["projectId"],
                                                "id": PROFILE_ID, "profileVersion": 1,
                                                "expectedRevision": snapshot["revision"]},
                  "profile-detail-query-differs")
            check(detail.value.json() == expected, "persisted-metadata-not-exact")
            result = ordinary_options(options_response.value.json(), options_response.value.request,
                                      snapshot, levels)
            completed_mark(page, prior, "dreaming:choices-dom")
            expect(page.locator(EDITOR)).to_be_visible()
            return result
        finally:
            prior.dispose()

    result, window = requests.window(reopen, [("POST", DETAIL), ("POST", OPTIONS)])
    return page.locator(EDITOR), result, window


def allowed_save_and_withdrawal(page, origin, requests, fixture, project, snapshot, initial_read):
    before, raw_window = router_refresh(page, origin, requests, fixture, 0, RAW_HIGH, project)
    modal, source, open_window = open_editor(page, origin, requests, snapshot, RAW_HIGH)
    check(source["router"]["instanceId"] == before["instanceId"], "native-fallback-router-scope")
    prep = prepare_metadata(page, modal, requests)
    with DraftWitness(modal) as draft:
        _, caret_window = requests.local(lambda: draft.establish_native_selection(page))

        def choose():
            browse_model(modal, Router.model)
            exact_levels(modal, ["high"])
            expect(modal.locator("#reasoning")).to_be_focused()
            choose_last_level(page, modal, "high")
            exact_levels(modal, ["high"], selected="high")
            draft.same()

        _, choice_window = requests.local(choose)
        saved, expected, save_window = save_profile(page, origin, requests, modal, snapshot)

    epoch = fixture["change"](RAW_WITHDRAWN)
    # The stock router coalesces refresh requests for five seconds. Wait
    # bounded beyond that and require a real new observedAt + same instance
    # + actual new upstream model GET. No synthetic router response.
    page.wait_for_timeout(5250)
    withdrawn, withdraw_window = router_refresh(page, origin, requests, fixture, epoch,
                                                RAW_WITHDRAWN, project, previous=before)
    current, refresh_window = workspace_readback(page, origin, requests)
    check(refresh_window["tuples"] == initial_read["tuples"],
          "withdrawal-workspace-readback-request-vector-differs")
    check(current["projectId"] == project and current["revision"] == saved["revision"]
          and current["missions"] == [], "withdrawal-mutated-project")
    raw_model(current["router"], RAW_WITHDRAWN)
    check(current["router"]["instanceId"] == withdrawn["instanceId"],
          "workspace-router-instance-differs")
    modal, reopened, reopen_window = reopen_profile(page, origin, requests, current,
                                                     expected, RAW_WITHDRAWN)
    require(modal.locator("input#model").count() == 1 and "localCodex" not in reopened,
            "saved-disabled-fallback-not-established")
    check(reopened["router"]["instanceId"] == withdrawn["instanceId"],
          "reopened-different-router-instance")
    expect(modal.locator("#model")).to_have_value(Router.model)
    check_native_metadata(modal)
    saved_disabled(modal, "high", [])
    close_window = cancel_editor(page, modal, requests)
    return {"rawAdvisoryUnchanged": True, "validNativeHighSaved": True,
            "exactMetadataVersion": 1, "profileCreates": 1, "profileEdits": 0,
            "sameInstanceWithdrawal": True, "savedValueRetainedDisabled": True,
            "draftSelectionPreservedBeforeSave": True,
            "windows": [raw_window, open_window, prep, caret_window, choice_window, save_window,
                        withdraw_window, refresh_window, reopen_window, close_window]}


def known_and_manual(page, origin, requests, fixture, project, snapshot, raw_levels):
    router, raw_window = router_refresh(page, origin, requests, fixture, 0, raw_levels, project)
    modal, source, open_window = open_editor(page, origin, requests, snapshot, raw_levels)
    check(source["router"]["instanceId"] == router["instanceId"], "known-model-router-scope")
    prep = prepare_metadata(page, modal, requests)
    expected_levels = NATIVE if raw_levels else []
    with DraftWitness(modal) as draft:
        _, caret_window = requests.local(lambda: draft.establish_native_selection(page))

        def known():
            browse_model(modal, Router.model)
            exact_levels(modal, expected_levels)
            if expected_levels:
                expect(modal.locator("#reasoning")).to_be_focused()
                choose_last_level(page, modal, "xhigh")
                exact_levels(modal, NATIVE, selected="xhigh")
            else:
                # Known empty must not become the unknown-ID native list.
                expect(modal.locator("#reasoning")).to_be_disabled()
                expect(modal.locator("#model")).to_be_focused()
            draft.same()

        _, know_window = requests.local(known)

        def manual():
            manual_model(page, modal, UNKNOWN_MODEL)
            exact_levels(modal, MANUAL)
            choose_last_level(page, modal, "high")
            exact_levels(modal, MANUAL, selected="high")
            draft.same()

        _, manual_window = requests.local(manual)
    cancel = cancel_editor(page, modal, requests)
    return {"rawAdvisoryCount": len(raw_levels), "knownNativeLevels": expected_levels,
            "unknownManualNativeLevels": MANUAL, "knownEmptyDistinctFromUnknown": not raw_levels,
            "draftSelectionPreserved": True,
            "windows": [raw_window, open_window, prep, caret_window, know_window, manual_window, cancel]}


def discovery(page, origin, requests, snapshot, case):
    modal, _, opening = open_editor(page, origin, requests, snapshot)
    prep = prepare_metadata(page, modal, requests)
    wanted_status = {"ok": "available", "empty": "empty",
                     "signed-out": "signed_out", "wrong-id": "unavailable"}[case]
    with DraftWitness(modal) as draft:
        _, caret_window = requests.local(lambda: draft.establish_native_selection(page))

        def manual():
            manual_model(page, modal, UNKNOWN_MODEL)
            exact_levels(modal, MANUAL)
            choose_last_level(page, modal, "high")
            exact_levels(modal, MANUAL, selected="high")
            draft.same()

        _, manual_window = requests.local(manual)
        require(modal.locator("#discover-local").count() == 1
                and modal.locator("#discover-local").is_enabled(),
                "missing-discovery-current-selector")

        def discover():
            authorized = {"projectId": snapshot["projectId"], "expectedRevision": snapshot["revision"],
                          "discoverLocalCodex": True}
            with requests.arm_discovery(authorized), \
                    page.expect_response(lambda r: exact(origin, r, OPTIONS, "POST"),
                                         timeout=REFRESH_TIMEOUT) as response:
                modal.locator("#discover-local").click()
            check(response.value.status == 200, "discovery-not-200")
            check(body(response.value.request) == {"projectId": snapshot["projectId"],
                                                 "expectedRevision": snapshot["revision"],
                                                 "discoverLocalCodex": True},
                  "discovery-request-differs")
            reply = response.value.json()
            check(reply["projectId"] == snapshot["projectId"]
                  and reply["revision"] == snapshot["revision"] and "router" not in reply,
                  "discovery-scope-differs")
            local = reply["localCodex"]
            check(local["source"] == "codex-app-server" and local["status"] == wanted_status,
                  "discovery-actual-status-differs")
            # The explicit discovery path has no ordinary choices-dom mark.
            # Fresh settled note + enabled discovery button prove the reply
            # was applied instead of inspecting a stale/loading selector.
            settled_note = {"ok": "not listed", "empty": "no available models",
                            "signed-out": "Sign in", "wrong-id": "unavailable"}[case]
            expect(modal.locator("#model-note")).to_contain_text(settled_note, timeout=TIMEOUT)
            expect(modal.locator("#discover-local")).to_be_enabled()
            expect(modal.locator("#model")).to_be_focused()
            draft.same()
            return local

        local, discovered = requests.window(discover, [("POST", OPTIONS)])
        if case == "ok":
            models = local["models"]
            check([(m["id"], m["reasoning"], m.get("defaultReasoning")) for m in models]
                  == [("alpha", ["medium", "high"], "medium"), ("beta", [], None)],
                  "stock-local-model-observation-differs")
            require(modal.locator("select#model").count() == 1,
                    "missing-local-select-current-selector")
            expect(modal.locator("#model-note")).to_contain_text(
                "not listed", timeout=TIMEOUT)
            # Unknown typed request does not silently become another model.
            expect(modal.locator("#model")).to_have_value(UNKNOWN_MODEL)
            check(modal.locator("#model option:checked").evaluate("r => r.disabled"),
                  "unknown-model-not-disabled-retained")
            saved_disabled(modal, "high", [])

            def alpha():
                browse_model(modal, "alpha")
                exact_levels(modal, ["medium", "high"])
                expect(modal.locator("#reasoning")).to_be_focused()
                choose_last_level(page, modal, "high")
                exact_levels(modal, ["medium", "high"], selected="high")
                draft.same()

            _, alpha_window = requests.local(alpha)

            def beta():
                browse_model(modal, "beta")
                exact_levels(modal, [])
                expect(modal.locator("#reasoning")).to_be_disabled()
                expect(modal.locator("#model")).to_be_focused()
                draft.same()

            _, beta_window = requests.local(beta)
            local_windows = [alpha_window, beta_window]
        else:
            check(local["models"] == [], "failed-discovery-had-native-models")
            require(modal.locator("input#model").count() == 1,
                    "missing-error-fallback-current-selector")
            text = {"empty": "no available models", "signed-out": "Sign in",
                    "wrong-id": "unavailable"}[case]
            expect(modal.locator("#model-note")).to_contain_text(text, timeout=TIMEOUT)
            expect(modal.locator("#model")).to_have_value(UNKNOWN_MODEL)
            expect(modal.locator("#profile-catalog-toggle")).to_have_count(0)
            saved_disabled(modal, "high", [])
            draft.same()
            local_windows = []
        check("PRIVATE-FIXTURE" not in modal.inner_text(), "private-fixture-metadata-visible")
    cancel = cancel_editor(page, modal, requests)
    return {"discoveryStatus": wanted_status, "exactDiscoveryPosts": 1,
            "nativeTurnOrSend": False, "draftSelectionPreserved": True,
            "windows": [opening, prep, caret_window, manual_window,
                                                  discovered, *local_windows, cancel]}


def unavailable_native(page, origin, requests, fixture, project, snapshot):
    _, advisory = router_refresh(page, origin, requests, fixture, 0, RAW_HIGH, project)
    modal, _, opening = open_editor(page, origin, requests, snapshot, RAW_HIGH, configured=False)
    expect(modal.locator(RUNTIME)).to_be_disabled()
    expect(modal.locator('input[name="runtime"][value="planning"]')).to_be_checked()
    expect(modal.locator("#discover-local")).to_have_count(0)
    cancel = cancel_editor(page, modal, requests)
    return {"advisoryStillVisible": True, "nativeUnavailableNotEnabled": True,
            "windows": [advisory, opening, cancel]}


def case_run(args, browser, fixture_bin, home, name, kind, levels=None, catalog_case=None):
    home.mkdir()
    if kind == "save":
        planned_posts = {PAIR: 1, COCKPIT: 2, OPTIONS: 2, COMMANDS: 1, DETAIL: 1}
    elif kind in ("known", "unavailable"):
        planned_posts = {PAIR: 1, COCKPIT: 1, OPTIONS: 1}
    else:
        planned_posts = {PAIR: 1, OPTIONS: 2}

    def journey(origin, token, project=None, fixture=None):
        origin = origin.rstrip("/")
        context, page, requests, errors = new_page(browser, origin, token)
        done = False
        result = None
        try:
            initial_snapshot, initial = workspace_readback(page, origin, requests)
            require(not initial_snapshot["missions"], "disposable-project-scope-required")
            if project is not None:
                require(initial_snapshot["projectId"] == project, "disposable-project-scope-required")
            if kind == "save":
                result = allowed_save_and_withdrawal(page, origin, requests,
                                                      fixture, project, initial_snapshot, initial)
            elif kind == "known":
                result = known_and_manual(page, origin, requests,
                                            fixture, project, initial_snapshot, levels)
            elif kind == "unavailable":
                result = unavailable_native(page, origin, requests, fixture, project, initial_snapshot)
            else:
                result = discovery(page, origin, requests, initial_snapshot, catalog_case)
            check(not errors, "page-error")
            result["initialWorkspaceReadback"] = initial
            done = True
            return {"id": name, "status": "PASS", "evidence": result}
        finally:
            # Every issued POST on this real page since navigation is
            # checked, including gaps outside per-action windows. If the
            # case stopped early, extra POSTs still fail; an unrun planned
            # action never becomes a fabricated missing request.
            try:
                page.wait_for_timeout(SETTLE_MS)
                posts = requests.post_contract(planned_posts, complete=done)
                if done:
                    result["wholeJourneyPostIssuance"] = posts
                    check(not errors, "page-error")
            finally:
                context.close()

    if kind in ("save", "known", "unavailable"):
        project = boot_project(args, browser, home)
        # Existing synthetic read-only grant; codex=false explicitly denies
        # routed execution even though a catalog fixture binary is configured
        # for separate native profile metadata/discovery.
        with metadata_router(levels) as fixture:
            grant = {"projectId": project, "origin": fixture["origin"], "serviceId": "test-service",
                     "credentialRef": "DREAMING_COCKPIT_KEY_TEST",
                     "expiresAt": int(time.time()) + 180, "ttlSeconds": 60, "codex": False}
            configured = kind != "unavailable"
            with service(args, home, process_fixture=fixture_bin if configured else None,
                         catalog_case="ok" if configured else None, cockpit=grant) as (origin, token):
                return journey(origin, token, project, fixture)
    else:
        with service(args, home, process_fixture=fixture_bin, catalog_case=catalog_case) as (origin, token):
            return journey(origin, token)


def main():
    args = options()
    if args.profile != "release" or not re.fullmatch("[0-9a-f]{40}", args.revision):
        raise SystemExit("Use exact integrated Release artifact and full revision")
    try:
        here = Path(__file__).resolve().parent
        if any(digest(here / name) != sha for name, sha in PINNED.items()):
            raise SystemExit("Exact reference driver mismatch")
        root = here.parent.parent
        if any(digest(root / path) != sha for path, sha in FIXTURE_SOURCE.items()):
            raise SystemExit("Exact catalog fixture source mismatch")
        fixture = Path(os.environ["DREAMING_CATALOG_FIXTURE"]).resolve(strict=True)
        if not fixture.is_file() or not fixture.stem.replace("-", "_").startswith("catalog_loopback_"):
            raise SystemExit("Use the reviewed catalog_loopback test executable")
    except (OSError, KeyError):
        raise SystemExit("Exact fixture/harness unavailable") from None
    report = {
        "candidate": args.revision, "profile": args.profile, "os": platform.platform(),
        "serverSha256": digest(args.server), "wasmSha256": digest(args.dist / "dreaming_web_bg.wasm"),
        "cssSha256": digest(args.dist / "app.css"), "catalogFixtureSha256": digest(fixture),
        "driverSha256": digest(Path(__file__)),
        "sourceScope": "real isolated Rust host and existing synthetic metadata fixture; no turn",
        "cases": [],
        "separateNotRun": ["real provider/live login/model execution; Windows/WebView2/AT/video",
                           "all six via actual native discovery (stock fixture offers alpha medium/high and beta empty)",
                           "subprocess absence counter; Save path observes no discovery/turn request but does not instrument process launch"],
    }
    journeys = [
        ("raw-high-advisory-native-valid-save-withdrawal", "save", RAW_HIGH, None),
        ("raw-six-allowed-native-and-manual-unknown", "known", RAW_ALL, None),
        ("known-empty-distinct-from-manual-unknown", "known", [], None),
        ("discovery-available-alpha-and-fixed-beta", "discovery", None, "ok"),
        ("discovery-empty-no-stale-fallback", "discovery", None, "empty"),
        ("discovery-signed-out-no-stale-fallback", "discovery", None, "signed-out"),
        ("discovery-mismatched-id-error-no-stale-fallback", "discovery", None, "wrong-id"),
        ("router-advisory-with-native-unavailable", "unavailable", RAW_HIGH, None),
    ]
    try:
        with TemporaryDirectory(prefix="native-codex-effort-") as folder, sync_playwright() as pw:
            root = Path(folder)
            browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                         chromium_sandbox=True, env=isolated(root),
                                         args=["--disable-background-networking"])
            report["browser"] = browser.version
            try:
                for name, kind, levels, case in journeys:
                    try:
                        outcome = case_run(args, browser, fixture, root / name, name, kind, levels, case)
                    except Missing as err:
                        outcome = {"id": name, "status": "NOT_RUN", "reason": err.args[0]}
                    except Oracle as err:
                        outcome = {"id": name, "status": "FAIL", "reason": err.args[0]}
                        if len(err.args) == 2:
                            outcome["observedRequestTuples"] = err.args[1]
                    except (BrowserError, AssertionError):
                        outcome = {"id": name, "status": "FAIL", "reason": "browser-or-dom-assertion"}
                    except Exception:
                        outcome = {"id": name, "status": "FAIL", "reason": "fixture-or-driver-error"}
                    report["cases"].append(outcome)
            finally:
                browser.close()
    except Exception:
        completed = {row["id"] for row in report["cases"]}
        report["cases"].extend({"id": name, "status": "NOT_RUN",
                                "reason": "runner-or-harness-unavailable"}
                               for name, _, _, _ in journeys if name not in completed)
    finally:
        (args.out / "native-codex-effort.json").write_text(
            json.dumps(report, indent=2) + "\n", encoding="utf-8")
    if len(report["cases"]) != len(journeys) or any(row["status"] != "PASS" for row in report["cases"]):
        raise SystemExit("Native effort acceptance incomplete; see redacted report")


if __name__ == "__main__":
    main()
