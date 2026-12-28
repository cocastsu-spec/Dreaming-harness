"""Genuine paired Rust/WASM Task review setup target, disposable H7 actor only.

The exact existing H7 child-setup actor runs via the actual stock Rust host.
Only its first two known supervised fixture gates may be approved. The third,
review setup, is never approved; the peer explicitly declines it. No fake
HTTP response, seeded state, provider invocation outside this controlled actor,
or simulated native window event. This is not Windows/WebView2 acceptance.
"""
import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.parse import urlsplit
from uuid import uuid4

DRIVER = "ui/tests/task_review_setup_target.py"
ACTOR_SOURCE = "crates/server/tests/h7_child_setup_fence.rs"
ACTOR_SHA = "c768cd167334256a21264975f15aa3d59768d4a62286022204ff7c31bf12d7b8"
ACTOR_SIZE = 3831
OBJECTIVE = "Parent followed by child"
VIEW = {"width": 1370, "height": 900}
ASSETS = ("index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm")
WORKSPACE, EVENTS, CHAT = "/api/v1/workspace", "/api/v1/events", "/api/v1/chat"
COMMAND, PAIR = "/api/v1/commands", "/api/v1/pair"
TARGET = "#mission-review-setup-target"
APPROVAL = "#conversation section[aria-label='Mission approval']"
MARK = "dreaming:readback-dom"
GETS = {"/", "/index.html", "/favicon.ico", "/brand.png", WORKSPACE, EVENTS, CHAT} | {
    "/" + name for name in ASSETS
}
CASE_IDS = (
    "task-review-setup-engineer-gate-omits-target",
    "task-review-setup-patch-gate-omits-target",
    "task-review-setup-target-authoritative-manifest",
    "task-review-setup-target-busy-real-unchanged-readback",
    "task-review-setup-target-new-and-reselect-retirement",
    "task-review-setup-target-real-401-retirement",
    "task-review-setup-target-peer-sse-retirement-before-readback",
    "task-review-setup-target-declined-fresh-readback",
)
REFERENCE_PINS = {
    "tools/qualification/browser_kit_preflight.py": "d11dbd12f12f1615c4f7ff158299363c9f1f575412007f45f5027bfe149626d6",
    "ui/tests/browser.py": "7295a7bf7c7c6520dc2c81a9a231ae801119aaf9ba8beda4be4201cfb9279ada",
    "ui/tests/mission_runtime_activity.py": "7b9fd5bcb1a28ff7a3da3af48407b0cadf68123e2ec5a534bb7eb908636e8e4d",
    ACTOR_SOURCE: "be6de4b0ecbb18308c1dd6315cb096caa9ba4f5e993bb947f4fd31487445d75b",
}
PRODUCT_PINS = {
    "crates/server/src/orchestration/approval.rs": "7f15140acc1a8d1204947cd977f4172dd478691fc01cd6e2a0f1b8d8e198947d",
    "crates/server/src/orchestration/workflow.rs": "8d66b853eb8fe1e12bfd9fe285e81db0ed228b29fb1a2ceebc3a38dea0fe0562",
    "crates/server/src/orchestration/policy.rs": "c4d17465a84dbddbf81ce8568c7750250608afbb9c0fc7f8cdc5474650e49f38",
    "crates/slp/src/checkout.rs": "0b632e00577d1694c3a99cdf05fc92b23dabfa9348f3ab9a3e008165efd87394",
    "crates/slp/src/checkout/mission.rs": "7f5b8eb7b508d5c7d12c3cfba09b2aa13bd3cc0d42b60eb0d5fd607cfc16f9e3",
    "crates/slp/src/mission.rs": "fc384baa0d09cfa8e23b8861c869dcb0f1e44413055cc1ff826e015f2f01fed8",
    "crates/server/src/service/worker.rs": "97954a9d788b51050e7d95da39148fe77254b15adcf917f935ec65e8ba0a5576",
    "crates/server/src/service.rs": "81eae16dec03d2882b9d8bd90b3f19f99a3d0136a5666dd30ecd2780bc2d08c8",
    "crates/store/src/lib.rs": "7180d8be5db31b2c2dbe463d6b1f4dce4a35e675f4f9240edaadc26d2c791c03",
    "crates/ui-contract/src/lib.rs": "dcbec880d56a554cbaec6a5c11aa1ee743e1f0f2a27a192d466b739f0e987813",
    "crates/server/src/lib.rs": "f70941e64e95e4dece6070618ab69f9c874489fc2f02eaad0df692d3021527f6",
    "crates/server/src/main.rs": "97075099f4aac09c5f10f48a66db297450102b25f1bcdac9dd274c572798b9e9",
    "crates/dreaming-web/src/view.rs": "b097a1a68144590a49732bfcbe2017ecf3cb801afab4044134596eca639ff4fc",
    "crates/dreaming-web/src/browser.rs": "8d425b8a11de51261c459ad66fcae05e97b56c005ccb7c71a7d626554e99d876",
    "crates/dreaming-web/src/browser/palette.rs": "ed1426494bfe2158e63f29ebe887345a69ea2b5d3a58a5e41d140d5d57d3d251",
    "crates/dreaming-web/src/browser/workspace.rs": "24db1baebb67021f7d2bc725d535f6fa75756801d35c243bb8041f5be6ac8202",
    "crates/dreaming-web/src/browser/workspace/agent_enrollment.rs": "37564796d372edad0e98a17a2e3d3f8fdc335c0d1a92f29b0094a7827e28d568",
    "crates/dreaming-web/src/browser/workspace/agent_enrollment/memory.rs": "6b7b789f548ba5f95cd140467cd096f05d223abae176f7053e6b4b2370047ff2",
    "crates/dreaming-web/src/view/workspace/agent_enrollment.rs": "7814dbf9e378860dd2e439aad4fa825eae437ca5d08b928fec7b86287357fbbc",
    "crates/dreaming-web/src/view/workspace/agent_enrollment/memory.rs": "dd508ffbec832fb068d894a489fac47fd0991a47de10563a635f43db42237009",
    "crates/dreaming-web/src/browser/events.rs": "55aaed1e478fb8a3f09ac7bcca7285b42b31dabdc7e9a103e19f3faac70cd849",
    "crates/dreaming-web/src/browser/switch.rs": "d21c224486718437734aa67323350816d9d263e365bac9672dae448c13933bdf",
    "crates/dreaming-web/src/browser/rebind.rs": "b8fcff455492d43a2ac73e42500f9aee4b82927ee0e0716c8590638ae9ea3351",
    "ui/app.css": "8bea0c37afb8d273b7720fd398556581ae7b3938d915e3b84ef9b3a46879fa5b",
    "ui/conversations.css": "ab8f484774868875f6037f839cd6a2658b11898edffc2a0c865f12f953c9cb55",
    "crates/dreaming-web/src/lib.rs": "6c11877c795649f6cdbb086a0075075aaa72d761d8c6fa23c56678e54f6ad57d",
    "crates/dreaming-web/src/browser/mission_draft.rs": "80216b1420c7f0c1fdae0b1568c9f2ff738fac8bc292d87821e9c22585e57fbf",
}


class Check(Exception):
    """Only fixed oracle labels; never include a cookie, request body or path."""


class Missing(Check):
    """No qualified runner/real observation: not a PASS."""


def check(value, label):
    if not value:
        raise Check(label)


def require(value, label):
    if not value:
        raise Missing(label)


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def sha(path):
    result = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(block)
    return result.hexdigest()


def sha_tag(raw):
    return "sha256:" + digest(raw)


def absolute_executable(path, expected):
    require(path.is_absolute() and not path.is_symlink(), "reviewed-executable-path")
    with path.open("rb") as stream:
        first = os.fstat(stream.fileno())
        require(stat.S_ISREG(first.st_mode) and first.st_mode & stat.S_IXUSR
                and stream.read(4) == b"\x7fELF", "actual-linux-elf-required")
        stream.seek(0)
        h = hashlib.sha256()
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(block)
        last = os.fstat(stream.fileno())
    def identity(s):
        return (s.st_dev, s.st_ino, s.st_size, s.st_mode, s.st_mtime_ns, s.st_ctime_ns)
    require(identity(first) == identity(last) == identity(path.stat(follow_symlinks=False))
            and h.hexdigest() == expected, "reviewed-executable-digest")
    return h.hexdigest()


