"""Real paired Rust/WASM Mission phase-count journey, Linux fixture only.

Requires an externally qualified matching Release source/build kit. Reuses
the byte-exact inert H7 lifecycle test actor, not a provider, fake API, Store
seed, or new runtime. A fixture-only supervised team requests tracked sample
permissions; the actual setup gate is declined, NEVER approved. The only
engineer proposal resides in the preexisting script and must not run.

Exercises awaiting_approval -> blocked at the same Running lifecycle, actual
peer revision retirement and terminal exclusion. Recovery and review-limit
are explicitly NOT_RUN; no live-provider, Windows, timing or native IME claim.
Pairing and fixture provisioning are off-video.
"""
from collections import Counter
import hashlib
import json
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tempfile
import time
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service

VIEWPORT = {"width": 1370, "height": 900}
ASSETS = ("index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm")
GETS = {"/", "/index.html", "/favicon.ico", "/brand.png",
        "/api/v1/workspace", "/api/v1/chat", "/api/v1/events"} | {
            "/" + name for name in ASSETS}
WORKSPACE = "/api/v1/workspace"
EVENTS = "/api/v1/events"
COMMAND = "/api/v1/commands"
MARK = "dreaming:readback-dom"
OBJECTIVE = "Lifecycle sentinel A"
ROLE_IDS = ("lead", "engineer", "reviewer")
ACTOR_SOURCE = "crates/server/tests/h7_slp_lifecycle.rs"
ACTOR_SOURCE_SHA = "bdef9ce968f762ab748bd22181f19adf470ec662438f4763cfe61da166712776"
ACTOR_SHA = "bf9a73c396a6bf0a192962aac31ed49a38fe529f8692e7e6ffa1d943dfcff000"
CASE_IDS = (
    "mission-runtime-reported-awaiting-approval",
    "mission-runtime-peer-revision-retires-old-phases",
    "mission-runtime-declined-blocked-same-lifecycle",
    "mission-runtime-terminal-excludes-phase-counts",
)


class OracleError(Exception):
    """Only fixed oracle names; never dump tokens, paths, request or profile data."""


def require(condition, oracle):
    if not condition:
        raise OracleError(oracle)


def raw_hash(raw):
    return hashlib.sha256(raw).hexdigest()


def stream_hash(path):
    out = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1024 * 1024), b""):
            out.update(block)
    return out.hexdigest()


def actor(root):
    # Reuse the exact existing Rust fixture literal, not a newly invented
    # protocol script. The build/source kit must include the pinned test source.
    source = (Path(__file__).resolve().parents[2] / ACTOR_SOURCE).read_bytes()
    require(len(source) == 17960 and raw_hash(source) == ACTOR_SOURCE_SHA,
            "exact-h7-actor-source-required")
    opening = b'const ACTOR: &str = r#"'
    require(source.count(opening) == 1, "unambiguous-h7-actor-literal-required")
    tail = source.split(opening, 1)[1]
    require(b'"#;' in tail, "h7-literal-end-missing")
    script = tail.split(b'"#;', 1)[0]
    require(len(script) == 2867 and raw_hash(script) == ACTOR_SHA,
            "exact-h7-actor-bytes-required")
    path = root / "fixture-codex"
    path.write_bytes(script)
    path.chmod(0o700)
    require(digest(path) == ACTOR_SHA, "fixture-actor-copy-mismatch")
    return path


def git(root, project, *args):
    env = isolated(root)
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL="/dev/null")
    result = subprocess.run(["/usr/bin/git", "-c", "core.hooksPath=/dev/null",
                             "-c", "user.name=Disposable fixture",
                             "-c", "user.email=fixture@example.invalid",
                             "-c", "core.autocrlf=false", *args],
                            cwd=project, env=env, check=True, capture_output=True, timeout=10)
    return result.stdout


def repo_witness(root, project):
    return {
        "head": git(root, project, "rev-parse", "HEAD"),
        "refs": git(root, project, "for-each-ref", "--format=%(refname)%00%(objectname)"),
        "worktrees": git(root, project, "worktree", "list", "--porcelain", "-z"),
        "status": git(root, project, "status", "--porcelain=v1", "-z", "--untracked-files=all"),
        "tracked": git(root, project, "ls-files", "--stage", "-z"),
        "sample": (project / "sample.txt").read_bytes(),
    }


def seed_repo(root):
    project = root / "Dreaming demo β"
    project.mkdir()
    (project / "sample.txt").write_bytes(b"fixture\n")
    git(root, project, "init", "--quiet", "--template=")
    git(root, project, "add", "--", "sample.txt")
    git(root, project, "commit", "-qm", "fixture")
    baseline = repo_witness(root, project)
    require(baseline["status"] == b"", "disposable-git-not-clean")
    return project, baseline