def args_for_run():
    p = argparse.ArgumentParser(description=__doc__)
    for field in ("server", "dist", "chromium", "ffprobe", "out", "kit-manifest", "product-root", "qa-root"):
        p.add_argument("--" + field, type=Path, required=True)
    for field in ("revision", "qa-tree", "kit-sha256", "chromium-sha256", "ffprobe-sha256"):
        p.add_argument("--" + field, required=True)
    p.add_argument("--profile", choices=["release"], required=True)
    args = p.parse_args()
    require(sys.platform.startswith("linux"), "linux-release-browser-only")
    require(all(re.fullmatch(r"[0-9a-f]{40}", x) for x in (args.revision, args.qa_tree)),
            "reviewed-exact-trees-required")
    require(all(re.fullmatch(r"[0-9a-f]{64}", x) for x in
                (args.kit_sha256, args.chromium_sha256, args.ffprobe_sha256)),
            "reviewed-exact-digests-required")
    require(all(getattr(args, field).is_absolute() for field in
                ("server", "dist", "chromium", "ffprobe", "out", "kit_manifest", "product_root", "qa_root")),
            "absolute-private-paths-required")
    require(not args.out.exists() and all(not args.out.resolve().is_relative_to(x.resolve())
                for x in (args.product_root, args.qa_root, args.dist)), "fresh-output-outside-kit")
    require(Path(__file__).resolve() == (args.qa_root / DRIVER).resolve(), "reviewed-qa-root-required")
    return args


def actor_bytes(args):
    source = (args.qa_root / ACTOR_SOURCE).read_bytes()
    start = b'const ACTOR: &str = r#"'
    require(digest(source) == REFERENCE_PINS[ACTOR_SOURCE] and source.count(start) == 1,
            "exact-h7-actor-source-required")
    tail = source.split(start, 1)[1]
    require(b'"#;' in tail, "exact-h7-actor-boundary")
    raw = tail.split(b'"#;', 1)[0]
    require(len(raw) == ACTOR_SIZE and digest(raw) == ACTOR_SHA, "exact-h7-actor-bytes")
    return raw


def asset_identity(st):
    # Reading immutable assets may update atime. It says nothing about
    # replacement/identity, so never count it as a content change.
    return (st.st_dev, st.st_ino, st.st_mode, st.st_size, st.st_mtime_ns, st.st_ctime_ns)


def exact_asset_directory(directory):
    """Inspect only the five reviewed actual served files; no symlinks."""
    directory = Path(directory)
    check(directory.is_absolute(), "exact-absolute-asset-directory")
    # The Linux runner is a prerequisite; do not silently substitute a
    # traversal that follows links or opens a nonregular blocking file.
    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
    try:
        d_before = os.fstat(fd)
        check(stat.S_ISDIR(d_before.st_mode)
              and asset_identity(d_before) == asset_identity(os.stat(directory, follow_symlinks=False))
              and set(os.listdir(fd)) == set(ASSETS), "exact-five-asset-directory-membership")
        files = {}
        for name in ASSETS:
            meta = os.stat(name, dir_fd=fd, follow_symlinks=False)
            check(stat.S_ISREG(meta.st_mode) and 0 < meta.st_size <= 32 * 1024 * 1024
                  and not meta.st_mode & (stat.S_ISUID | stat.S_ISGID | stat.S_ISVTX),
                  "actual-ordinary-bounded-asset-file")
            file_fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK, dir_fd=fd)
            with os.fdopen(file_fd, "rb") as stream:
                opened = os.fstat(stream.fileno())
                check(stat.S_ISREG(opened.st_mode) and asset_identity(opened) == asset_identity(meta),
                      "asset-file-changed-before-read")
                content = hashlib.sha256()
                count = 0
                for block in iter(lambda: stream.read(1024 * 1024), b""):
                    count += len(block)
                    check(count <= opened.st_size, "asset-file-grew-during-read")
                    content.update(block)
                finished = os.fstat(stream.fileno())
            after = os.stat(name, dir_fd=fd, follow_symlinks=False)
            check(count == opened.st_size and asset_identity(opened) == asset_identity(finished)
                  == asset_identity(after), "actual-asset-file-changed-during-read")
            files[name] = {"bytes": count, "sha256": content.hexdigest(),
                           "mode": stat.S_IMODE(opened.st_mode), "identity": asset_identity(opened)}
        d_after = os.fstat(fd)
        check(set(os.listdir(fd)) == set(ASSETS)
              and asset_identity(d_before) == asset_identity(d_after)
              == asset_identity(os.stat(directory, follow_symlinks=False)), "asset-directory-changed-during-read")
        return {"directoryIdentity": asset_identity(d_before), "files": files}
    finally:
        os.close(fd)


def content_pins(witness):
    return {name: {key: value[key] for key in ("bytes", "sha256", "mode")}
            for name, value in witness["files"].items()}


def reviewed_asset_pins(args):
    # Bind source bytes to the externally reviewed manifest itself; a change
    # between the verifier and a later copy cannot silently become the kit.
    raw = args.kit_manifest.read_bytes()
    require(digest(raw) == args.kit_sha256, "reviewed-kit-asset-manifest")
    pins = json.loads(raw)["assets"]
    require(isinstance(pins, dict) and set(pins) == set(ASSETS)
            and all(isinstance(pin, dict) and set(pin) == {"bytes", "sha256"}
                    for pin in pins.values()), "reviewed-five-asset-pins")
    actual = content_pins(exact_asset_directory(args.dist))
    require({name: {"bytes": pin["bytes"], "sha256": pin["sha256"]}
             for name, pin in actual.items()} == pins, "source-dist-exact-reviewed-asset-pins")
    return actual


def preflight(args):
    require(all(sha(args.qa_root / p) == h for p, h in REFERENCE_PINS.items()), "reviewed-qa-reference-pins")
    require(all(sha(args.product_root / p) == h for p, h in PRODUCT_PINS.items()), "reviewed-product-reference-pins")
    cmd = [sys.executable, "-I", str(args.qa_root / "tools/qualification/browser_kit_preflight.py"),
           str(args.kit_manifest), "--manifest-sha256", args.kit_sha256,
           "--product-tree", args.revision, "--qa-tree", args.qa_tree,
           "--product-root", str(args.product_root), "--qa-root", str(args.qa_root),
           "--server", str(args.server), "--dist", str(args.dist)]
    with TemporaryDirectory(prefix="dreaming-task-target-preflight-") as home:
        env = {k: os.environ[k] for k in ("PATH",) if k in os.environ}
        env.update(HOME=home, TMPDIR=home, LANG="C.UTF-8", XDG_CONFIG_HOME=home)
        out = subprocess.run(cmd, cwd=home, env=env, capture_output=True, timeout=120, check=False)
    require(out.returncode == 0 and not out.stderr, "reviewed-kit-preflight")
    lines = out.stdout.decode("utf-8").splitlines()
    require(len(lines) == 2, "reviewed-kit-receipt")
    receipt = json.loads(lines[0])
    # The only fixture is the reviewed exact source literal extracted below;
    # the kit has no separate fixture executable.
    require(receipt["productTree"] == args.revision and receipt["qaTree"] == args.qa_tree
            and receipt["driver"] == DRIVER and receipt["assets"] == len(ASSETS)
            and receipt["fixturePinned"] is False, "exact-kit-scope")
    require(Path("/usr/bin/python3").is_file() and Path("/usr/bin/git").is_file(),
            "h7-local-python-git-prerequisites")
    raw = actor_bytes(args)
    return {"productTree": args.revision, "qaTree": args.qa_tree, "kitSha256": args.kit_sha256,
            "byteOnlyPreflight": receipt, "actorSha256": digest(raw),
            "driverSha256": sha(args.qa_root / DRIVER), "serverSha256": sha(args.server),
            "chromiumSha256": absolute_executable(args.chromium, args.chromium_sha256),
            "ffprobeSha256": absolute_executable(args.ffprobe, args.ffprobe_sha256),
            "assets": reviewed_asset_pins(args)}


def local_path(origin, url):
    a, b = urlsplit(origin), urlsplit(url)
    check((a.scheme, a.netloc) == (b.scheme, b.netloc)
          and b.username is None and b.password is None and not b.query and not b.fragment,
          "nonlocal-or-query-traffic")
    return b.path