def snapshot(context, origin, endpoint=WORKSPACE, expected=200):
    response = context.request.get(origin + endpoint)
    try:
        require(response.status == expected, "authenticated-readback-status")
        value = response.json()
        require(isinstance(value, dict), "authenticated-readback-object")
        return value
    finally:
        response.dispose()


def setup_profile(role):
    grants = [{"capability": "read", "resource": "tracked:sample.txt"}]
    if role == "engineer":
        grants.append({"capability": "write", "resource": "tracked:sample.txt"})
    return {"id": role, "name": role, "profileVersion": 0,
            "profile": {"role": role, "runtime": "codex", "provider_instance": "codex",
                        "model": "fixture", "reasoning": None, "mode": "supervised",
                        "system_prompt": "fixture", "skills": [], "grants": grants,
                        "worktree": "mission", "environment": "project",
                        "supervisor_default": False}}


def provision(context, origin):
    state = snapshot(context, origin)
    require(not state["missions"] and
            {"profile.create", "start", "stop", "mission.approval"}.issubset(state["capabilities"]),
            "initial-owner-fixture-scope")
    project = state["projectId"]
    require(not any(p["id"] in ROLE_IDS for p in state["profiles"]),
            "unexpected-existing-fixture-profiles")
    setup = []
    for role in ROLE_IDS:
        command = {"requestId": str(uuid4()), "action": "profile.create",
                   "projectId": project, "expectedRevision": state["revision"],
                   "payload": setup_profile(role)}
        response = context.request.post(origin + COMMAND, data=command, headers={"Origin": origin})
        try:
            require(response.status == 200, "exact-fixture-profile-create-not-accepted")
            updated = response.json()
        finally:
            response.dispose()
        require(updated["projectId"] == project and updated["revision"] == state["revision"] + 1
                and not updated["missions"], "fixture-profile-create-revision")
        matching = [p for p in updated["profiles"] if p["id"] == role]
        require(len(matching) == 1 and matching[0]["version"] == 1
                and matching[0]["role"] == role and matching[0]["provider"] == "codex"
                and matching[0]["model"] == "fixture", "exact-fixture-profile-not-created")
        setup.append({"action": "profile.create", "role": role, "status": 200})
        state = updated
    readback = snapshot(context, origin)
    require(readback["projectId"] == project and readback["revision"] == state["revision"]
            and readback["profiles"] == state["profiles"] and not readback["missions"],
            "profile-provision-readback")
    lead = next(p for p in readback["profiles"] if p["id"] == "lead")
    eligibility = lead.get("eligibility") or {}
    require(lead["version"] == 1 and eligibility.get("canStart") is True
            and eligibility.get("runtime") == "codex" and eligibility.get("reason") == "native_ready",
            "fixture-native-lead-not-admissible")
    require(snapshot(context, origin, "/api/v1/chat")["threads"] == [],
            "setup-unexpected-chat-thread")
    return readback, setup


def local_url(origin, actual):
    a, b = urlsplit(origin), urlsplit(actual)
    require((a.scheme, a.netloc) == (b.scheme, b.netloc)
            and not b.username and not b.password and not b.query, "outside-or-query-request")
    return b.path


class Traffic:
    """Real page traffic, guard exact admitted actions, never synthesize replies."""
    def __init__(self, context, origin):
        self.context, self.origin = context, origin
        self.names, self.requests, self.responses = {}, [], []
        self.errors, self.pending, self.armed, self.forwarded = [], Counter(), None, []
        self.request_ids = set()
        context.route("**/*", self.guard)

    def page(self, page, name):
        self.names[page] = name
        page.on("pageerror", lambda _error: self.errors.append("renderer-error"))
        page.on("request", lambda req: self.started(name, req))
        page.on("response", lambda res: self.responded(name, res))
        page.on("requestfinished", lambda req: self.finished(name, req))
        page.on("requestfailed", lambda req: self.failed(name, req))
        page.set_default_timeout(8000)

    def entry(self, name, request):
        try:
            return name, request.method, local_url(self.origin, request.url)
        except OracleError:
            self.errors.append("unexpected-origin-or-query")
            return name, request.method, "<outside>"

    def started(self, name, req):
        entry = self.entry(name, req)
        self.requests.append(entry)
        if entry[2] != EVENTS:
            self.pending[entry] += 1

    def responded(self, name, res):
        entry = self.entry(name, res.request)
        self.responses.append((*entry, res.status))
        if entry[2] != "/favicon.ico" and res.status not in (200, 304):
            self.errors.append("unexpected-http-status")

    def finished(self, name, req):
        entry = self.entry(name, req)
        if entry[2] != EVENTS:
            if self.pending[entry] <= 0:
                self.errors.append("unmatched-finished-request")
                return
            self.pending[entry] -= 1
            if not self.pending[entry]:
                del self.pending[entry]

    def failed(self, name, req):
        entry = self.entry(name, req)
        # Disconnection of EventSource at page/context shutdown is not a
        # finite-request failure. During observations check connected status.
        if entry[2] != EVENTS:
            self.errors.append("finite-request-failed")
            self.finished(name, req)

    def guard(self, route):
        req = route.request
        try:
            path = local_url(self.origin, req.url)
            name = self.names.get(req.frame.page)
            require(name is not None, "unexpected-page-request")
            if req.method == "GET":
                require(path in GETS, "unexpected-read-route")
            else:
                require(req.method == "POST" and path == COMMAND and self.armed is not None,
                        "unexpected-mutation")
                want_name, expected = self.armed
                body = req.post_data_json
                require(name == want_name and isinstance(body, dict)
                        and set(body) == set(expected) | {"requestId"}, "command-envelope-mismatch")
                request_id = body.get("requestId")
                require(isinstance(request_id, str) and bool(re.fullmatch(
                    r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", request_id))
                    and request_id not in self.request_ids, "command-id-not-unique")
                require({key: body[key] for key in expected} == expected,
                        "command-scope-or-payload-mismatch")
                self.request_ids.add(request_id)
                self.armed = None
                self.forwarded.append((name, expected["action"]))
            route.continue_()
        except Exception:
            self.errors.append("blocked-unexpected-request")
            route.abort()

    def quiet(self, page, timeout=10):
        deadline = time.monotonic() + timeout
        previous, since = len(self.requests), None
        while time.monotonic() < deadline:
            require(not self.errors, "network-or-renderer-error")
            if self.pending or len(self.requests) != previous:
                previous, since = len(self.requests), None
            elif since is None:
                since = time.monotonic()
            elif time.monotonic() - since >= .35:
                return
            page.wait_for_timeout(25)
        raise OracleError("no-settled-real-request-window")

    def count(self, name, method, path):
        return self.requests.count((name, method, path))

    def command(self, page, name, expected, button):
        self.quiet(page)
        require(self.armed is None, "previous-command-not-consumed")
        before = self.count(name, "POST", COMMAND)
        prior = page.evaluate_handle("performance.getEntriesByName('" + MARK + "').at(-1)")
        self.armed = (name, expected)
        try:
            with page.expect_response(lambda response: response.request.method == "POST"
                                      and response.url == self.origin + COMMAND) as reply:
                button.click()
            require(reply.value.status == 200 and self.armed is None, "real-command-not-accepted")
            data = reply.value.json()
            page.wait_for_function("""prior => {
                const current=performance.getEntriesByName('dreaming:readback-dom').at(-1);
                return current && current !== prior;
            }""", arg=prior)
            expect(page.locator("#busy")).to_be_empty()
            require(self.count(name, "POST", COMMAND) == before + 1
                    and not self.errors, "command-replayed-or-renderer-error")
            return data
        finally:
            prior.dispose()
            self.armed = None

    def refresh(self, page, name):
        self.quiet(page)
        expect(page.locator("#busy")).to_be_empty()
        count = self.count(name, "GET", WORKSPACE)
        prior = page.evaluate_handle("performance.getEntriesByName('" + MARK + "').at(-1)")
        try:
            with page.expect_response(lambda response: response.request.method == "GET"
                                      and response.url == self.origin + WORKSPACE) as reply:
                page.get_by_role("button", name="Refresh workspace", exact=True).click()
            require(reply.value.status == 200, "real-workspace-refresh-not-200")
            data = reply.value.json()
            page.wait_for_function("""prior => {
                const current=performance.getEntriesByName('dreaming:readback-dom').at(-1);
                return current && current !== prior;
            }""", arg=prior)
            expect(page.locator("#busy")).to_be_empty()
            expect(page.locator("#updates[data-pending]")).to_have_count(0)
            expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
            self.quiet(page)
            require(self.count(name, "GET", WORKSPACE) == count + 1,
                    "extra-workspace-refresh")
            return data
        finally:
            prior.dispose()


def row(workspace, project, mission_id=None):
    require(workspace["projectId"] == project and len(workspace["missions"]) == 1,
            "wrong-owner-mission-scope")
    mission = workspace["missions"][0]
    require(mission["objective"] == OBJECTIVE and isinstance(mission["id"], str)
            and (mission_id is None or mission["id"] == mission_id),
            "unmatched-fixture-mission")
    lead = mission.get("leadProfile") or {}
    require(lead.get("profileId") == "lead" and lead.get("profileVersion") == 1
            and lead.get("runtime") == "codex", "unexpected-mission-lead-pin")
    return mission


def wait_gate(page, origin, project, mission_id):
    deadline = time.monotonic() + 12
    reads = 0
    while time.monotonic() < deadline:
        data = snapshot(page.context, origin)
        reads += 1
        mission = row(data, project, mission_id)
        execution = mission.get("execution") or {}
        phase = execution.get("phase")
        if mission["status"] == "running" and phase == "awaiting_approval":
            gate = execution.get("approval") or {}
            require(isinstance(gate.get("id"), str) and gate["id"]
                    and "Create private Git checkout" in gate.get("summary", ""),
                    "expected-real-setup-gate-missing")
            return data, mission, reads
        require(phase not in ("blocked", "blocked.review_limit", "recovery", "completed", "stopped"),
                "fixture-did-not-reach-real-gate")
        page.wait_for_timeout(75)
    raise OracleError("fixture-gate-not-observed")


def scoped_command(project, mission, action, payload):
    return {"action": action, "projectId": project, "missionId": mission["id"],
            "expectedRevision": mission["revision"], "generation": mission["generation"],
            "payload": payload}


def visible(locator):
    locator.scroll_into_view_if_needed()
    expect(locator).to_be_visible()
    expect(locator).to_be_in_viewport(ratio=.95)


def current_activity(page):
    expect(page.locator("#toggle-inspector")).to_have_attribute("aria-expanded", "true")
    expect(page.locator("#detail-tab-tasks")).to_have_attribute("aria-pressed", "true")
    surface = page.locator("#runtime-activity-summary")
    expect(surface).to_have_count(1)
    return surface


def open_activity(page):
    if page.locator("#toggle-inspector").get_attribute("aria-expanded") != "true":
        page.get_by_role("button", name="Toggle details", exact=True).click()
    tasks = page.locator("#detail-tab-tasks")
    if tasks.get_attribute("aria-pressed") != "true":
        tasks.click()
    return current_activity(page)


def excluded_private(summary, mission):
    html = summary.inner_text()
    key = summary.get_attribute("data-state")
    execution = mission.get("execution") or {}
    gate = execution.get("approval") or {}
    private = [mission["id"], mission["objective"], gate.get("id"), gate.get("summary"),
               execution.get("error"), execution.get("receipt"), "awaiting_approval",
               "blocked.review_limit"]
    require(all(value not in html and value not in key for value in private if value),
            "runtime-summary-exposes-private-or-raw-phase")
    require(bool(re.fullmatch(r"(None|Some\(\[\d+, \d+, \d+, \d+\]\))/"
                              r"(None|Some\(\[\d+, \d+, \d+, \d+\]\))(?:/\[\d+, \d+, \d+\])?", key)),
            "runtime-summary-key-not-counts-only")
    return key


def running_counts(page, mission, attitude):
    summary = current_activity(page)
    for name, expected in (("planning", 0), ("running", 1), ("integrating", 0), ("stopping", 0)):
        expect(summary.locator("#runtime-mission-" + name)).to_have_text(str(expected))
    expect(summary.locator("#runtime-mission-phases-label")).to_have_text("Reported execution phases")
    for name, expected in zip(("approval", "blocked", "recovery"), attitude):
        loc = summary.locator("#runtime-mission-phase-" + name)
        expect(loc).to_have_text(str(expected))
        # Geometry is on the actual desktop Chromium viewport.
        visible(loc)
    notice = summary.get_by_text(
        "Included in the lifecycle totals above. A reported phase is not proof of an available approval, active worker or live execution.",
        exact=True)
    visible(notice)
    expect(summary.locator("#runtime-missions-unavailable")).to_have_count(0)
    key = excluded_private(summary, mission)
    expected_suffix = "/Some([0, 1, 0, 0])/" + str(list(attitude))
    require(key.endswith(expected_suffix), "wrong-visible-reported-count-key")
    return key


def unchanged_fixture(root, project, initial):
    require(repo_witness(root, project) == initial, "fixture-git-content-or-registration-changed")
    require((root / "all-turns").read_bytes() == b"turn\n"
            and (root / "received-turns").read_bytes() == b"plan-A\n",
            "unexpected-engineer-reviewer-or-repeat-delivery")
    require(digest(root / "fixture-codex") == ACTOR_SHA, "fixture-actor-changed")


def stale_retired(page, mount, previous, revision, mission, gate, traffic, baseline):
    hint = page.locator("#updates[data-pending]")
    expect(hint).to_have_text("Workspace changed. Refresh")
    expect(hint).to_have_attribute("data-pending", str(revision))
    expect(hint).to_have_attribute("data-channel", "connected")
    summary = current_activity(page)
    require(mount.evaluate("e => e.isConnected && e === document.getElementById('runtime-activity-summary')"),
            "stale-summary-remounted-instead-of-retired")
    expect(summary.locator("#runtime-missions-unavailable")).to_have_text(
        "Mission status needs a fresh workspace read.")
    visible(summary.locator("#runtime-missions-unavailable"))
    expect(summary.locator("#runtime-mission-phases-label,[id^=runtime-mission-phase-],#runtime-mission-running")).to_have_count(0)
    key = excluded_private(summary, mission)
    require(key != previous and key.endswith("/None"), "stale-count-key-not-retired")
    expect(page.locator("main .status").first).to_have_text("running")
    # Actual peer decline may leave a stale gated Mission record elsewhere;
    # the summary is the only target. Do not mistake its absence for a grant.
    require(gate not in summary.inner_text() and gate not in key, "stale-gate-id-leaked")
    traffic.quiet(page)
    require(traffic.count("primary", "GET", WORKSPACE) == baseline,
            "unexpected-auto-workspace-read-while-inspector-open")
    return key


def journey(primary, peer, origin, state, traffic, root, project, initial, case):
    owner = state["projectId"]
    primary.goto(origin, wait_until="domcontentloaded")
    expect(primary.locator("nav")).to_be_visible()
    expect(primary.locator("#updates")).to_have_attribute("data-channel", "connected")
    require(primary.locator("#updates").get_attribute("data-pending") is None,
            "initial-stale-workspace")
    primary.locator("#lead").select_option("lead")
    expect(primary.locator("#lead")).to_have_value("lead")
    expect(primary.get_by_role("button", name="Start mission", exact=True)).to_be_enabled()
    primary.locator("#objective").fill(OBJECTIVE)
    start = {"action": "start", "projectId": owner, "expectedRevision": state["revision"],
             "payload": {"objective": OBJECTIVE, "profileId": "lead", "profileVersion": 1}}
    started = traffic.command(primary, "primary", start,
                              primary.get_by_role("button", name="Start mission", exact=True))
    first = row(started, owner)
    mission_id = first["id"]
    require(started["revision"] > state["revision"], "start-revision-not-advanced")
    expect(primary.locator("#mission-title")).to_have_text(OBJECTIVE)
    open_activity(primary)
    _gate_read, _gate, polls = wait_gate(primary, origin, owner, mission_id)
    accepted = traffic.refresh(primary, "primary")
    gate_mission = row(accepted, owner, mission_id)
    require(gate_mission["status"] == "running"
            and gate_mission["execution"]["phase"] == "awaiting_approval",
            "accepted-gate-readback-not-running")
    gate = gate_mission["execution"]["approval"]["id"]
    require(isinstance(gate, str) and gate, "gate-identity-not-exact")
    expect(primary.locator("main .status").first).to_have_text("running")
    expect(primary.locator("main [aria-label='Mission approval']")).to_be_visible()
    awaiting = running_counts(primary, gate_mission, (1, 0, 0))
    unchanged_fixture(root, project, initial)
    require(traffic.forwarded == [("primary", "start")], "unexpected-pre-gate-command")
    case("mission-runtime-reported-awaiting-approval",
         "Start the fixed supervised Mission using the exact local inert actor; read actual awaiting setup gate and Tasks summary.",
         "One Running, one reported awaiting approval, zero Blocked/Recovery; actual owner row and numeric key, no worktree mutation or worker execution beyond the Lead plan.",
         observedLifecycle="running", phaseCounts=[1, 0, 0], displayKey=awaiting,
         actualReadbackPolls=polls, gitUnchanged=True, fixtureLeadPlanTurns=1)

    peer.goto(origin, wait_until="domcontentloaded")
    expect(peer.locator("nav")).to_be_visible()
    expect(peer.locator("#updates")).to_have_attribute("data-channel", "connected")
    peer.locator("nav .row").filter(has_text=OBJECTIVE).click()
    expect(peer.locator("main .status").first).to_have_text("running")
    expect(peer.locator("#mission-title")).to_have_text(OBJECTIVE)
    expect(peer.get_by_role("button", name="Decline", exact=True)).to_be_enabled()
    expect(peer.get_by_role("button", name="Approve once", exact=True)).to_be_enabled()
    sibling_read = snapshot(peer.context, origin)
    require(row(sibling_read, owner, mission_id) == gate_mission
            and sibling_read["revision"] == accepted["revision"], "peer-gate-scope-changed")
    traffic.quiet(primary)
    before = traffic.count("primary", "GET", WORKSPACE)
    mount = current_activity(primary).element_handle()
    decline = scoped_command(owner, gate_mission, "mission.approval", {"id": gate, "allow": False})
    declined = traffic.command(peer, "peer", decline,
                               peer.get_by_role("button", name="Decline", exact=True))
    blocked_row = row(declined, owner, mission_id)
    require(declined["revision"] > accepted["revision"]
            and blocked_row["revision"] > gate_mission["revision"]
            and blocked_row["generation"] == gate_mission["generation"]
            and blocked_row["status"] == gate_mission["status"] == "running"
            and blocked_row["execution"]["phase"] == "blocked"
            and blocked_row["execution"].get("approval") is None
            and "owner declined" in (blocked_row["execution"].get("error") or ""),
            "real-decline-did-not-preserve-lifecycle-and-block")
    primary.bring_to_front()
    try:
        stale = stale_retired(primary, mount, awaiting, declined["revision"],
                              gate_mission, gate, traffic, before)
    finally:
        mount.dispose()
    async_read = snapshot(primary.context, origin)
    require(row(async_read, owner, mission_id) == blocked_row
            and async_read["revision"] == declined["revision"],
            "host-blocked-readback-unmatched")
    unchanged_fixture(root, project, initial)
    case("mission-runtime-peer-revision-retires-old-phases",
         "A second paired tab explicitly declines the real setup gate; inspect the first tab before any fresh workspace read.",
         "The real SSE revision retires all Mission phase and lifecycle rows on the same mounted summary; unavailable label, stale old key gone, no auto workspace read.",
         displayKey=stale, sameMountedSummary=True, actualPeerRevision=True,
         actualHostDeclineStatus=200, primaryWorkspaceReadsAfterPeer=0)

    update = traffic.refresh(primary, "primary")
    now = row(update, owner, mission_id)
    require(now == blocked_row and update["revision"] == declined["revision"],
            "fresh-accepted-blocked-readback-unmatched")
    expect(primary.locator("main .status").first).to_have_text("running")
    expect(primary.locator("main [aria-label='Mission approval']")).to_have_count(0)
    blocked_key = running_counts(primary, now, (0, 1, 0))
    require(blocked_key != awaiting and blocked_key != stale, "phase-only-summary-key-did-not-change")
    unchanged_fixture(root, project, initial)
    require(traffic.forwarded == [("primary", "start"), ("peer", "mission.approval")],
            "unexpected-extra-command-after-decline")
    case("mission-runtime-declined-blocked-same-lifecycle",
         "Explicitly refresh the first tab using the real Rust workspace response.",
         "Same exact Mission and Running lifecycle; phase now zero awaiting, one blocked, zero recovery; changed counts-only key, approval control gone, no gate/error data in summary.",
         observedLifecycle="running", phaseCounts=[0, 1, 0], displayKey=blocked_key,
         actualHostDeclinedReadback=True, gitUnchanged=True)

    traffic.quiet(primary)
    before = traffic.count("primary", "GET", WORKSPACE)
    mounted = current_activity(primary).element_handle()
    peer.bring_to_front()
    expect(peer.locator("main .status").first).to_have_text("running")
    stop = scoped_command(owner, now, "stop", {})
    stopped = traffic.command(peer, "peer", stop,
                              peer.get_by_role("button", name="Stop mission", exact=True))
    terminal = row(stopped, owner, mission_id)
    require(terminal["status"] == "stopped" and terminal["generation"] > now["generation"]
            and stopped["revision"] > update["revision"]
            and terminal["execution"]["phase"] == "stopped"
            and terminal["execution"].get("approval") is None, "real-stop-did-not-settle")
    primary.bring_to_front()
    try:
        stale_terminal = stale_retired(primary, mounted, blocked_key, stopped["revision"],
                                        now, gate, traffic, before)
    finally:
        mounted.dispose()
    final = traffic.refresh(primary, "primary")
    require(row(final, owner, mission_id) == terminal and final["revision"] == stopped["revision"],
            "terminal-fresh-readback-unmatched")
    expect(primary.locator("main .status").first).to_have_text("stopped")
    expect(primary.get_by_role("button", name="Stop mission", exact=True)).to_have_count(0)
    summary = current_activity(primary)
    expect(summary.locator("#runtime-mission-phases-label,[id^=runtime-mission-phase-],#runtime-mission-running")).to_have_count(0)
    visible(summary.get_by_text("No active missions reported.", exact=True))
    terminal_key = excluded_private(summary, terminal)
    require(terminal_key.endswith("/Some([0, 0, 0, 0])")
            and terminal_key != stale_terminal, "terminal-phase-key-not-excluded")
    after = snapshot(primary.context, origin)
    require(after["revision"] == final["revision"] and row(after, owner, mission_id) == terminal
            and after["profiles"] == state["profiles"], "terminal-owner-scope-or-revision-drift")
    require(snapshot(primary.context, origin, "/api/v1/chat")["threads"] == [],
            "unexpected-direct-chat-thread")
    unchanged_fixture(root, project, initial)
    traffic.quiet(primary)
    expected = [("primary", "start"), ("peer", "mission.approval"), ("peer", "stop")]
    require(traffic.forwarded == expected and len(traffic.request_ids) == 3
            and traffic.count("primary", "POST", COMMAND) == 1
            and traffic.count("peer", "POST", COMMAND) == 2
            and Counter(entry for entry in traffic.responses if entry[1:3] == ("POST", COMMAND))
                == Counter({("primary", "POST", COMMAND, 200): 1, ("peer", "POST", COMMAND, 200): 2})
            and traffic.armed is None and not traffic.errors,
            "browser-command-ledger-not-exact")
    case("mission-runtime-terminal-excludes-phase-counts",
         "The second tab clicks Stop on the exact blocked Mission; first tab retires pending counts and explicitly refreshes.",
         "True stopped terminal row; no active-phase disclosure and zero totals, no other commands, exact readbacks and fixture bytes/refs/worktrees retained.",
         observedLifecycle="stopped", displayKey=terminal_key, browserCommands=expected,
         noApproveOrResend=True, gitUnchanged=True, nativeActorOnlyLeadPlan=True)


def actual_viewport(page):
    return page.evaluate("()=>({width:innerWidth,height:innerHeight})")


def save_video(args, page, name, root, ffprobe):
    file = args.out / (name + ".webm")
    page.video.save_as(file)
    media = subprocess.run([str(ffprobe), "-v", "error", "-select_streams", "v:0", "-count_frames",
                            "-show_entries", "stream=width,height,nb_read_frames",
                            "-of", "json", str(file)], cwd=root, env=isolated(root),
                           capture_output=True, check=True, timeout=30, text=True)
    streams = json.loads(media.stdout).get("streams")
    require(isinstance(streams, list) and len(streams) == 1 and file.stat().st_size > 0,
            "actual-media-stream-not-confirmed")
    stream = streams[0]
    dims = {key: stream.get(key) for key in VIEWPORT}
    frames = stream.get("nb_read_frames")
    require(dims == VIEWPORT and isinstance(frames, str) and frames.isdecimal() and int(frames) > 0,
            "actual-video-dimensions-or-frames-not-confirmed")
    return {"file": file.name, "sha256": digest(file), "bytes": file.stat().st_size,
            "actualPixelDimensions": dims, "decodedFrameCount": int(frames)}


def record(args, browser, origin, code, root, project, baseline, ffprobe, report):
    setup_errors = []
    auth = browser.new_page()
    context = None
    try:
        def guard(route):
            try:
                path = local_url(origin, route.request.url)
                require((route.request.method == "GET" and path in GETS)
                        or (route.request.method == "POST" and path == "/api/v1/pair"),
                        "unexpected-off-video-page-request")
                route.continue_()
            except Exception:
                setup_errors.append("blocked-off-video-request")
                route.abort()
        auth.context.route("**/*", guard)
        auth.on("pageerror", lambda _error: setup_errors.append("setup-renderer-error"))
        connect(auth, origin, code)
        state, setup = provision(auth.context, origin)  # Real authenticated fixture API, no browser dispatch.
        require(not setup_errors and not (root / "all-turns").exists()
                and repo_witness(root, project) == baseline, "off-video-fixture-setup-mutated-git")
        report["fixtureSetup"] = setup
        cookies = auth.context.cookies(origin + WORKSPACE)
        context = browser.new_context(viewport=VIEWPORT, record_video_dir=root,
                                      record_video_size=VIEWPORT, reduced_motion="reduce",
                                      color_scheme="light")
        context.add_cookies(cookies)
    finally:
        auth.close()
    pages = {}
    try:
        traffic = Traffic(context, origin)
        for name in ("primary", "peer"):
            page = context.new_page()
            pages[name] = page
            traffic.page(page, name)
            require(page.viewport_size == VIEWPORT and actual_viewport(page) == VIEWPORT,
                    "observed-native-viewport-mismatch")

        zero = time.monotonic()

        def case(identifier, action, oracle, **actual):
            require(len(report["cases"]) < len(CASE_IDS)
                    and identifier == CASE_IDS[len(report["cases"])] and not traffic.errors,
                    "unexpected-case-or-renderer-error")
            require(all(p.viewport_size == VIEWPORT and actual_viewport(p) == VIEWPORT for p in pages.values()),
                    "native-viewport-changed")
            rows = report["cases"]
            rows.append({"id": identifier, "steps": action, "expected": oracle, "actual": actual,
                         "verdict": "PASS", "startSeconds": rows[-1]["endSeconds"] if rows else 0,
                         "endSeconds": round(time.monotonic() - zero, 3)})
            pages["primary"].wait_for_timeout(450)

        journey(pages["primary"], pages["peer"], origin, state, traffic, root, project, baseline, case)
        require([row["id"] for row in report["cases"]] == list(CASE_IDS)
                and not traffic.errors, "incomplete-actual-case-order")
        report["pageRequests"] = dict(Counter("/".join(entry) for entry in traffic.requests))
        report["pageResponses"] = dict(Counter("/".join(map(str, entry)) for entry in traffic.responses))
        report["nativeViewportObserved"] = {name: actual_viewport(page) for name, page in pages.items()}
        report["networkOrRendererErrors"] = len(traffic.errors)
    finally:
        context.close()
        report["videos"] = {name: save_video(args, page, name, root, ffprobe)
                            for name, page in pages.items()}


def main():
    args = options()
    require(args.profile == "release", "release-profile-required-before-launch")
    require(platform.system() == "Linux" and re.fullmatch(r"[0-9a-f]{40}", args.revision),
            "qualified-linux-full-product-tree-required")
    require(Path("/usr/bin/python3").is_file() and Path("/usr/bin/git").is_file(),
            "exact-h7-python-and-git-prerequisites")
    ffprobe_name = shutil.which("ffprobe")
    require(ffprobe_name is not None, "qualified-ffprobe-required-before-launch")
    ffprobe = Path(ffprobe_name).resolve(strict=True)
    report = {"candidateTree": args.revision, "profile": args.profile, "platform": platform.platform(),
              "releaseQualification": "Externally qualified matching Release source/build kit prerequisite; flag and hashes alone are not independent build attestation",
              "scope": "Real paired Linux Rust/WASM Chromium; exact local synthetic H7 stdio actor; no real provider or approved worktree actions",
              "chromiumSha256": stream_hash(args.chromium), "serverSha256": stream_hash(args.server),
              "driverSha256": digest(Path(__file__)), "helperSha256": digest(Path(__file__).with_name("browser.py")),
              "actorSourceSha256": ACTOR_SOURCE_SHA, "actorSha256": ACTOR_SHA,
              "ffprobeSha256": stream_hash(ffprobe), "assets": {name: digest(args.dist / name) for name in ASSETS},
              "nativeViewport": VIEWPORT, "recordVideoSize": VIEWPORT, "cases": [], "complete": False,
              "notRun": ["recovery phase", "blocked.review_limit phase", "Windows/WebView2", "performance", "live provider"],
              "videoTimebase": "Approximate monotonic offsets after page creation; not latency evidence"}
    try:
        with tempfile.TemporaryDirectory(prefix="dreaming-mission-runtime-activity-") as folder, sync_playwright() as pw:
            root = Path(folder).resolve(strict=True)
            fixture = actor(root)
            project, initial = seed_repo(root)
            browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                         chromium_sandbox=True, env=isolated(root),
                                         args=["--disable-background-networking"])
            report["browser"] = browser.version
            try:
                with service(args, root, process_fixture=fixture) as (origin, code):
                    record(args, browser, origin, code, root, project, initial, ffprobe, report)
            finally:
                browser.close()
        require(set(report.get("videos", {})) == {"primary", "peer"}
                and report["networkOrRendererErrors"] == 0
                and [row["id"] for row in report["cases"]] == list(CASE_IDS),
                "incomplete-video-or-case-evidence")
        report["complete"] = True
    except Exception as exc:
        count = len(report["cases"])
        report["failure"] = {"category": type(exc).__name__,
                             "nextCase": CASE_IDS[count] if count < len(CASE_IDS) else "video-or-final-ledger",
                             "oracle": str(exc) if isinstance(exc, OracleError) else "browser-or-fixture-error",
                             "verdict": "FAILED_OR_PRECONDITION_NOT_MET"}
        raise SystemExit("Mission runtime activity journey incomplete; see private cases.json") from None
    finally:
        (args.out / "cases.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n",
                                            encoding="utf-8")


if __name__ == "__main__":
    main()