class Ledger:
    """Page requests and responses; exact known mutation is armed once."""
    def __init__(self, origin):
        self.origin = origin
        self.requests, self.responses, self.errors, self.forwarded = [], [], [], []
        self.pending, self.request_ids = Counter(), set()
        self.independent_reads = []
        self.provisioned = []
        self.armed = None
        self.pair_code = None
        self.pair_forwarded = 0
        self.deny_armed = False

    def attach(self, context, page, name, *, response_hold=False):
        # Only the existing read-only Workspace endpoint on the primary page
        # is left out of Playwright interception for real CDP response hold.
        # It is still fully counted, method-checked and status-qualified.
        # All other URLs and every command are guarded before forwarding.
        if response_hold:
            context.route(lambda url: url != self.origin + WORKSPACE,
                          lambda route: self.guard(name, route))
        else:
            context.route("**/*", lambda route: self.guard(name, route))
        page.on("request", lambda req: self.started(name, req))
        page.on("response", lambda res: self.responded(name, res))
        page.on("requestfinished", lambda req: self.finished(name, req))
        page.on("requestfailed", lambda req: self.failed(name, req))
        page.on("pageerror", lambda _error: self.errors.append("renderer-error"))
        page.set_default_timeout(8000)

    def entry(self, name, request):
        try:
            return name, request.method, local_path(self.origin, request.url)
        except Check:
            self.errors.append("nonlocal-or-query-traffic")
            return name, request.method, "<blocked>"

    def started(self, name, req):
        entry = self.entry(name, req)
        self.requests.append(entry)
        if entry[2] == WORKSPACE and entry[1] != "GET":
            self.errors.append("non-get-workspace-request")
        if entry[2] != EVENTS:
            self.pending[entry] += 1

    def responded(self, name, res):
        entry = self.entry(name, res.request)
        self.responses.append((*entry, res.status))
        if entry == ("denial", "GET", WORKSPACE) and res.status == 401 and self.deny_armed:
            return
        if res.status not in (200, 304) and not (entry[2] == "/favicon.ico" and res.status == 404):
            self.errors.append("unexpected-http-status")

    def finished(self, name, req):
        entry = self.entry(name, req)
        if entry[2] != EVENTS:
            if self.pending[entry] <= 0:
                self.errors.append("unmatched-finite-request")
                return
            self.pending[entry] -= 1
            if not self.pending[entry]:
                del self.pending[entry]

    def failed(self, name, req):
        entry = self.entry(name, req)
        if entry[2] != EVENTS:
            self.errors.append("finite-request-failed")
            self.finished(name, req)
        # EventSource can be deliberately reconnected by existing Refresh
        # or destroyed at page close. Actual connected channel and real
        # revision delivery are required in the SSE case below.

    def guard(self, name, route):
        req = route.request
        try:
            path = local_path(self.origin, req.url)
            if req.method == "GET":
                check(path in GETS, "unexpected-read-route")
            elif path == PAIR and name == "pairing":
                check(req.method == "POST" and self.pair_code is not None
                      and req.post_data_json == {"token": self.pair_code}
                      and not self.pair_forwarded, "unexpected-pairing-request")
                self.pair_forwarded += 1
                self.pair_code = None
            else:
                check(req.method == "POST" and path == COMMAND and self.armed is not None,
                      "unexpected-mutation")
                want, expected = self.armed
                body = req.post_data_json
                check(name == want and isinstance(body, dict)
                      and set(body) == set(expected) | {"requestId"}, "command-envelope")
                rid = body["requestId"]
                check(isinstance(rid, str) and re.fullmatch(
                    r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", rid)
                      and rid not in self.request_ids and
                      {k: body[k] for k in expected} == expected, "command-request-id-or-scope")
                self.request_ids.add(rid)
                self.armed = None
                self.forwarded.append((name, expected["action"], expected.get("payload", {}).get("allow")))
            route.continue_()
        except Exception:
            self.errors.append("blocked-unexpected-traffic")
            route.abort()

    def count(self, name, method, path):
        return self.requests.count((name, method, path))

    def quiet(self, page, timeout=8):
        end = time.monotonic() + timeout
        n, stable = len(self.requests), None
        while time.monotonic() < end:
            check(not self.errors, "actual-traffic-or-renderer-errors")
            if self.pending or n != len(self.requests):
                n, stable = len(self.requests), None
            elif stable is None:
                stable = time.monotonic()
            elif time.monotonic() - stable >= .35:
                return
            page.wait_for_timeout(25)
        raise Missing("no-bounded-quiet-finite-window")

    def command(self, page, name, expect, expected, button):
        self.quiet(page)
        check(self.armed is None, "command-already-armed")
        before = self.count(name, "POST", COMMAND)
        prior = latest_mark(page)
        self.armed = (name, expected)
        try:
            with page.expect_response(lambda res: exact(self.origin, res, COMMAND, "POST"), timeout=8000) as response:
                button.click()
            check(response.value.status == 200 and self.armed is None, "real-command-not-accepted")
            result = response.value.json()
            readback_mark(page, prior)
            expect(page.locator("#busy")).to_be_empty()
            self.quiet(page)
            check(self.count(name, "POST", COMMAND) == before + 1,
                  "extra-command-or-missing-action")
            return result
        finally:
            self.armed = None

    def refresh(self, page, name, expect):
        self.quiet(page)
        count = self.count(name, "GET", WORKSPACE)
        prior = latest_mark(page)
        with page.expect_response(lambda res: exact(self.origin, res, WORKSPACE, "GET"), timeout=8000) as response:
            page.get_by_role("button", name="Refresh workspace", exact=True).click()
        check(response.value.status == 200, "real-workspace-refresh-not-200")
        data = response.value.json()
        readback_mark(page, prior)
        expect(page.locator("#busy")).to_be_empty()
        expect(page.locator("#updates[data-pending]")).to_have_count(0)
        expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
        self.quiet(page)
        check(self.count(name, "GET", WORKSPACE) == count + 1, "extra-workspace-refresh")
        return data


def exact(origin, response, path, method):
    return response.url == origin + path and response.request.method == method


def latest_mark(page):
    return page.evaluate("() => performance.getEntriesByName('dreaming:readback-dom').at(-1)?.startTime ?? -1")


def readback_mark(page, before):
    page.wait_for_function("""before => {
        const latest=performance.getEntriesByName('dreaming:readback-dom').at(-1);
        return latest && latest.startTime > before;
    }""", arg=before, timeout=8000)


def snapshot(context, origin, path=WORKSPACE, *, ledger, name):
    check(path in (WORKSPACE, CHAT), "only-known-independent-readback")
    result = context.request.get(origin + path, timeout=8000)
    try:
        ledger.independent_reads.append((name, "GET", path, result.status))
        check(result.status == 200, "actual-authenticated-readback")
        data = result.json()
        check(isinstance(data, dict), "actual-readback-object")
        return data
    finally:
        result.dispose()


def provision(context, ledger, rt):
    state = snapshot(context, ledger.origin, ledger=ledger, name="pairing")
    check(not state["missions"] and {"profile.create", "start", "stop", "mission.approval"}.issubset(state["capabilities"])
          and not any(p["id"] in ("lead", "engineer", "reviewer") for p in state["profiles"]),
          "initial-exact-disposable-owner-provision")
    project = state["projectId"]
    for role in ("lead", "engineer", "reviewer"):
        command = {"requestId": str(uuid4()), "action": "profile.create",
                   "projectId": project, "expectedRevision": state["revision"], "payload": rt.setup_profile(role)}
        check(command["requestId"] not in ledger.request_ids, "distinct-fixture-provision-id")
        ledger.request_ids.add(command["requestId"])
        reply = context.request.post(ledger.origin + COMMAND, data=command, headers={"Origin": ledger.origin},
                                     timeout=8000)
        try:
            check(reply.status == 200, "actual-single-profile-provision-200")
            updated = reply.json()
            ledger.provisioned.append({"action": "profile.create", "role": role, "status": reply.status})
        finally:
            reply.dispose()
        check(updated["projectId"] == project and updated["revision"] == state["revision"] + 1
              and not updated["missions"], "exact-fixture-profile-provision-revision")
        match = [p for p in updated["profiles"] if p["id"] == role]
        check(len(match) == 1 and match[0]["version"] == 1 and match[0]["role"] == role
              and match[0]["provider"] == "codex" and match[0]["model"] == "fixture",
              "exact-fixture-profile-not-created")
        state = updated
    fresh = snapshot(context, ledger.origin, ledger=ledger, name="pairing")
    check(fresh["projectId"] == project and fresh["revision"] == state["revision"]
          and fresh["profiles"] == state["profiles"] and not fresh["missions"], "fixture-provision-readback")
    lead = [p for p in fresh["profiles"] if p["id"] == "lead"]
    check(len(lead) == 1 and lead[0]["version"] == 1
          and (lead[0].get("eligibility") or {}).get("canStart") is True
          and lead[0]["eligibility"].get("runtime") == "codex"
          and lead[0]["eligibility"].get("reason") == "native_ready", "actual-fixture-native-lead-admissibility")
    check(snapshot(context, ledger.origin, CHAT, ledger=ledger, name="pairing")["threads"] == [],
          "fixture-provision-unexpected-chat")
    return fresh, list(ledger.provisioned)


def mission(state, project, mission_id=None):
    check(state["projectId"] == project and len(state["missions"]) == 1, "exact-disposable-mission-scope")
    row = state["missions"][0]
    lead = row.get("leadProfile") or {}
    check(row["objective"] == OBJECTIVE and isinstance(row["id"], str)
          and (mission_id is None or row["id"] == mission_id)
          and lead.get("runtime") == "codex" and lead.get("profileId") == "lead"
          and lead.get("profileVersion") == 1, "exact-fixture-mission-lead")
    return row


def task(row, key):
    matches = [t for t in row["tasks"] if t["id"] == key]
    check(len(matches) == 1, "exact-fixture-task")
    return matches[0]


def gate(row):
    ex = row["execution"]
    g = ex["approval"]
    check(row["status"] == "running" and ex["phase"] == "awaiting_approval" and not ex.get("error")
          and isinstance(g, dict) and re.fullmatch(r"sha256:[0-9a-f]{64}", g["id"])
          and isinstance(g["summary"], str), "actual-current-awaiting-gate")
    return g


def wait_next(page, ledger, expect, name, project, mission_id, old_gate):
    # Independent actual authenticated GETs outside the page-action ledger.
    # Never manufacture a gate or select an unrelated newer mission.
    deadline = time.monotonic() + 12
    while time.monotonic() < deadline:
        state = snapshot(page.context, ledger.origin, ledger=ledger, name=name)
        row = mission(state, project, mission_id)
        ex = row.get("execution") or {}
        if ex.get("phase") == "awaiting_approval" and (ex.get("approval") or {}).get("id") != old_gate:
            actual = gate(row)
            accepted = ledger.refresh(page, name, expect)
            displayed = mission(accepted, project, mission_id)
            check(gate(displayed) == actual and accepted["revision"] >= state["revision"],
                  "current-gate-did-not-match-host")
            return accepted, displayed
        check(ex.get("phase") not in ("blocked", "blocked.review_limit", "recovery", "completed", "stopped"),
              "real-fixture-gate-not-reached")
        page.wait_for_timeout(75)
    raise Missing("real-fixture-gate-observation-unavailable")


def scoped(project, row, action, payload):
    return {"action": action, "projectId": project, "missionId": row["id"],
            "expectedRevision": row["revision"], "generation": row["generation"], "payload": payload}


def git_read(project, *args):
    # Same bounded, read-only object/diff switches as the product artifact
    # reader. No provider or untrusted pathspec; fixture paths only.
    result = subprocess.run(["/usr/bin/git", "--no-pager", "--no-lazy-fetch", "--no-optional-locks",
                             "--no-replace-objects", "-c", "core.fsmonitor=false",
                             "-c", "core.untrackedCache=false", "-c", "core.quotePath=true",
                             "-c", "core.hooksPath=/dev/null", *args], cwd=project,
                            env={"GIT_TERMINAL_PROMPT": "0", "GIT_CONFIG_NOSYSTEM": "1",
                                 "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_ALLOW_PROTOCOL": ""},
                            stdin=subprocess.DEVNULL, capture_output=True, timeout=10, check=False)
    check(result.returncode == 0 and len(result.stdout) <= 131072, "disposable-readonly-git-oracle")
    return result.stdout


def oid(raw):
    text = raw.decode("ascii").strip()
    check(bool(re.fullmatch(r"(?:[a-f0-9]{40}|[a-f0-9]{64})", text)), "actual-git-object-id")
    return text


def engineer_identity(mission_id):
    actor = "engineer:" + sha_tag((mission_id + "\0parent").encode("utf-8"))
    return actor, "slp-" + digest((mission_id + "\0" + actor).encode("utf-8"))


def primary_witness(project):
    return (git_read(project, "rev-parse", "--verify", "HEAD"),
            git_read(project, "status", "--porcelain=v1", "-z", "--untracked-files=all"),
            git_read(project, "ls-files", "--stage", "-z"), (project / "sample.txt").read_bytes())


def refs(project):
    result = {}
    for record in git_read(project, "for-each-ref", "--format=%(refname)%00%(objectname)").splitlines():
        fields = record.split(b"\0")
        check(len(fields) == 2 and fields[0].startswith(b"refs/heads/"), "ordinary-fixture-ref")
        name = fields[0].decode("ascii")
        check(name not in result, "duplicate-fixture-ref")
        result[name] = oid(fields[1])
    return result


def worktrees(project):
    parsed = {}
    raw = git_read(project, "worktree", "list", "--porcelain", "-z")
    check(raw.endswith(b"\0\0"), "canonical-worktree-record-framing")
    for record in raw[:-2].split(b"\0\0"):
        fields = record.split(b"\0")
        check(len(fields) == 3 and fields[0].startswith(b"worktree ")
              and fields[1].startswith(b"HEAD ") and fields[2].startswith(b"branch "),
              "ordinary-registered-fixture-worktree")
        path = Path(os.fsdecode(fields[0][len(b"worktree "):]))
        check(path.is_absolute() and not path.is_symlink() and path.resolve(strict=True) == path
              and path not in parsed, "exact-registered-fixture-path")
        parsed[path] = (oid(fields[1][len(b"HEAD "):]), fields[2][len(b"branch "):].decode("ascii"))
    return parsed


def engineer_checkout(root, project, tree, base, candidate):
    rows = worktrees(project)
    suffix = tree.removeprefix("slp-")[:32]
    others = [p for p in rows if p != project]
    check(len(rows) == 2 and project in rows and rows[project][0] == base and len(others) == 1,
          "only-primary-and-engineer-worktree")
    private = others[0]
    check(private.is_relative_to(root) and private.name == "dreaming-slp-" + suffix
          and rows[private] == (candidate, "refs/heads/dreaming/slp-" + suffix),
          "exact-private-engineer-registration")
    check(oid(git_read(private, "rev-parse", "--verify", "HEAD")) == candidate
          and git_read(private, "status", "--porcelain=v1", "-z", "--untracked-files=all") == b"",
          "exact-clean-engineer-head")
    return private


def retained_engineer_witness(private, candidate):
    # This is the existing exact registered disposable Engineer checkout,
    # not a second checkout or an inferred state from its retained branch.
    # Existing read-only Git settings and fixture file only.
    check(private.is_absolute() and private.is_dir() and not private.is_symlink()
          and private.resolve(strict=True) == private, "exact-retained-engineer-directory")
    sample = private / "sample.txt"
    check(sample.is_file() and not sample.is_symlink(), "ordinary-retained-engineer-sample")
    witnessed = primary_witness(private)
    object_id = oid(git_read(private, "rev-parse", "--verify", candidate + ":sample.txt"))
    expected_index = b"100644 " + object_id.encode("ascii") + b" 0\tsample.txt\0"
    check(oid(witnessed[0]) == candidate and witnessed[1] == b""
          and witnessed[2] == expected_index and witnessed[3] == b"parent content\n",
          "exact-clean-retained-engineer-head-index-and-sample")
    return private, witnessed


def journal(root, expected):
    by = (root / "received-turns").read_bytes()
    all_turns = (root / "all-turns").read_bytes()
    check(by == b"".join(x + b"\n" for x in expected)
          and all_turns == b"turn\n" * len(expected), "unexpected-real-fixture-turn")
    check(sha(root / "fixture-codex") == ACTOR_SHA, "fixture-actor-identity-changed")


def artifact(root, project, row, base, tree):
    parent = task(row, "parent")
    candidate = parent["candidate"]
    check(isinstance(candidate, str) and re.fullmatch(r"[a-f0-9]{40}", candidate)
          and len(candidate) == len(base) and candidate != base
          and parent["status"] == "reviewing" and task(row, "child")["status"] == "pending",
          "actual-unreviewed-parent-candidate")
    private = engineer_checkout(root, project, tree, base, candidate)
    check(oid(git_read(project, "rev-parse", "--verify", candidate + "^")) == base
          and git_read(project, "show", candidate + ":sample.txt") == b"parent content\n"
          and (private / "sample.txt").read_bytes() == b"parent content\n",
          "candidate-parent-and-exact-fixture-file")
    tree_oid = oid(git_read(project, "rev-parse", "--verify", candidate + "^{tree}"))
    patch = git_read(project, "diff", "--binary", "--full-index", "--no-ext-diff", "--no-textconv",
                     "--no-color", "--no-renames", "--src-prefix=a/", "--dst-prefix=b/", base, candidate, "--")
    check(patch.startswith(b"diff --git a/sample.txt b/sample.txt\n")
          and patch.count(b"diff --git ") == 1 and b"\n-fixture\n+parent content\n" in patch,
          "independent-single-file-candidate-diff")
    manifest = {"schemaVersion": 1, "baseCommit": base, "commit": candidate, "tree": tree_oid,
                "patchDigest": sha_tag(patch)}
    artifact_digest = sha_tag(json.dumps(manifest, ensure_ascii=False, separators=(",", ":")).encode("utf-8"))
    engineer_witness = retained_engineer_witness(private, candidate)
    return {"baseCommit": base, "candidateCommit": candidate, "candidateDigest": artifact_digest}, manifest, engineer_witness


def absent(page, expect, row):
    check("taskReviewSetupTarget" not in row["execution"], "unqualified-optional-target-not-omitted")
    expect(page.locator(TARGET)).to_have_count(0)


def check_visible_target(page, expect, row, facts, project_id):
    check(row["execution"].get("taskReviewSetupTarget") == facts, "typed-host-target-not-independent-git")
    ex = row["execution"]
    approval = page.locator(APPROVAL)
    expect(approval).to_have_count(1)
    pre = approval.locator("pre")
    expect(pre).to_have_count(1)
    check(pre.text_content() == ex["approval"]["summary"], "exact-existing-gate-summary")
    target = page.locator(TARGET)
    expect(target).to_have_count(1)
    target.scroll_into_view_if_needed()
    expect(target).to_be_visible()
    expect(target).to_have_attribute("aria-label", "Task review setup target")
    values = target.locator("code")
    expect(target).to_be_in_viewport()
    expect(values).to_have_count(3)
    check(values.all_text_contents() == [facts["baseCommit"], facts["candidateCommit"], facts["candidateDigest"]],
          "three-exact-visible-target-values")
    for i in range(3):
        expect(values.nth(i)).to_be_visible()
    for text in ("Task review setup target", "Mission base commit:", "Intended candidate commit:",
                 "Candidate digest:", "Recorded setup target; checkout not verified here."):
        expect(target).to_contain_text(text)
    check(target.locator("button,input,a,[data-action],[data-id]").count() == 0,
          "read-only-target-has-action-or-identity-control")
    html = target.evaluate("e=>e.outerHTML")
    check(project_id not in html and row["id"] not in html and ex["approval"]["id"] not in html,
          "raw-target-scope-id-in-dedicated-dom")
    expect(approval.get_by_role("button", name="Approve once", exact=True)).to_be_enabled()
    expect(approval.get_by_role("button", name="Decline", exact=True)).to_be_enabled()
    return target.element_handle()


def hidden_same(handle):
    return handle.evaluate("""e => e.isConnected && e===document.getElementById('mission-review-setup-target')
        && e.hasAttribute('hidden') && e.textContent==='' && e.childNodes.length===0
        && e.getBoundingClientRect().height===0""")


def detached_empty(handle):
    return handle.evaluate("e=>!e.isConnected && e.textContent==='' && e.childNodes.length===0")


def two_frames(page):
    page.evaluate("()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))")


def busy_hold(page, ledger, expect, old_state, row, facts):
    # Preserve a real HTTP 200 at the response stage, then continue it
    # unchanged. Workspace is a GET-only route. Never fulfill/fake a frame.
    ledger.quiet(page)
    mark = latest_mark(page)
    handle = check_visible_target(page, expect, row, facts, old_state["projectId"])
    before_reads = ledger.count("primary", "GET", WORKSPACE)
    before_writes = len(ledger.forwarded)
    try:
        cdp = page.context.new_cdp_session(page)
    except Exception:
        handle.dispose()
        raise Missing("actual-cdp-response-stage-unavailable") from None
    held, released = [], set()
    enabled = False
    def release(rid):
        cdp.send("Fetch.continueResponse", {"requestId": rid})
        released.add(rid)
    try:
        cdp.on("Fetch.requestPaused", lambda event: held.append(event))
        try:
            cdp.send("Fetch.enable", {"patterns": [{"urlPattern": ledger.origin + WORKSPACE, "requestStage": "Response"}]})
            enabled = True
        except Exception:
            raise Missing("actual-cdp-response-stage-unavailable") from None
        with page.expect_response(lambda res: exact(ledger.origin, res, WORKSPACE, "GET"), timeout=8000) as response:
            page.get_by_role("button", name="Refresh workspace", exact=True).click()
            deadline = time.monotonic() + 5
            while not held and time.monotonic() < deadline:
                page.wait_for_timeout(20)
            require(len(held) == 1 and held[0].get("responseStatusCode") == 200
                    and held[0]["request"]["url"] == ledger.origin + WORKSPACE
                    and held[0]["request"]["method"] == "GET", "actual-single-held-200-required")
            rid = held[0]["requestId"]
            expect(page.locator("#busy")).not_to_be_empty()
            check(hidden_same(handle) and latest_mark(page) == mark, "busy-must-wipe-before-readback")
            two_frames(page)
            check(hidden_same(handle) and latest_mark(page) == mark and len(held) == 1 and not released,
                  "busy-at-real-frame-opportunity")
            release(rid)
        check(response.value.status == 200 and response.value.json() == old_state,
              "complete-unchanged-actual-workspace-required")
        cdp.send("Fetch.disable")
        enabled = False
        readback_mark(page, mark)
        expect(page.locator("#busy")).to_be_empty()
        check_visible_target(page, expect, row, facts, old_state["projectId"]).dispose()
        check(handle.evaluate("e=>e.isConnected && e===document.getElementById('mission-review-setup-target')"),
              "unchanged-refresh-remounted-target")
        ledger.quiet(page)
        check(len(held) == len(released) == 1 and ledger.count("primary", "GET", WORKSPACE) == before_reads + 1
              and len(ledger.forwarded) == before_writes, "held-response-extra-read-or-write")
    finally:
        handle.dispose()
        try:
            if enabled:
                for event in held:
                    rid = event["requestId"]
                    if rid not in released:
                        try:
                            release(rid)
                        except Exception:
                            pass
                cdp.send("Fetch.disable")
        finally:
            cdp.detach()


def navigate_new_and_back(page, ledger, expect, row, facts, project_id):
    ledger.quiet(page)
    handle = check_visible_target(page, expect, row, facts, project_id)
    before_reads = ledger.count("primary", "GET", WORKSPACE)
    before_writes = len(ledger.forwarded)
    try:
        expect(page.locator("#toggle-inspector")).to_have_attribute("aria-expanded", "false")
        new = page.locator("#nav-create button.new-mission")
        expect(new).to_have_count(1)
        new.click()
        expect(page.locator("#objective")).to_be_focused()
        expect(page.locator(TARGET)).to_have_count(0)
        check(detached_empty(handle), "old-navigation-target-not-wiped")
        rows = page.locator("#mission-list button[data-action='mission']")
        matches = [rows.nth(i) for i in range(rows.count()) if rows.nth(i).get_attribute("data-id") == row["id"]]
        check(len(matches) == 1, "exact-genuine-mission-rail-row")
        matches[0].click()
        expect(matches[0]).to_have_attribute("aria-current", "true")
        new_handle = check_visible_target(page, expect, row, facts, project_id)
        try:
            check(detached_empty(handle) and new_handle.evaluate("e=>e.isConnected"), "old-mount-retargeted")
        finally:
            new_handle.dispose()
        ledger.quiet(page)
        check(ledger.count("primary", "GET", WORKSPACE) == before_reads and len(ledger.forwarded) == before_writes,
              "new-reselect-unexpected-workspace-read-or-write")
    finally:
        handle.dispose()


def deny_context(context, page, ledger, expect, row, facts, project_id):
    ledger.quiet(page)
    handle = check_visible_target(page, expect, row, facts, project_id)
    before_reads = ledger.count("denial", "GET", WORKSPACE)
    before_writes = len(ledger.forwarded)
    ledger.deny_armed = True
    try:
        issued = context.cookies(ledger.origin + WORKSPACE)
        check(len(issued) == 1 and issued[0]["name"] == "dreaming_session"
              and issued[0]["path"] == "/api/v1" and issued[0]["value"] != "0" * 64,
              "exact-denial-context-existing-fixture-cookie")
        wrong = dict(issued[0], value="0" * 64)
        context.clear_cookies()
        context.add_cookies([wrong])
        actual = context.cookies(ledger.origin + WORKSPACE)
        check(len(actual) == 1 and actual[0]["name"] == "dreaming_session"
              and actual[0]["value"] == wrong["value"], "exact-deliberately-wrong-fixture-cookie")
        del issued, wrong, actual
        with page.expect_response(lambda res: exact(ledger.origin, res, WORKSPACE, "GET"), timeout=8000) as answer:
            page.get_by_role("button", name="Refresh workspace", exact=True).click()
        check(answer.value.status == 401, "actual-wrong-cookie-401-required")
        expect(page.locator("#token")).to_be_visible()
        expect(page.locator(TARGET)).to_have_count(0)
        check(detached_empty(handle), "denied-old-target-not-scrubbed")
        ledger.quiet(page)
        check(ledger.count("denial", "GET", WORKSPACE) == before_reads + 1
              and ledger.responses.count(("denial", "GET", WORKSPACE, 401)) == 1
              and len(ledger.forwarded) == before_writes, "denial-unexpected-retry-or-write")
    finally:
        ledger.deny_armed = False
        handle.dispose()


def video(page, args, name, root, isolated):
    dest = args.out / (name + ".webm")
    check(page.video is not None, "actual-recording-required")
    page.video.save_as(dest)
    observed = subprocess.run([str(args.ffprobe), "-v", "error", "-count_frames", "-show_entries",
                               "stream=codec_type,width,height,nb_read_frames", "-of", "json", str(dest)],
                              cwd=root, env=isolated(root), capture_output=True, timeout=30, check=False)
    check(observed.returncode == 0 and not observed.stderr, "actual-decoded-media-probe")
    streams = json.loads(observed.stdout).get("streams")
    check(isinstance(streams, list) and len(streams) == 1 and dest.stat().st_size > 0,
          "single-real-recorded-stream")
    s = streams[0]
    check(s.get("codec_type") == "video" and {k: s.get(k) for k in VIEW} == VIEW
          and isinstance(s.get("nb_read_frames"), str) and s["nb_read_frames"].isdecimal()
          and int(s["nb_read_frames"]) > 0, "actual-positive-decoded-frames-viewport")
    return {"file": dest.name, "sha256": sha(dest), "decodedFrames": int(s["nb_read_frames"]), "viewport": VIEW}


def record(args, browser, origin, code, root, project, baseline, initial_refs, report, helper, rt, expect):
    ledger = Ledger(origin)
    auth = browser.new_context(viewport=VIEW, service_workers="block")
    auth_page = auth.new_page()
    ledger.attach(auth, auth_page, "pairing")
    ledger.pair_code = code
    try:
        helper.connect(auth_page, origin, code)
        ledger.quiet(auth_page)
        check(ledger.pair_forwarded == 1 and ledger.pair_code is None
              and ledger.responses.count(("pairing", "POST", PAIR, 200)) == 1,
              "exact-off-record-real-pairing")
        state, setup = provision(auth, ledger, rt)
        check(len(setup) == 3 and [p["role"] for p in setup] == ["lead", "engineer", "reviewer"]
              and not (root / "all-turns").exists() and primary_witness(project) == baseline,
              "exact-fixture-profile-setup-no-work")
        check(len(worktrees(project)) == 1 and refs(project) == initial_refs,
              "fixture-began-without-private-worktree-or-new-ref")
        report["fixtureSetup"] = setup
        cookies = auth.cookies(origin + WORKSPACE)
        check(len(cookies) == 1 and cookies[0]["name"] == "dreaming_session"
              and cookies[0]["path"] == "/api/v1" and cookies[0]["httpOnly"]
              and re.fullmatch(r"[0-9a-f]{64}", cookies[0]["value"]), "actual-route-scoped-session-cookie")
    finally:
        auth.close()
    contexts, pages = {}, {}
    evidence = []
    try:
        for name in ("primary", "peer", "denial"):
            context = browser.new_context(viewport=VIEW, record_video_dir=root,
                                          record_video_size=VIEW, color_scheme="light",
                                          reduced_motion="reduce", service_workers="block")
            contexts[name] = context
            context.add_cookies(cookies)
            page = context.new_page()
            pages[name] = page
            ledger.attach(context, page, name, response_hold=name == "primary")
        del cookies
        primary, peer, denial = (pages[n] for n in ("primary", "peer", "denial"))
        started_at = time.monotonic()
        def case(identifier, **observations):
            check(identifier == CASE_IDS[len(evidence)] and not ledger.errors
                  and time.monotonic() - started_at <= 180, "case-order-or-traffic-error-or-driver-deadline")
            check(all(p.viewport_size == VIEW and p.evaluate("()=>({width:innerWidth,height:innerHeight})") == VIEW
                      for p in pages.values()), "actual-viewport-changed")
            evidence.append({"id": identifier, "observations": observations,
                             "endSeconds": round(time.monotonic() - started_at, 3)})
            # These are provisional local observations, never passing case
            # credit before final ledger, media and full kit requalification.
            report["provisionalObservations"] = len(evidence)
        project_id = state["projectId"]
        base = oid(baseline[0])
        check(len(base) == 40 and baseline[1] == b"" and baseline[3] == b"fixture\n"
              and len(initial_refs) == 1 and list(initial_refs.values()) == [base],
              "exact-disposable-primary-baseline")
        primary.goto(origin, wait_until="domcontentloaded")
        expect(primary.locator("nav")).to_be_visible()
        expect(primary.locator("#updates")).to_have_attribute("data-channel", "connected")
        primary.locator("#lead").select_option("lead")
        expect(primary.locator("#lead")).to_have_value("lead")
        primary.locator("#objective").fill(OBJECTIVE)
        command = {"action": "start", "projectId": project_id, "expectedRevision": state["revision"],
                   "payload": {"objective": OBJECTIVE, "profileId": "lead", "profileVersion": 1}}
        started = ledger.command(primary, "primary", expect, command,
                                 primary.get_by_role("button", name="Start mission", exact=True))
        first = mission(started, project_id)
        m_id = first["id"]
        actor, tree = engineer_identity(m_id)

        _, setup_row = wait_next(primary, ledger, expect, "primary", project_id, m_id, "")
        setup_gate = gate(setup_row)
        # First and second approval must match exact known fixture gates,
        # including actual independently derived actor/tree and expected patch.
        wanted_setup = (f'Create private Git checkout {tree} for "parent".\nBase: {base}\n'
                        "dependencies: {}\nMerge the listed inputs on this branch only. File edits need a separate decision.\n")
        check(setup_gate["summary"] == wanted_setup and task(setup_row, "parent")["owner"] == actor
              and task(setup_row, "parent")["worktree"] == tree and task(setup_row, "child")["status"] == "pending",
              "unrecognized-engineer-setup-gate-do-not-approve")
        absent(primary, expect, setup_row)
        check(primary.locator(APPROVAL).locator("pre").text_content() == wanted_setup,
              "exact-visible-engineer-setup-summary")
        check(primary_witness(project) == baseline and len(worktrees(project)) == 1
              and refs(project) == initial_refs, "unexpected-mutation-before-setup")
        journal(root, [b"plan"])
        case(CASE_IDS[0], actualAwaitingGate=True, targetOmitted=True, onlyLeadPlanTurn=True)
        ledger.command(primary, "primary", expect,
                       scoped(project_id, setup_row, "mission.approval", {"id": setup_gate["id"], "allow": True}),
                       primary.locator(APPROVAL).get_by_role("button", name="Approve once", exact=True))

        _, patch_row = wait_next(primary, ledger, expect, "primary", project_id, m_id, setup_gate["id"])
        patch_gate = gate(patch_row)
        wanted_patch = (f'Apply and commit the following patch to {tree} for "parent" at {base}.\n'
                        "--- a/sample.txt\t\n+++ b/sample.txt\t\n@@ -1,1 +1,1 @@\n-fixture\n+parent content\n\n")
        check(patch_gate["summary"] == wanted_patch and task(patch_row, "parent")["owner"] == actor
              and task(patch_row, "parent")["worktree"] == tree and task(patch_row, "child")["status"] == "pending",
              "unrecognized-exact-patch-gate-do-not-approve")
        private = engineer_checkout(root, project, tree, base, base)
        engineer_ref = "refs/heads/dreaming/slp-" + tree.removeprefix("slp-")[:32]
        check(engineer_ref not in initial_refs and refs(project) == dict(initial_refs, **{engineer_ref: base})
              and (private / "sample.txt").read_bytes() == b"fixture\n" and primary_witness(project) == baseline,
              "unexpected-write-or-ref-before-explicit-fixture-patch")
        journal(root, [b"plan", b"engineer:parent"])
        absent(primary, expect, patch_row)
        check(primary.locator(APPROVAL).locator("pre").text_content() == wanted_patch,
              "exact-visible-single-patch-summary")
        case(CASE_IDS[1], actualSingleKnownPatch=True, targetOmitted=True, engineerPreimageUnchanged=True)
        ledger.command(primary, "primary", expect,
                       scoped(project_id, patch_row, "mission.approval", {"id": patch_gate["id"], "allow": True}),
                       primary.locator(APPROVAL).get_by_role("button", name="Approve once", exact=True))

        accepted, review = wait_next(primary, ledger, expect, "primary", project_id, m_id, patch_gate["id"])
        review_gate = gate(review)
        check(review_gate["summary"].startswith('Create private Git checkout slp-')
              and 'for "parent".\nBase: ' + base + "\n" in review_gate["summary"]
              and task(review, "parent")["owner"] == actor, "actual-third-review-gate")
        facts, independent_manifest, stable_engineer = artifact(root, project, review, base, tree)
        check(primary_witness(project) == baseline, "primary-project-mutated")
        stable_trees = worktrees(project)
        stable_refs = dict(initial_refs, **{engineer_ref: facts["candidateCommit"]})
        check(refs(project) == stable_refs, "only-exact-expected-engineer-candidate-ref")
        journal(root, [b"plan", b"engineer:parent", b"request_review"])
        expect(primary.locator("#mission-title")).to_have_text(OBJECTIVE)
        check_visible_target(primary, expect, review, facts, project_id).dispose()
        check(ledger.forwarded == [("primary", "start", None), ("primary", "mission.approval", True),
                                   ("primary", "mission.approval", True)], "unexpected-pre-review-command")
        case(CASE_IDS[2], acceptedTypedTargetEqualsIndependentGitManifest=True,
             engineerCandidateAndPrimaryBaseVerified=True, reviewerCheckoutNotAllocated=True,
             originalApprovalControlsPresent=True, reviewerOrChildTurns=0,
             # These are synthetic disposable Git values, not a gate ID,
             # project path, user credential, repository file or prompt.
             independentArtifactManifest=independent_manifest,
             independentTarget=facts, actualAcceptedTarget=review["execution"]["taskReviewSetupTarget"],
             actualTurnKinds=["plan", "engineer:parent", "request_review"])

        busy_hold(primary, ledger, expect, accepted, review, facts)
        case(CASE_IDS[3], actualHeldHttp200=True, sameMountedTargetWipedThenRestored=True)
        navigate_new_and_back(primary, ledger, expect, review, facts, project_id)
        case(CASE_IDS[4], actualNewAndSameMissionReselect=True, oldNodeDetachedAndEmpty=True, extraCommands=0)

        denial.goto(origin, wait_until="domcontentloaded")
        expect(denial.locator("#updates")).to_have_attribute("data-channel", "connected")
        check(mission(snapshot(denial.context, origin, ledger=ledger, name="denial"), project_id, m_id) == review, "denial-context-same-accepted-gate")
        deny_context(denial.context, denial, ledger, expect, review, facts, project_id)
        case(CASE_IDS[5], realWrongCookieAnd401=True, oldDedicatedTargetScrubbed=True, newPairingClaim=False)

        # Preserve an actual selected Mission and Details inspector on the
        # primary; this existing state prevents the automatic workspace GET
        # after the peer's genuine revision hint.
        rt.open_activity(primary)
        expect(primary.locator("#toggle-inspector")).to_have_attribute("aria-expanded", "true")
        peer.goto(origin, wait_until="domcontentloaded")
        expect(peer.locator("#updates")).to_have_attribute("data-channel", "connected")
        peer_state = snapshot(peer.context, origin, ledger=ledger, name="peer")
        check(mission(peer_state, project_id, m_id) == review and peer_state["revision"] == accepted["revision"],
              "peer-exact-current-review-gate")
        check_visible_target(peer, expect, review, facts, project_id).dispose()
        primary.bring_to_front()
        primary_handle = check_visible_target(primary, expect, review, facts, project_id)
        ledger.quiet(primary)
        before_reads = ledger.count("primary", "GET", WORKSPACE)
        before_writes = ledger.count("primary", "POST", COMMAND)
        try:
            peer.bring_to_front()
            declined = ledger.command(peer, "peer", expect,
                                       scoped(project_id, review, "mission.approval", {"id": review_gate["id"], "allow": False}),
                                       peer.locator(APPROVAL).get_by_role("button", name="Decline", exact=True))
            blocked = mission(declined, project_id, m_id)
            check(declined["revision"] > accepted["revision"] and blocked["status"] == "running"
                  and blocked["execution"]["phase"] == "blocked" and blocked["execution"].get("approval") is None
                  and blocked["execution"].get("error"), "real-review-decline-blocked-same-mission")
            primary.bring_to_front()
            expect(primary.locator("#updates[data-pending]")).to_have_attribute("data-pending", str(declined["revision"]))
            expect(primary.locator("#updates")).to_have_attribute("data-channel", "connected")
            expect(primary.locator("#updates[data-pending]")).to_contain_text("Workspace changed")
            check(hidden_same(primary_handle), "peer-hint-did-not-wipe-same-target")
            two_frames(primary)
            ledger.quiet(primary)
            check(hidden_same(primary_handle) and ledger.count("primary", "GET", WORKSPACE) == before_reads
                  and ledger.count("primary", "POST", COMMAND) == before_writes,
                  "target-not-retired-before-real-fresh-workspace-read")
            # Existing stale approval summary may still contain candidate
            # data; only the dedicated mounted subject must have been erased.
            expect(primary.get_by_role("button", name="Refresh workspace", exact=True)).to_be_visible()
            check(primary_witness(project) == baseline and worktrees(project) == stable_trees
                  and refs(project) == stable_refs, "unexpected-repository-change-during-review-decline")
            check(retained_engineer_witness(stable_engineer[0], facts["candidateCommit"]) == stable_engineer,
                  "retained-engineer-changed-during-review-decline")
            journal(root, [b"plan", b"engineer:parent", b"request_review"])
            case(CASE_IDS[6], actualPeerDecline200=True, actualConnectedRevisionHint=True,
                 sameDedicatedTargetHiddenEmpty=True, primaryWorkspaceGetsBeforeFreshRead=0,
                 priorAcceptedRevision=accepted["revision"], actualHintRevision=declined["revision"])
            now = ledger.refresh(primary, "primary", expect)
            check(now["revision"] == declined["revision"] and mission(now, project_id, m_id) == blocked,
                  "explicit-fresh-accepted-decline-readback")
            absent(primary, expect, blocked)
            expect(primary.locator(APPROVAL)).to_have_count(0)
            check(detached_empty(primary_handle), "old-target-retained-through-fresh-readback")
            case(CASE_IDS[7], actualFreshBlockedReadback=True, approvalAndTargetAbsent=True,
                 actualAcceptedRevision=now["revision"])
        finally:
            primary_handle.dispose()

        # Real bounded owner Stop only on the exact disposable blocked
        # Mission; no automatic approval/retry or additional turn.
        peer.bring_to_front()
        stopped = ledger.command(peer, "peer", expect,
                                  scoped(project_id, blocked, "stop", {}),
                                  peer.get_by_role("button", name="Stop mission", exact=True))
        terminal = mission(stopped, project_id, m_id)
        check(terminal["status"] == "stopped" and terminal["generation"] > blocked["generation"]
              and stopped["revision"] > declined["revision"] and terminal["execution"]["phase"] == "stopped"
              and terminal["execution"].get("approval") is None
              and "taskReviewSetupTarget" not in terminal["execution"], "actual-bounded-cleanup-not-stopped")
        primary.bring_to_front()
        current = ledger.refresh(primary, "primary", expect)
        check(mission(current, project_id, m_id) == terminal and current["revision"] == stopped["revision"],
              "actual-terminal-readback")
        expect(primary.get_by_role("button", name="Stop mission", exact=True)).to_have_count(0)
        expect(primary.locator(TARGET)).to_have_count(0)
        check(primary_witness(project) == baseline and worktrees(project) == stable_trees
              and refs(project) == stable_refs, "unexpected-git-mutation-at-stop")
        check(retained_engineer_witness(stable_engineer[0], facts["candidateCommit"]) == stable_engineer,
              "retained-engineer-changed-at-stop")
        journal(root, [b"plan", b"engineer:parent", b"request_review"])
        check(snapshot(primary.context, origin, CHAT, ledger=ledger, name="primary")["threads"] == [], "unexpected-direct-chat-thread")
        ledger.quiet(primary)
        report["cleanup"] = {"actualStop200": True, "stopped": True, "primaryUnchanged": True,
                             "reviewerOrChildTurns": 0, "actualPrivateEngineerRetained": True}
        report["observedViewports"] = {name: p.evaluate("()=>({width:innerWidth,height:innerHeight})")
                                       for name, p in pages.items()}
        check([c["id"] for c in evidence] == list(CASE_IDS), "missing-case-oracle")
    finally:
        # Keep all callbacks and page references until after context closure.
        # Never discard a delayed write, renderer error or finite failed read.
        for context in contexts.values():
            context.close()
    expected = [("primary", "start", None), ("primary", "mission.approval", True),
                ("primary", "mission.approval", True), ("peer", "mission.approval", False), ("peer", "stop", None)]
    check(ledger.forwarded == expected and len(ledger.request_ids) == len(expected) + 3
          and ledger.armed is None and not ledger.pending and not ledger.errors
          and ledger.count("primary", "POST", COMMAND) == 3
          and ledger.count("peer", "POST", COMMAND) == 2
          and ledger.count("denial", "POST", COMMAND) == 0
          and Counter(e for e in ledger.responses if e[1:3] == ("POST", COMMAND)) ==
              Counter({("primary", "POST", COMMAND, 200): 3, ("peer", "POST", COMMAND, 200): 2}),
          "final-exact-page-ledger-through-close")
    check(primary_witness(project) == baseline and worktrees(project) == stable_trees
          and refs(project) == stable_refs, "final-repository-witness-after-context-close")
    check(retained_engineer_witness(stable_engineer[0], facts["candidateCommit"]) == stable_engineer,
          "retained-engineer-changed-after-context-close")
    journal(root, [b"plan", b"engineer:parent", b"request_review"])
    report["independentReadbackRequests"] = {"/".join(map(str, k)): v for k, v in Counter(ledger.independent_reads).items()}
    report["pageRequests"] = {"/".join(k): v for k, v in Counter(ledger.requests).items()}
    report["pageResponses"] = {"/".join(map(str, k)): v for k, v in Counter(ledger.responses).items()}
    report["video"] = {name: video(page, args, name, root, helper.isolated) for name, page in pages.items()}
    check(primary_witness(project) == baseline and worktrees(project) == stable_trees
          and refs(project) == stable_refs, "post-media-actual-repository-witness")
    check(retained_engineer_witness(stable_engineer[0], facts["candidateCommit"]) == stable_engineer,
          "retained-engineer-changed-after-media")
    journal(root, [b"plan", b"engineer:parent", b"request_review"])
    return evidence, stable_trees, stable_refs, stable_engineer, facts["candidateCommit"]


def main():
    try:
        args = args_for_run()
        before = preflight(args)
    except Exception:
        raise SystemExit("NOT_RUN: reviewed release kit or actual runner prerequisite unavailable") from None
    args.out.mkdir(parents=True, exist_ok=False)
    report = {"scope": "Paired Linux Release Rust/WASM/Chromium, exact controlled disposable H7 local actor only",
              "kit": before, "complete": False, "cases": [],
              "caseIds": list(CASE_IDS), "notRun": ["Windows/WebView2 native menu rebind/cancel",
                        "native no-manual-pairing acceptance", "real 403/new pairing identity",
                        "live provider", "latency/RAM/performance", "different saved Mission B"]}
    provisional = []
    try:
        # Import the actual reviewed fixture helpers only after the kit
        # reference and product pins have passed.
        from playwright.sync_api import expect, sync_playwright
        import browser as helper
        import mission_runtime_activity as rt
        with TemporaryDirectory(prefix="dreaming-task-review-target-") as tmp, sync_playwright() as pw:
            root = Path(tmp).resolve(strict=True)
            actor = root / "fixture-codex"
            actor.write_bytes(actor_bytes(args))
            actor.chmod(0o700)
            check(sha(actor) == ACTOR_SHA, "exact-local-actor-copy")
            project, _ = rt.seed_repo(root)
            baseline = primary_witness(project)
            initial_refs = refs(project)
            check(len(worktrees(project)) == 1 and len(initial_refs) == 1, "clean-disposable-fixture-repo")
            # helper.service itself copies the five static build assets to
            # root/assets and passes that exact directory to the stock host.
            # No previous destination, even a dangling link, may stand in.
            served_directory = root / "assets"
            require(not os.path.lexists(served_directory), "fresh-stock-asset-copy-destination")
            served_before = None
            try:
                with helper.service(args, root, process_fixture=actor) as (origin, code):
                    # The actual owned stock host has started after its copy.
                    # Before launching any real browser, independently read
                    # every actual served file and compare exact reviewed pins.
                    served_before = exact_asset_directory(served_directory)
                    check(content_pins(served_before) == before["assets"], "actual-served-copy-kit-mismatch")
                    report["servedCopy"] = {"beforeBrowser": content_pins(served_before),
                                           "actualStockHostCopyVerified": True}
                    browser = pw.chromium.launch(executable_path=str(args.chromium), headless=True,
                                                 chromium_sandbox=True, env=helper.isolated(root),
                                                 args=["--disable-background-networking"])
                    report["browserVersion"] = browser.version
                    try:
                        provisional, final_trees, final_refs, final_engineer, candidate = record(
                            args, browser, origin, code, root, project, baseline, initial_refs, report, helper, rt, expect)
                    finally:
                        browser.close()
            finally:
                # This boundary is after helper.service has closed the owned
                # host, including on an incomplete browser journey. Recheck
                # raw bytes, exact names and file/directory identity, excluding
                # atime only. This is two actual observations, not a racing
                # continuous immutability or per-response delivery claim.
                if served_before is not None:
                    served_after = exact_asset_directory(served_directory)
                    check(served_after == served_before
                          and content_pins(served_after) == before["assets"], "post-host-served-assets-changed")
                    report["servedCopy"]["afterOwnedHostClose"] = content_pins(served_after)
                    report["servedCopy"]["sameDirectoryAndFileIdentities"] = True
            # After the actual stock host is reaped too, not merely the
            # recorded page's last observation, check retained local state.
            check(primary_witness(project) == baseline and worktrees(project) == final_trees
                  and refs(project) == final_refs, "post-host-close-repository-witness")
            check(retained_engineer_witness(final_engineer[0], candidate) == final_engineer,
                  "retained-engineer-changed-after-owned-host-close")
            journal(root, [b"plan", b"engineer:parent", b"request_review"])
            report["postServiceWitness"] = {"actorTurns": 3, "reviewerOrChildTurns": 0,
                                            "primaryAndFixtureRefsUnchangedAfterFinalSettlement": True,
                                            "sameRetainedEngineerHeadCleanStatusIndexAndSample": True,
                                            "engineerWitnessBoundaries": ["qualified-candidate", "peer-decline",
                                                "stop", "context-close", "media-close", "owned-host-close"]}
    except Exception as err:
        report["failure"] = {"category": "NOT_RUN_OR_INCOMPLETE" if isinstance(err, Missing) else "FAILED_OR_INCOMPLETE",
                             "oracle": str(err) if type(err) in (Check, Missing) else "browser-fixture-or-media-oracle",
                             "passingCaseRowsPublished": 0}
        provisional = []
    try:
        after = preflight(args)
        check(after == before, "reviewed-kit-identities-changed")
        report["postflight"] = {"qualified": True, "sameReviewedKit": True}
        if [row["id"] for row in provisional] == list(CASE_IDS):
            report["cases"] = [dict(row, verdict="PASS") for row in provisional]
            report["complete"] = True
    except Exception:
        report["postflight"] = {"qualified": False, "reason": "reviewed-kit-identity-recheck-failed"}
        report["cases"] = []
        report["complete"] = False
    if not report["complete"]:
        observed = report.get("provisionalObservations", 0)
        report["caseOutcomes"] = [{"id": name, "verdict":
            "UNQUALIFIED_LOCAL_OBSERVATION" if i < observed else
            "NOT_RUN_OR_INCOMPLETE" if i == observed else "NOT_RUN"}
            for i, name in enumerate(CASE_IDS)]
        report["unqualifiedCaseIds"] = list(CASE_IDS)
    else:
        report["caseOutcomes"] = [{"id": name, "verdict": "PASS"} for name in CASE_IDS]
    (args.out / "cases.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf8")
    if not report["complete"]:
        raise SystemExit("Task review target journey incomplete; see private cases.json") from None


if __name__ == "__main__":
    main()
