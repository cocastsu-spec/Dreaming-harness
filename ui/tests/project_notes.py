"""Project Notes: real private Embedded + persistent Store + Release WASM.
Only the test transport mapping and native menu notification are simulated;
no mocked API response, Windows chooser, provider, real user data or IME claim.
Run only with independently reviewed release kit and real sandboxed Chromium.
"""
import argparse
import hashlib
import json
import os
import re
import select
import stat
import subprocess
import sys
import tempfile
import time
from collections import Counter
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

DRIVER = "ui/tests/project_notes.py"
BRIDGE_SOURCE = "crates/server/examples/project_notes_preview.rs"
ORIGIN = "https://dreaming.localhost"
NOTES = "/api/v1/project-notes"
WORKSPACE = "/api/v1/workspace"
CHAT = "/api/v1/chat"
APPEARANCE = "/api/v1/local-appearance"
VIEW = {"width": 1320, "height": 900}
TIMEOUT = 8000
QUIET = 350
FRAME = 128 * 1024
OUTPUT = 2 * 1024 * 1024
SENTINEL = "PN_QA_A_ONLY_7319"
NOTE = f"  Ghi chú tiếng Việt {SENTINEL} <b>literal</b> 🧪  \nDòng thứ hai: giữ nguyên dấu và khoảng trắng.  "
LOST = "  Ghi chú mất phản hồi PN_QA_LOST_7319\nNội dung thử nghiệm 🧪  "
DRAFT = "  Bản nháp chưa lưu PN_QA_DRAFT_7319\nGiữ nguyên.  "
ASSETS = {
    "/": ("index.html", "text/html; charset=utf-8"),
    "/app.css": ("app.css", "text/css; charset=utf-8"),
    "/boot.js": ("boot.js", "text/javascript; charset=utf-8"),
    "/dreaming_web.js": ("dreaming_web.js", "text/javascript; charset=utf-8"),
    "/dreaming_web_bg.wasm": ("dreaming_web_bg.wasm", "application/wasm"),
}
BRAND = "assets/dreaming-slp/icon-192x192.png"
ALLOW_HEADERS = {"x-dreaming-view", "origin", "host", "content-type", "sec-fetch-site"}
FORBIDDEN_HEADERS = {"cookie", "authorization", "proxy-authorization"}
PROJECT_ID = r"sha256:[0-9a-f]{64}"
TICKET = r"[0-9a-f]{64}"
NOTE_ID = r"pn-v1-[0-9a-f]{16}-[0-9a-f]{64}"
PRODUCT_PINS = {
    "crates/server/src/embedded.rs": "5f7a3f5b7f9b9fe82343ad9be6a7dd5348a9fc07c45f36207981f634f65d36d3",
    "crates/server/src/lib.rs": "4e33a686a88c0fc52201307fa6a3ee6c027d9911feed87e5ea047d725fb850c0",
    "crates/server/src/native.rs": "d94460dd440da1970cd19ae68471efcb9bcdcff26a4fe4e8f958fdc2be50393d",
    "crates/server/src/native/project_notes.rs": "1517df1892841ee89ed947fa195963dc24f7161bea2b9989add5c530099f600b",
    "crates/server/src/service.rs": "5bb244db223f4dc44052769591fd4bc01b97bf4d18e9a26f7dc68445f14454b7",
    "crates/server/src/service/project_notes.rs": "ba34bfd5e7f0fafa66eb6b7a1561400b82903bed37a364660d1c3855c129bad5",
    "crates/store/src/project_notes.rs": "0e744f3ca28f82654b54c66460b8cc90ee668d8e1449cec62a7f168845903ae9",
    "crates/store/src/lib.rs": "411ad835abda073463d51d2daa1bcff19137947a8c36c31a7923cb89540847a5",
    "crates/store/src/schema_guard.rs": "fe0b1dbdf5fff37b11ff829ee9b77f8f0cab1ca347143db19658133dc35f56f4",
    "crates/ui-contract/src/lib.rs": "fb350fa7e0b93f67984a0198fcf62026359c1c67456d80b69a4dfb9d73875748",
    "crates/ui-contract/src/project_notes.rs": "99be18d3a829f9723ad500a56c94de27a7daaea3412a95af32bb9def0abc122e",
    "desktop/src/local.rs": "2454092f84c420559215ba6af434a255fbc4608a23d30e1abc3e880613c49951",
    "desktop/src/shell/navigation.rs": "e79637cc115afb68c31f0b6fdaca26571eb74fe2d1e4b1bfde0f0d128b4a42ec",
    "desktop/src/shell.rs": "afdaa5b2114c92560f69492f0254669263f23872b79c9ef42500cb835fb00a52",
    "crates/dreaming-web/src/browser/rebind.rs": "b8fcff455492d43a2ac73e42500f9aee4b82927ee0e0716c8590638ae9ea3351",
    "crates/dreaming-web/src/browser/workspace.rs": "24db1baebb67021f7d2bc725d535f6fa75756801d35c243bb8041f5be6ac8202",
    "crates/dreaming-web/src/browser/workspace/project_notes.rs": "53482c8fe336c57a54f68a8fcf7165908540e578ea6a727ee17b83957a55c2dd",
    "crates/dreaming-web/src/browser/workspace/agent_enrollment.rs": "37564796d372edad0e98a17a2e3d3f8fdc335c0d1a92f29b0094a7827e28d568",
    "crates/dreaming-web/src/view/workspace.rs": "0dca575e56fac905ef59053dc59872b0e1082466ddf1f310a54b495460c55412",
    "crates/dreaming-web/src/view/workspace/project_notes.rs": "2b90a7ba93021070ca73d9774d20f2c0e81ef5903b1f5e0f5e8f91d49ce710eb",
    "crates/dreaming-web/src/view/workspace/agent_enrollment.rs": "7814dbf9e378860dd2e439aad4fa825eae437ca5d08b928fec7b86287357fbbc",
    "crates/server/src/native/agent_enrollment.rs": "c37083877659c03b5aac6114f87f28377911d7bae093cb37b7b419e473ab4775",
    "crates/server/src/native/agent_memory.rs": "a43e36c6da0662aeb0390520cf15c1a9d9f204d648b985cfb64d0ca3c10593cc",
    "crates/store/src/agent_enrollment.rs": "6c08b7bcc662bbe70dd9094eef36890f77b97291116b6ee9970a4d3021d40ed3",
    "crates/store/src/agent_enrollment/memory.rs": "184f3106b7db02439b4d293fcc6583d96a994af9d2dd37f25ad01b244f37f5fc",
    "crates/ui-contract/src/agent_memory.rs": "f6362a830df03895214c24ca55737e7f54df1714473a44381dc8c5dd96898c24",
    "crates/dreaming-web/src/browser.rs": "7174104794b73b34dcf928740a2c85f2c4f2c21bfd2c7c34e38e5ac2c20a0dee",
    "crates/dreaming-web/src/browser/palette.rs": "f2d8e31d537fbb5e41dd339b68c3051d3b14e07583874cf1badc7ab1af3dea0c",
    "crates/dreaming-web/src/palette_query.rs": "423e9e266f86739900458bd4a523788cf47c04be0641dbcc61fe623280b0d5d5",
    "crates/dreaming-web/src/view.rs": "5e5ab9613ada9c2dc395acf4c805606b07fcc7ab01560992139ff10a23dc252b",
    "crates/dreaming-web/src/browser/workspace/agent_enrollment/memory.rs": "8ba2305b964d93334b91d84bec661d79036824d5720c031d363148f5a8aa5bf9",
    "crates/dreaming-web/src/view/workspace/agent_enrollment/memory.rs": "2df4af7670d4339129dc9b36ae752f89822bf6b504f8b4621a0740bff56b9cea",
    BRAND: "364e514d7acb72aa8cc95883f2042679de3191a9c8e1df40fee0800b1363983e",
    "crates/dreaming-web/src/lib.rs": "5f0984a830c18c67e6dc8866e8e1fe102cc752390b579fefcb27f978deb525d7",
}
QA_REFS = {
    "ui/tests/browser.py": "7295a7bf7c7c6520dc2c81a9a231ae801119aaf9ba8beda4be4201cfb9279ada",
    "tools/qualification/browser_kit_preflight.py": "d11dbd12f12f1615c4f7ff158299363c9f1f575412007f45f5027bfe149626d6",
    "crates/server/examples/project_knowledge_preview.rs": "e9f1e31e8e4e850bb18869b95b937b14a9afc039e7f506fc5ef14604577587b7",
    "crates/server/examples/fork_draft_preview.rs": "988ba07b9d493c72c8701f1212efc541cd7ba27e553d660a74b767aaee337937",
    "ui/tests/project_knowledge.py": "1970c20886aabdd84b37136b48723d7857e97707eee4163baf5219f9a7c6fbf1",
    "ui/tests/fork_draft.py": "e79ae33adaf19f8f000ba740dac24a1eeffa79065a6fd70810f4cec42a16d65b",
    "ui/tests/local_catalog_timestamp.py": "807f1d19ba2cbbf86dcc1eb5db49b4ff62e77dc2132893dd96e282f69946bc00",
}
MAIN_CASES = (
    "unselected-home-omits-owner-notes",
    "external-a-explicit-empty-list",
    "byte-budget-dirty-close-and-native-guards",
    "explicit-review-caret-and-one-save",
    "explicit-select-full-read-and-readonly",
    "real-held-read-blocks-close-and-rebind",
    "restart-a-old-ticket-fresh-read",
    "physical-b-empty-refuses-a-ticket",
    "return-a-explicit-withdraw",
    "restart-a-withdrawal-persists",
)
LOST_CASES = (
    "committed-save-delivery-lost-no-auto-retry",
    "explicit-list-reconciles-once-old-save-conflicts",
    "actual-foreign-window-denial-scrubs-detached-notes",
)
REMOTE_CASE = "actual-paired-browser-omits-owner-notes-and-refuses-route"


class Unqualified(Exception):
    pass


class Oracle(Exception):
    pass


def require(ok, reason):
    if not ok:
        raise Unqualified(reason)


def check(ok, reason):
    if not ok:
        raise Oracle(reason)


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def exact_executable(path, expected):
    require(path.is_absolute() and not path.is_symlink(), "qualified-executable-path")
    with path.open("rb") as f:
        a = os.fstat(f.fileno())
        require(stat.S_ISREG(a.st_mode) and a.st_nlink == 1
                and a.st_mode & stat.S_IXUSR and f.read(4) == b"\x7fELF",
                "qualified-linux-elf-required")
        f.seek(0)
        digest = hashlib.file_digest(f, "sha256").hexdigest()
        b = os.fstat(f.fileno())
    signature = lambda x: (x.st_dev, x.st_ino, x.st_mode, x.st_size, x.st_nlink, x.st_mtime_ns, x.st_ctime_ns)
    require(signature(a) == signature(b) == signature(path.stat(follow_symlinks=False))
            and digest == expected, "qualified-executable-changed")
    return digest


def isolated(root):
    return {"PATH": "/usr/bin:/bin", "HOME": str(root), "TMPDIR": str(root),
            "XDG_CONFIG_HOME": str(root / "config"), "XDG_CACHE_HOME": str(root / "cache"),
            "LANG": "C.UTF-8", "LC_ALL": "C.UTF-8", "TZ": "UTC"}


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("server", "fixture", "dist", "chromium", "ffprobe", "out", "kit-manifest",
                 "product-root", "qa-root"):
        parser.add_argument("--" + name, required=True, type=Path)
    for name in ("revision", "qa-tree", "kit-sha256", "chromium-sha256", "ffprobe-sha256"):
        parser.add_argument("--" + name, required=True)
    parser.add_argument("--profile", choices=["release"], required=True)
    args = parser.parse_args()
    require(sys.platform.startswith("linux"), "linux-venue-required")
    for value in (args.revision, args.qa_tree):
        require(re.fullmatch(r"[0-9a-f]{40}", value) is not None, "expected-full-source-tree")
    for value in (args.kit_sha256, args.chromium_sha256, args.ffprobe_sha256):
        require(re.fullmatch(r"[0-9a-f]{64}", value) is not None, "expected-review-digest")
    for name in ("server", "fixture", "dist", "chromium", "ffprobe", "out", "kit_manifest",
                 "product_root", "qa_root"):
        require(getattr(args, name).is_absolute(), "absolute-private-path-required")
    require(not args.out.exists() and Path(__file__).resolve() == (args.qa_root / DRIVER).resolve(),
            "fresh-output-and-reviewed-driver-required")
    require(all(not args.out.resolve().is_relative_to(p.resolve())
                for p in (args.product_root, args.qa_root, args.dist)), "output-outside-kit")
    return args


def preflight(args):
    require(all(sha(args.product_root / p) == v for p, v in PRODUCT_PINS.items()),
            "actual-notes-behavior-source-pins")
    require(all(sha(args.qa_root / p) == v for p, v in QA_REFS.items()), "prior-helper-pins")
    require(args.fixture.name.replace("-", "_").startswith("project_notes_preview"),
            "reviewed-private-project-notes-fixture-required")
    verifier = args.qa_root / "tools/qualification/browser_kit_preflight.py"
    with tempfile.TemporaryDirectory(prefix="notes-kit-") as temp:
        work = Path(temp)
        cmd = [sys.executable, "-I", str(verifier), str(args.kit_manifest),
               "--manifest-sha256", args.kit_sha256, "--product-tree", args.revision,
               "--qa-tree", args.qa_tree, "--product-root", str(args.product_root),
               "--qa-root", str(args.qa_root), "--server", str(args.server),
               "--fixture", str(args.fixture), "--dist", str(args.dist)]
        reply = subprocess.run(cmd, cwd=work, env=isolated(work), capture_output=True,
                               timeout=120, check=False)
    require(reply.returncode == 0 and not reply.stderr, "reviewed-kit-byte-check")
    lines = reply.stdout.decode("utf-8").splitlines()
    require(len(lines) == 2, "reviewed-kit-receipt-shape")
    result = json.loads(lines[0])
    require(result["productTree"] == args.revision and result["qaTree"] == args.qa_tree
            and result["driver"] == DRIVER and result["fixturePinned"] is True
            and result["assets"] == len(ASSETS), "reviewed-kit-receipt-scope")
    return {"byteOnlyPreflight": result, "kitSha256": args.kit_sha256,
            "productTree": args.revision, "qaTree": args.qa_tree,
            "fixtureSha256": sha(args.fixture), "serverSha256": sha(args.server),
            "fixtureSourceSha256": sha(args.qa_root / BRIDGE_SOURCE),
            "driverSha256": sha(args.qa_root / DRIVER),
            "chromiumSha256": exact_executable(args.chromium, args.chromium_sha256),
            "ffprobeSha256": exact_executable(args.ffprobe, args.ffprobe_sha256),
            "assetSha256": {name: sha(args.dist / name) for name, _ in ASSETS.values()},
            "brandSha256": sha(args.product_root / BRAND)}


def video_receipt(args, path, root):
    reply = subprocess.run([str(args.ffprobe), "-v", "error", "-count_frames",
                            "-show_entries", "stream=width,height,nb_read_frames",
                            "-of", "json", str(path)],
                           cwd=root, env=isolated(root), capture_output=True, timeout=35, check=True)
    streams = json.loads(reply.stdout).get("streams")
    check(not reply.stderr and isinstance(streams, list) and len(streams) == 1
          and set(streams[0]) == {"width", "height", "nb_read_frames"}
          and type(streams[0]["width"]) is int and type(streams[0]["height"]) is int
          and {k: streams[0][k] for k in VIEW} == VIEW and path.stat().st_size > 0,
          "actual-video-stream-dimensions")
    count = streams[0]["nb_read_frames"]
    check((type(count) is int and count > 0) or
          (isinstance(count, str) and re.fullmatch(r"[1-9][0-9]*", count) is not None),
          "actual-decoded-video-required")
    return {"file": path.name, "bytes": path.stat().st_size, "sha256": sha(path),
            "actualPixelDimensions": VIEW, "actualDecodedFrames": int(count),
            "clock": "Approximate host monotonic case offsets, not application latency."}


class Bridge:
    """One actual stock-pattern stdio fixture. No raw protocol data in logs."""
    def __init__(self, args, root):
        self.child = subprocess.Popen([str(args.fixture)], stdin=subprocess.PIPE,
                                      stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                      cwd=root, env=isolated(root), bufsize=0)
        # select() only promises some writable capacity. A blocking write
        # of the full frame could hang beyond the same bounded deadline.
        os.set_blocking(self.child.stdin.fileno(), False)
        self.closed = False
        self.buffer = bytearray()

    def call(self, message):
        raw = (json.dumps(message, ensure_ascii=False, separators=(",", ":")) + "\n").encode()
        check(len(raw) <= FRAME, "fixture-input-bound")
        deadline = time.monotonic() + 4.5
        fd = self.child.stdin.fileno()
        while raw:
            remaining = deadline - time.monotonic()
            check(remaining > 0 and bool(select.select([], [fd], [], remaining)[1]), "fixture-write-timeout")
            try:
                size = os.write(fd, raw)
            except BlockingIOError:
                continue  # same absolute deadline, unsent suffix only
            check(size > 0, "fixture-write-closed")
            raw = raw[size:]
        fd = self.child.stdout.fileno()
        while b"\n" not in self.buffer:
            remaining = deadline - time.monotonic()
            check(remaining > 0 and bool(select.select([fd], [], [], remaining)[0]), "fixture-read-timeout")
            chunk = os.read(fd, 65536)
            check(bool(chunk), "fixture-closed")
            self.buffer.extend(chunk)
            check(len(self.buffer) <= OUTPUT, "fixture-output-bound")
        row, _, rest = self.buffer.partition(b"\n")
        self.buffer = bytearray(rest)
        check(not self.buffer, "unexpected-second-fixture-reply")
        return json.loads(row)

    def finish(self):
        if self.closed:
            return
        self.closed = True
        self.child.stdin.close()
        try:
            code = self.child.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.child.kill()
            self.child.wait(timeout=5)
            raise Oracle("fixture-shutdown-timeout") from None
        finally:
            self.child.stdout.close()
        check(code == 0, "actual-fixture-unrelated-state-check-or-close-failed")


def body_of(reply):
    check(set(reply) == {"status", "content_type", "cache_control", "body"}
          and type(reply["status"]) is int and reply["cache_control"] == "no-store"
          and isinstance(reply["body"], str), "actual-embedded-response-frame")
    if reply["status"] == 200:
        check(reply["content_type"] == "application/json", "actual-embedded-json-content-type")
        value = json.loads(reply["body"])
        check(isinstance(value, dict), "actual-embedded-json-object")
        return value
    return None


def no_note_exposure(reply, query=None):
    raw = reply["body"]
    forbidden = [SENTINEL, "PN_QA_LOST_7319", "PN_QA_DRAFT_7319"]
    if query is not None:
        forbidden.extend(query[key] for key in ("ticket", "noteId") if key in query)
    check(all(x not in raw for x in forbidden), "denied-private-note-text-or-identity")
    try:
        value = json.loads(raw)
    except ValueError:
        return
    check(isinstance(value, dict) and not set(value) &
          {"ticket", "notes", "body", "noteId", "stamp", "scope", "noteRevision"},
          "denied-private-note-metadata")


def exact_query(q):
    op = q.get("operation")
    fields = {"operation", "projectId", "expectedRevision"}
    if op in ("read", "withdraw"):
        fields |= {"ticket", "noteId"}
    elif op == "save":
        fields |= {"ticket", "body"}
    check(op in ("list", "read", "save", "withdraw") and set(q) == fields
          and re.fullmatch(PROJECT_ID, q["projectId"]) is not None
          and re.fullmatch(r"0|[1-9][0-9]*", q["expectedRevision"]) is not None,
          "actual-closed-note-query")
    if "ticket" in fields:
        check(re.fullmatch(TICKET, q["ticket"]) is not None, "actual-note-ticket-shape")
    if "noteId" in fields:
        check(re.fullmatch(NOTE_ID, q["noteId"]) is not None, "actual-opaque-note-shape")
    if "body" in fields:
        check(isinstance(q["body"], str) and 0 < len(q["body"].encode()) <= 4096,
              "actual-note-body-range")
    return op


class PrivateLedger:
    def __init__(self, page, bridge, args):
        self.page, self.bridge = page, bridge
        self.assets = {url: ((args.dist / filename).read_bytes(), mime)
                       for url, (filename, mime) in ASSETS.items()}
        self.assets["/brand.png"] = ((args.product_root / BRAND).read_bytes(), "image/png")
        self.rows, self.probes, self.faults, self.failures = [], [], [], []
        self.requests, self.workspace = [], None
        self.hold_op, self.held, self.lose_save = None, None, False
        self.expected_abort_request = None
        page.on("request", self.issued)
        page.on("requestfailed", self.failed)
        page.on("pageerror", lambda _: self.faults.append("page-error"))
        page.route("**/*", self.route)

    def issued(self, req):
        u = urlsplit(req.url)
        self.requests.append((req.method, u.path if req.url == ORIGIN + u.path else "outside"))
        if self.requests[-1][1] == "outside":
            self.faults.append("outside-request")

    def failed(self, req):
        if req is self.expected_abort_request or (
            self.expected_abort_request is not None and req == self.expected_abort_request
        ):
            self.failures.append("deliberate-real-save-response-abort")
        else:
            path = urlsplit(req.url).path
            # All expected requests are checked through final quiet before
            # closing the context; a failed note read/write is never ignored.
            self.faults.append("unexpected-request-failure:" + (path if path in
                {WORKSPACE, CHAT, APPEARANCE, NOTES} else "asset-or-other"))

    def route(self, route):
        began = time.monotonic()
        req = route.request
        path = urlsplit(req.url).path
        try:
            check(req.url == ORIGIN + path, "outside-or-query")
            if req.method == "GET" and path in self.assets:
                data, mime = self.assets[path]
                route.fulfill(status=200, body=data, content_type=mime)
                return
            check((req.method, path) in {("GET", WORKSPACE), ("GET", CHAT),
                                        ("GET", APPEARANCE), ("POST", NOTES)}, "unapproved-request")
            # Preserve the actual recognized original Chromium header values.
            # Do not collapse multiple values into a forged singleton.
            header_list = [(item["name"].lower(), item["value"]) for item in req.headers_array()]
            allowed_headers = [(k, v) for k, v in header_list if k in ALLOW_HEADERS]
            headers = dict(allowed_headers)
            check(len(headers) == len(allowed_headers)
                  and not FORBIDDEN_HEADERS.intersection(k for k, _ in header_list)
                  and headers.get("x-dreaming-view") == "workspace"
                  and (req.method != "POST" or
                       (headers.get("origin") == ORIGIN
                        and headers.get("content-type") == "application/json")),
                  "actual-browser-origin-marker-or-content-type")
            raw = req.post_data or ""
            q = json.loads(raw) if path == NOTES else None
            op = exact_query(q) if q is not None else None
            if q is not None:
                check(self.workspace is not None and q["projectId"] == self.workspace["projectId"]
                      and q["expectedRevision"] == str(self.workspace["revision"]),
                      "actual-browser-note-project-or-revision")
            reply = self.bridge.call({"op": "request", "method": req.method, "path": path,
                                      "headers": allowed_headers, "body": raw})
            value = body_of(reply)
            if path == WORKSPACE:
                check(value is not None and re.fullmatch(PROJECT_ID, value["projectId"]) is not None,
                      "actual-workspace-readback")
                check("agentEnrollmentV1" not in value and "agentMemoryV1" not in value,
                      "actual-notes-only-enrollment-and-memory-markers-absent")
                self.workspace = value
            elif path == CHAT:
                check(value is not None, "actual-chat-readback")
            elif path == APPEARANCE:
                check(reply["status"] == 403, "expected-actual-embedded-appearance-denial")
            elif path == NOTES:
                self.rows.append({"op": op, "status": reply["status"], "query": q,
                                  "reply": value, "delivery": "forwarded"})
                if reply["status"] != 200:
                    no_note_exposure(reply, q)
                if self.hold_op == op:
                    self.hold_op = None
                    check(reply["status"] == 200 and self.held is None, "actual-hold-response")
                    self.rows[-1]["delivery"] = "held"
                    self.held = (route, reply, began)
                    return
                if self.lose_save and op == "save":
                    self.lose_save = False
                    check(reply["status"] == 200, "actual-commit-before-response-loss")
                    self.rows[-1]["delivery"] = "aborted-after-actual-200"
                    self.expected_abort_request = req
                    route.abort("failed")
                    return
            self.fulfill(route, reply)
        except Exception:
            self.faults.append("private-bridge-or-oracle-failure")
            try:
                route.abort("failed")
            except Exception:
                pass

    @staticmethod
    def fulfill(route, reply):
        headers = {"cache-control": reply["cache_control"]}
        if reply["content_type"] is not None:
            headers["content-type"] = reply["content_type"]
        route.fulfill(status=reply["status"], headers=headers, body=reply["body"].encode("utf-8"))

    def release(self):
        check(self.held is not None, "actual-held-response-missing")
        route, reply, started = self.held
        self.held = None
        # The actual wasm timeout starts at issuance (10s), not when the
        # fixture replied. Include bridge time and leave a conservative margin.
        check(time.monotonic() - started < 8.0, "actual-held-response-deadline")
        self.fulfill(route, reply)
        self.rows[-1]["delivery"] = "held-then-forwarded"

    def native_probe(self, q, status):
        op = exact_query(q)
        # Separate actual native fixture negative, not a trusted browser click.
        reply = self.bridge.call({"op": "request", "method": "POST", "path": NOTES,
                                  "headers": [["origin", ORIGIN], ["x-dreaming-view", "workspace"],
                                              ["content-type", "application/json"]],
                                  "body": json.dumps(q, ensure_ascii=False, separators=(",", ":"))})
        value = body_of(reply)
        check(reply["status"] == status, "actual-direct-native-probe-status")
        if status != 200:
            no_note_exposure(reply, q)
        self.probes.append((op, status))
        return value

    def final(self, expected_rows, expected_probes, loss=False):
        expected_abort = ["deliberate-real-save-response-abort"] if loss else []
        check(not self.faults and self.failures == expected_abort and self.held is None
              and not self.lose_save and self.hold_op is None, "final-private-ledger-fault")
        check([(r["op"], r["status"], r["delivery"]) for r in self.rows] == expected_rows,
              "final-exact-private-request-ledger")
        check(self.probes == expected_probes
              and self.requests.count(("POST", NOTES)) == len(self.rows)
              and all(m == "GET" or (m == "POST" and p == NOTES) for m, p in self.requests),
              "final-native-probes-and-browser-requests")
        return {"browserNotes": [dict(operation=r["op"], actualEmbeddedStatus=r["status"],
                                      delivery=r["delivery"]) for r in self.rows],
                "nativeProbes": [dict(operation=o, actualEmbeddedStatus=s) for o, s in self.probes],
                "browserRequestCounts": dict(Counter(m + " " + p for m, p in self.requests)),
                "expectedTransportFailureCount": len(self.failures)}


def popup(page, ledger, present=True):
    before = len(ledger.rows)
    page.locator("#project-actions").click()
    dialog = page.get_by_role("dialog", name="Project actions", exact=True)
    expect(dialog).to_be_visible()
    expect(dialog.locator("#agent-enrollment-entry, #agent-enrollment-panel, "
                                  "#agent-memory-open, #agent-memory-panel, "
                                  "#agent-memory-entry-slot, #agent-memory-panel-slot")).to_have_count(0)
    if present:
        expect(dialog.get_by_role("heading", name="Owner-saved project notes")).to_be_visible()
        expect(dialog.locator("#project-notes-status")).to_contain_text("Choose List notes")
    else:
        expect(dialog.locator("#project-notes")).to_have_count(0)
    check(len(ledger.rows) == before, "opening-project-actions-triggered-note-request")
    return dialog


def control(dialog, id_):
    return dialog.locator("#project-notes-" + id_)


def close_panel(dialog):
    dialog.get_by_role("button", name="Close project actions").click()
    expect(dialog).to_have_count(0)


def no_slot_text(value, sentinel):
    check(sentinel not in json.dumps(value, ensure_ascii=False), "foreign-note-text-or-metadata")


def request_action(page, ledger, op, action, status=200):
    before = len(ledger.rows)
    with page.expect_response(lambda r: r.url == ORIGIN + NOTES and r.request.method == "POST",
                              timeout=TIMEOUT) as observed:
        action()
    response = observed.value
    check(response.status == status and len(ledger.rows) == before + 1,
          "actual-browser-note-operation-count")
    row = ledger.rows[-1]
    check(row["op"] == op and row["status"] == status
          and (status != 200 or response.json() == row["reply"]), "actual-observed-note-response")
    return row


def list_notes(page, ledger, dialog, revision, count):
    row = request_action(page, ledger, "list", control(dialog, "list").click)
    value = row["reply"]
    check(set(value) == {"operation", "projectId", "revision", "noteRevision", "ticket", "notes"}
          and value["operation"] == "list" and value["projectId"] == row["query"]["projectId"]
          and value["revision"] == row["query"]["expectedRevision"]
          and value["noteRevision"] == str(revision) and re.fullmatch(TICKET, value["ticket"]) is not None
          and isinstance(value["notes"], list) and len(value["notes"]) == count,
          "actual-list-fields-revision-count")
    expect(control(dialog, "status")).to_contain_text("Current owner-saved notes")
    expect(control(dialog, "results")).to_contain_text(f"Notes revision {revision}")
    expect(control(dialog, "results")).to_contain_text(f"{count} of 128 saved")
    expect(control(dialog, "results").locator("button[data-note-slot]")).to_have_count(count)
    if not count:
        expect(control(dialog, "results")).to_contain_text("No owner-saved notes yet.")
    return value


def summary_exact(listing, note_id, body):
    check(listing["notes"] == [{"id": note_id, "preview": body.split("\n")[0],
                                   "bodyBytes": len(body.encode()), "previewTruncated": True}],
          "actual-single-note-summary-exact")


def read_query_for(listing, note_id):
    return {"operation": "read", "projectId": listing["projectId"],
            "expectedRevision": listing["revision"], "ticket": listing["ticket"], "noteId": note_id}


def read_check(dialog, row, listing, note_id, body):
    check(row["query"] == read_query_for(listing, note_id)
          and row["reply"] == {"operation": "read", "projectId": listing["projectId"],
                               "revision": listing["revision"], "noteRevision": listing["noteRevision"],
                               "ticket": listing["ticket"], "noteId": note_id, "body": body,
                               "provenance": "owner-statement"}, "actual-full-read-and-provenance")
    expect(control(dialog, "body")).to_be_visible()
    expect(control(dialog, "body")).to_have_value(body)
    expect(control(dialog, "body")).not_to_be_editable()
    expect(control(dialog, "status")).to_contain_text("Selected owner statement. This is not an instruction to an agent.")


def select_read(page, ledger, dialog, listing, note_id, body):
    before = len(ledger.rows)
    slot = control(dialog, "results").locator('button[data-note-slot="0"]')
    slot.click()
    expect(slot).to_have_attribute("aria-pressed", "true")
    check(len(ledger.rows) == before, "selecting-note-triggered-read")
    row = request_action(page, ledger, "read", control(dialog, "view").click)
    read_check(dialog, row, listing, note_id, body)
    return row["query"]


def scope_scripts(args):
    # Execute the exact fixed native shell notification JS, not fake user
    # clicks and not an OS picker. The fixture controller chooses A/B.
    project = (args.product_root / "desktop/src/shell/navigation.rs").read_text()
    provider = (args.product_root / "desktop/src/shell.rs").read_text()
    p = re.search(r'const PREFLIGHT: &str = r#"(.*?)"#;', project, re.S)
    r = re.search(r'let preflight = r#"(\(\(\) => \{\s*window.dispatchEvent\(new Event\(\'dreaming:provider-preflight\'\)\);.*?)"#;', provider, re.S)
    check(p is not None and r is not None, "exact-native-notification-source")
    check("dreaming:project-cancel" in project and "dreaming:provider-cancel" in provider,
          "exact-native-cancel-source")
    return {"project": p.group(1), "provider": r.group(1)}


def block_rebind(page, dialog, ledger, scripts):
    before = len(ledger.rows)
    for kind in ("project", "provider"):
        check(page.evaluate(scripts[kind]) == "blocked", "actual-renderer-preflight-not-blocked")
        expect(dialog).to_be_visible()
        expect(control(dialog, "status")).to_contain_text("Finish, cancel or discard the note")
        check(not page.locator("#app").evaluate("e => e.hasAttribute('inert')"),
              "blocked-preflight-made-root-inert")
        # This is the exact native host cancel notification, not a native
        # chooser or a synthetic button event. Provider blocked state may
        # retain an attribute because PREPARING was never set.
        page.evaluate(f"window.dispatchEvent(new Event('dreaming:{kind}-cancel'))")
    check(len(ledger.rows) == before, "blocked-preflight-requested-note-operation")


def load(page, ledger, initial=False):
    ledger.workspace = None
    if initial:
        page.goto(ORIGIN + "/", wait_until="domcontentloaded")
    else:
        page.reload(wait_until="domcontentloaded")
    expect(page.locator("#project-actions")).to_be_visible()
    expect(page.locator("#token")).to_have_count(0)
    check(ledger.workspace is not None, "actual-workspace-readback-missing")
    return ledger.workspace


def switch(page, ledger, scripts, key):
    check(page.evaluate(scripts["project"]) == "eligible", "clean-simulated-native-project-preflight")
    result = ledger.bridge.call({"op": "select", "project": key})
    check(result == {"selected": key, "unrelated_store_and_project_unchanged": True},
          "actual-embedded-selection-and-unrelated-state")
    current = load(page, ledger)
    check(current.get("projectNotesV1") is True, "actual-external-project-marker")
    return current


def restart(page, ledger, key):
    result = ledger.bridge.call({"op": "restart"})
    check(result == {"restarted": key, "same_physical_object": True,
                     "unrelated_store_and_project_unchanged": True}, "actual-same-store-reopen")
    return load(page, ledger)


def set_draft(page, dialog, text):
    field = control(dialog, "draft")
    field.click()
    page.keyboard.press("Control+a")
    page.keyboard.press("Backspace")
    page.keyboard.insert_text(text)
    expect(field).to_have_value(text)
    return field


def backward_caret(page, field):
    field.click()
    page.keyboard.press("Control+Home")
    for _ in range(6):
        page.keyboard.press("ArrowRight")
    page.keyboard.press("Shift+ArrowLeft")
    page.keyboard.press("Shift+ArrowLeft")
    state = field.evaluate("e => [e.selectionStart,e.selectionEnd,e.selectionDirection]")
    check(state == [4, 6, "backward"], "actual-keyboard-backward-caret")
    return state


def assert_caret(field, state):
    expect(field).to_be_focused()
    check(field.evaluate("e => [e.selectionStart,e.selectionEnd,e.selectionDirection]") == state,
          "actual-preserved-caret")


def own_nodes(dialog):
    return [control(dialog, key).element_handle() for key in ("draft", "body", "results")]


def scrubbed(nodes):
    check(all(node is not None and node.evaluate(
        "e => !e.isConnected && (e.tagName === 'TEXTAREA' ? e.value === '' : e.textContent === '')"
    ) for node in nodes), "actual-detached-private-node-scrub")


def save_review(page, ledger, dialog, text, cancel_first=False):
    field = set_draft(page, dialog, text)
    expect(control(dialog, "count")).to_have_text(f"{len(text.encode())} / 4096 UTF-8 bytes")
    before = len(ledger.rows)
    if cancel_first:
        caret = backward_caret(page, field)
    control(dialog, "review-save").click()
    expect(control(dialog, "confirm-message")).to_contain_text("It is not sent to any agent")
    expect(control(dialog, "confirm-cancel")).to_be_focused()
    expect(control(dialog, "confirm-action")).to_have_text("Save note")
    check(len(ledger.rows) == before, "review-triggered-save")
    if cancel_first:
        control(dialog, "confirm-cancel").click()
        expect(field).to_have_value(text)
        assert_caret(field, caret)
        expect(control(dialog, "status")).to_contain_text("Nothing was saved or withdrawn")
        check(len(ledger.rows) == before, "cancel-triggered-save")
        control(dialog, "review-save").click()
    return field


def save_receipt(row, listing, body):
    query, value = row["query"], row["reply"]
    check(query == {"operation": "save", "projectId": listing["projectId"],
                    "expectedRevision": listing["revision"], "ticket": listing["ticket"], "body": body}
          and set(value) == {"operation", "projectId", "revision", "noteRevision", "ticket", "noteId"}
          and value["operation"] == "save" and value["ticket"] == listing["ticket"]
          and value["projectId"] == listing["projectId"] and value["revision"] == listing["revision"]
          and value["noteRevision"] == "1" and re.fullmatch(NOTE_ID, value["noteId"]) is not None,
          "actual-one-save-consumed-ticket-receipt")
    return value["noteId"]


def recorder():
    start, rows = time.monotonic(), []
    def mark(case):
        rows.append({"id": case, "approxOffsetSeconds": round(time.monotonic() - start, 3),
                     "verdict": "PROVISIONAL"})
    return rows, mark


def main_journey(page, ledger, scripts, mark):
    home = load(page, ledger, initial=True)
    check("projectNotesV1" not in home, "actual-home-unselected-marker-present")
    dialog = popup(page, ledger, False)
    close_panel(dialog)
    mark(MAIN_CASES[0])

    a = switch(page, ledger, scripts, "a")
    check(a["projectId"] != home["projectId"], "actual-a-home-not-distinct")
    dialog = popup(page, ledger)
    zero = list_notes(page, ledger, dialog, 0, 0)
    mark(MAIN_CASES[1])

    # A 4096-byte committed Unicode value fits, one extra byte does not;
    # the textarea's UTF-16 maxlength alone is not the gate.
    bound = "ệ" * 1365 + "x"
    field = set_draft(page, dialog, bound)
    expect(control(dialog, "count")).to_have_text("4096 / 4096 UTF-8 bytes")
    expect(control(dialog, "review-save")).to_be_enabled()
    page.keyboard.insert_text("y")
    expect(field).to_have_value(bound + "y")
    expect(control(dialog, "count")).to_contain_text("4097 / 4096 UTF-8 bytes")
    expect(control(dialog, "review-save")).to_be_disabled()
    before = len(ledger.rows)
    block_rebind(page, dialog, ledger, scripts)
    caret = backward_caret(page, field)
    dialog.get_by_role("button", name="Close project actions").click()
    expect(control(dialog, "discard")).to_be_visible()
    control(dialog, "keep").click()
    expect(field).to_have_value(bound + "y")
    assert_caret(field, caret)
    # Ordinary destination navigation is also fenced; discarding only
    # clears the local draft, it does not secretly navigate.
    dialog.get_by_role("button", name="Tasks", exact=True).click()
    expect(control(dialog, "discard")).to_be_visible()
    control(dialog, "discard-action").click()
    expect(dialog).to_be_visible()
    expect(field).to_have_value("")
    check(len(ledger.rows) == before, "local-review-budget-discard-request")
    mark(MAIN_CASES[2])

    field = save_review(page, ledger, dialog, NOTE, cancel_first=True)
    block_rebind(page, dialog, ledger, scripts)
    stored = request_action(page, ledger, "save", control(dialog, "confirm-action").click)
    note_id = save_receipt(stored, zero, NOTE)
    expect(field).to_have_value("")
    expect(control(dialog, "status")).to_contain_text("Note saved. List / refresh notes to see it.")
    expect(control(dialog, "results").locator("button[data-note-slot]")).to_have_count(0)
    expect(control(dialog, "review-save")).to_be_disabled()
    page.wait_for_timeout(QUIET)
    check(len(ledger.rows) == 2, "implicit-list-after-save")
    mark(MAIN_CASES[3])

    listing = list_notes(page, ledger, dialog, 1, 1)
    summary_exact(listing, note_id, NOTE)
    expect(control(dialog, "results").locator("bdi")).to_have_text(NOTE.split("\n")[0].strip())
    expect(control(dialog, "results").locator("bdi b")).to_have_count(0)
    old_query = select_read(page, ledger, dialog, listing, note_id, NOTE)
    field = control(dialog, "body")
    field.click()
    page.keyboard.press("End")
    page.keyboard.insert_text("must-not-edit-readonly")
    expect(field).to_have_value(NOTE)
    mark(MAIN_CASES[4])

    # Actual embedded Read 200 is withheld, not fabricated. Stay inside the
    # product deadline and prove the real pending guards; no extra dispatch.
    ledger.hold_op = "read"
    before = len(ledger.rows)
    with page.expect_request(lambda r: r.url == ORIGIN + NOTES, timeout=TIMEOUT):
        control(dialog, "view").click()
    deadline = time.monotonic() + 3
    while ledger.held is None and time.monotonic() < deadline:
        page.wait_for_timeout(20)
    check(ledger.held is not None and len(ledger.rows) == before + 1, "actual-single-held-read")
    try:
        expect(dialog.locator("#project-notes")).to_have_attribute("aria-busy", "true")
        expect(control(dialog, "list")).to_be_disabled()
        block_rebind(page, dialog, ledger, scripts)
        dialog.get_by_role("button", name="Close project actions").click()
        expect(control(dialog, "status")).to_contain_text("Wait for the note action to settle")
        page.keyboard.press("Escape")
        expect(dialog).to_be_visible()
        check(len(ledger.rows) == before + 1, "held-read-duplicate-operation")
    finally:
        ledger.release()
    read_check(dialog, ledger.rows[-1], listing, note_id, NOTE)
    mark(MAIN_CASES[5])
    nodes = own_nodes(dialog)
    close_panel(dialog)
    scrubbed(nodes)

    same_a = restart(page, ledger, "a")
    check(same_a["projectId"] == a["projectId"] and same_a.get("projectNotesV1") is True,
          "actual-restart-a-identity")
    ledger.native_probe(old_query, 409)
    dialog = popup(page, ledger)
    fresh = list_notes(page, ledger, dialog, 1, 1)
    summary_exact(fresh, note_id, NOTE)
    check(fresh["ticket"] != listing["ticket"], "restarted-host-reused-old-ticket")
    ledger.native_probe(old_query, 409)
    select_read(page, ledger, dialog, fresh, note_id, NOTE)
    close_panel(dialog)
    mark(MAIN_CASES[6])

    b = switch(page, ledger, scripts, "b")
    check(b["projectId"] not in (home["projectId"], a["projectId"]), "actual-project-b-identity")
    foreign_query = dict(old_query, projectId=b["projectId"], expectedRevision=str(b["revision"]))
    ledger.native_probe(foreign_query, 409)
    dialog = popup(page, ledger)
    empty_b = list_notes(page, ledger, dialog, 0, 0)
    no_slot_text(empty_b, SENTINEL)
    no_slot_text(empty_b, note_id)
    expect(dialog).not_to_contain_text(SENTINEL)
    close_panel(dialog)
    mark(MAIN_CASES[7])

    back = switch(page, ledger, scripts, "a")
    check(back["projectId"] == a["projectId"], "actual-return-a-identity")
    dialog = popup(page, ledger)
    listed = list_notes(page, ledger, dialog, 1, 1)
    summary_exact(listed, note_id, NOTE)
    select_read(page, ledger, dialog, listed, note_id, NOTE)
    before = len(ledger.rows)
    control(dialog, "review-withdraw").click()
    expect(control(dialog, "confirm-message")).to_contain_text("Backups and copies are not erased")
    expect(control(dialog, "confirm-cancel")).to_be_focused()
    expect(control(dialog, "confirm-action")).to_have_text("Withdraw note")
    control(dialog, "confirm-cancel").click()
    expect(control(dialog, "body")).to_have_value(NOTE)
    check(len(ledger.rows) == before, "withdraw-review-or-cancel-triggered-request")
    control(dialog, "review-withdraw").click()
    removed = request_action(page, ledger, "withdraw", control(dialog, "confirm-action").click)
    actual_query = read_query_for(listed, note_id)
    actual_query["operation"] = "withdraw"
    check(removed["query"] == actual_query and removed["reply"] ==
          {"operation": "withdraw", "projectId": listed["projectId"], "revision": listed["revision"],
           "noteRevision": "2", "ticket": listed["ticket"], "noteId": note_id},
          "actual-withdraw-consumed-exact-id-and-ticket")
    expect(control(dialog, "status")).to_contain_text("Note withdrawn from the live list")
    expect(control(dialog, "status")).to_contain_text("Backups and copies are not erased")
    page.wait_for_timeout(QUIET)
    check(len(ledger.rows) == before + 1, "automatic-list-after-withdraw")
    empty = list_notes(page, ledger, dialog, 2, 0)
    no_slot_text(empty, SENTINEL)
    no_slot_text(empty, note_id)
    close_panel(dialog)
    mark(MAIN_CASES[8])

    after = restart(page, ledger, "a")
    check(after["projectId"] == a["projectId"], "actual-post-withdraw-restart-identity")
    dialog = popup(page, ledger)
    final_empty = list_notes(page, ledger, dialog, 2, 0)
    no_slot_text(final_empty, note_id)
    no_slot_text(final_empty, SENTINEL)
    # Direct fresh List and missing-ID probe own a separate ticket; they
    # cannot invalidate a UI ticket that will be used again.
    close_panel(dialog)
    direct = ledger.native_probe({"operation":"list", "projectId": after["projectId"],
                                  "expectedRevision": str(after["revision"])}, 200)
    check(set(direct) == {"operation", "projectId", "revision", "noteRevision", "ticket", "notes"}
          and direct["operation"] == "list" and direct["projectId"] == after["projectId"]
          and direct["revision"] == str(after["revision"])
          and direct["notes"] == [] and direct["noteRevision"] == "2"
          and re.fullmatch(TICKET, direct["ticket"]) is not None
          and direct["ticket"] != final_empty["ticket"], "actual-direct-fresh-empty-stamp")
    ledger.native_probe(read_query_for(direct, note_id), 409)
    mark(MAIN_CASES[9])


def lost_journey(page, ledger, scripts, mark):
    load(page, ledger, initial=True)
    a = switch(page, ledger, scripts, "a")
    dialog = popup(page, ledger)
    zero = list_notes(page, ledger, dialog, 0, 0)
    field = save_review(page, ledger, dialog, LOST)
    ledger.lose_save = True
    with page.expect_request(lambda r: r.url == ORIGIN + NOTES, timeout=TIMEOUT):
        control(dialog, "confirm-action").click()
    expect(control(dialog, "status")).to_contain_text(
        "Note action not confirmed. It may have been committed. Refresh notes")
    expect(field).to_have_value(LOST)
    expect(control(dialog, "review-save")).to_be_disabled()
    expect(control(dialog, "results").locator("button[data-note-slot]")).to_have_count(0)
    page.wait_for_timeout(QUIET)
    check(len(ledger.rows) == 2 and ledger.rows[-1]["delivery"] == "aborted-after-actual-200"
          and ledger.failures == ["deliberate-real-save-response-abort"], "actual-lost-save-not-exactly-once")
    note_id = save_receipt(ledger.rows[-1], zero, LOST)
    old_save = ledger.rows[-1]["query"]
    mark(LOST_CASES[0])

    listed = list_notes(page, ledger, dialog, 1, 1)
    summary_exact(listed, note_id, LOST)
    ledger.native_probe(old_save, 409)
    select_read(page, ledger, dialog, listed, note_id, LOST)
    expect(field).to_have_value(LOST)
    check(listed["projectId"] == a["projectId"], "actual-lost-save-reconcile-project")
    mark(LOST_CASES[1])

    field = set_draft(page, dialog, DRAFT)
    expect(control(dialog, "body")).to_have_value(LOST)
    nodes = own_nodes(dialog)
    check(ledger.bridge.call({"op": "deny_next"}) == {"armed": True}, "actual-foreign-window-arm")
    request_action(page, ledger, "read", control(dialog, "view").click, status=403)
    expect(page.get_by_role("heading", name="Workspace unavailable")).to_be_visible()
    expect(page.locator("#workspace-actions")).to_have_count(0)
    expect(page.locator("#project-notes")).to_have_count(0)
    scrubbed(nodes)
    mark(LOST_CASES[2])


def expected_main():
    f = "forwarded"
    return ([("list",200,f), ("save",200,f), ("list",200,f), ("read",200,f),
             ("read",200,"held-then-forwarded"), ("list",200,f), ("read",200,f),
             ("list",200,f), ("list",200,f), ("read",200,f), ("withdraw",200,f),
             ("list",200,f), ("list",200,f)],
            [("read",409), ("read",409), ("read",409), ("list",200), ("read",409)])


def expected_lost():
    f = "forwarded"
    return ([("list",200,f), ("save",200,"aborted-after-actual-200"), ("list",200,f),
             ("read",200,f), ("read",403,f)], [("save",409)])


def private_case(args, browser, root, name, journey, ids, expected, loss=False):
    scratch = root / name
    scratch.mkdir(mode=0o700)
    bridge = Bridge(args, scratch)
    context = None
    ledger = None
    rows, mark = recorder()
    try:
        context = browser.new_context(viewport=VIEW, record_video_dir=str(scratch), record_video_size=VIEW,
                                      service_workers="block")
        page = context.new_page()
        page.set_default_timeout(TIMEOUT)
        video = page.video
        ledger = PrivateLedger(page, bridge, args)
        journey(page, ledger, scope_scripts(args), mark)
        page.wait_for_timeout(QUIET)
        # Retain request and error listeners through actual context close.
        context.close()
        context = None
        result = ledger.final(*expected(), loss=loss)
        bridge.finish()
        check(tuple(r["id"] for r in rows) == ids, "complete-private-case-order")
        video_info = video_receipt(args, Path(video.path()), scratch)
        video_info["relativeDirectory"] = name
        return {"cases": rows, "video": video_info, "actualRequestEvidence": result,
                "actualFixtureExit": 0, "unrelatedProjectWorkspaceChatVerifiedAtClose": True}
    finally:
        if context is not None:
            if ledger is not None and ledger.held is not None:
                try:
                    ledger.release()
                except Exception:
                    pass
            context.close()
        bridge.finish()


def remote_case(args, browser, root, helpers):
    scratch = root / "paired-negative"
    scratch.mkdir(mode=0o700)
    # Pair off-record; authenticated stock browser intentionally has no Notes
    # capability. No token/cookie/body printed, recorded or put in a report.
    with helpers.service(args, scratch) as (origin, code):
        origin = origin.rstrip("/")
        assets = set(ASSETS) | {"/brand.png"}
        allowed_get = assets | {WORKSPACE, CHAT, "/api/v1/events"}
        off = browser.new_context(service_workers="block")
        seed_faults, seed_requests, seed_responses, seed_closed_events = [], [], [], []
        seed_closing = False
        try:
            page = off.new_page()
            def seed_guard(route):
                request = route.request
                path = urlsplit(request.url).path
                if request.url == origin + path and request.method == "GET" and path in allowed_get:
                    seed_requests.append(("GET", path))
                    route.continue_()
                elif (request.url == origin + "/api/v1/pair" and request.method == "POST"
                      and ("POST", "/api/v1/pair") not in seed_requests):
                    # Pairing body and cookie are deliberately never inspected.
                    seed_requests.append(("POST", "/api/v1/pair"))
                    route.continue_()
                else:
                    seed_faults.append("unapproved-off-record-route")
                    route.abort()
            def seed_received(reply):
                path = urlsplit(reply.url).path
                if reply.url == origin + path:
                    seed_responses.append((reply.request.method, path, reply.status))
                if reply.url == origin + WORKSPACE and reply.status == 200:
                    try:
                        value = reply.json()
                        if not isinstance(value, dict) or any(k in value for k in
                            ("projectNotesV1", "agentEnrollmentV1", "agentMemoryV1")):
                            seed_faults.append("off-record-private-marker-present")
                    except Exception:
                        seed_faults.append("off-record-workspace-body-unavailable")
            def seed_failed(request):
                if (seed_closing and request.method == "GET" and request.url == origin + "/api/v1/events"
                    and ("GET", "/api/v1/events", 200) in seed_responses):
                    seed_closed_events.append("connected-event-stream-closed-with-context")
                else:
                    seed_faults.append("off-record-unexpected-request-failure")
            page.route("**/*", seed_guard)
            page.on("pageerror", lambda _: seed_faults.append("off-record-page-error"))
            page.on("response", seed_received)
            page.on("requestfailed", seed_failed)
            page.goto(origin + "/", wait_until="domcontentloaded")
            page.locator("#token").wait_for(timeout=TIMEOUT)
            page.locator("#token").fill(code)
            with page.expect_response(lambda r: r.url == origin + "/api/v1/pair"
                                      and r.request.method == "POST", timeout=TIMEOUT) as paired:
                page.get_by_role("button", name="Connect", exact=True).click()
            check(paired.value.status == 200, "actual-pair-not-accepted")
            page.locator("#project-actions").wait_for(timeout=TIMEOUT)
            expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
            page.wait_for_timeout(QUIET)
            # The real HttpOnly session is scoped to Path=/api/v1, not
            # the bare origin. Read only the applicable existing cookie in
            # memory; never log the value or use it on an unrelated origin.
            cookies = off.cookies(origin + WORKSPACE)
            check(len(cookies) == 1 and cookies[0].get("name") == "dreaming_session"
                  and cookies[0].get("domain") == urlsplit(origin).hostname
                  and cookies[0].get("path") == "/api/v1"
                  and cookies[0].get("httpOnly") is True
                  and cookies[0].get("sameSite") == "Strict"
                  and cookies[0].get("secure") is False
                  and isinstance(cookies[0].get("value"), str)
                  and re.fullmatch(TICKET, cookies[0]["value"]) is not None,
                  "actual-paired-route-scoped-httponly-session-missing")
        finally:
            seed_closing = True
            off.close()
        check(not seed_faults and seed_requests.count(("POST", "/api/v1/pair")) == 1
              and seed_responses.count(("POST", "/api/v1/pair", 200)) == 1
              and ("GET", WORKSPACE, 200) in seed_responses
              and ("GET", "/api/v1/events", 200) in seed_responses
              and len(seed_closed_events) <= seed_requests.count(("GET", "/api/v1/events"))
              and all(m == "GET" or (m == "POST" and p == "/api/v1/pair") for m, p in seed_requests),
              "final-off-record-pairing-ledger")
        context = browser.new_context(viewport=VIEW, service_workers="block",
                                      record_video_dir=str(scratch), record_video_size=VIEW)
        faults, requests, observed, responses, closed_events = [], [], {}, [], []
        expected_probe = False
        closing = False
        rows, mark = recorder()
        try:
            context.add_cookies(cookies)
            page = context.new_page()
            page.set_default_timeout(TIMEOUT)
            video = page.video
            def guard(route):
                req = route.request
                path = urlsplit(req.url).path
                if req.url == origin + path and req.method == "GET" and path in allowed_get:
                    requests.append(("GET", path))
                    route.continue_()
                elif (req.url == origin + NOTES and req.method == "POST" and expected_probe
                      and ("POST", NOTES) not in requests):
                    requests.append(("POST", NOTES))
                    route.continue_()
                else:
                    faults.append("unapproved-paired-route")
                    route.abort()
            def response(reply):
                path = urlsplit(reply.url).path
                if reply.url == origin + path:
                    responses.append((reply.request.method, path, reply.status))
                if reply.url == origin + WORKSPACE and reply.status == 200:
                    try:
                        value = reply.json()
                        if not isinstance(value, dict) or any(k in value for k in
                            ("projectNotesV1", "agentEnrollmentV1", "agentMemoryV1")):
                            faults.append("paired-private-marker-present")
                        else:
                            observed["workspace"] = value
                    except Exception:
                        faults.append("paired-workspace-body-unavailable")
            def failed(request):
                if (closing and request.method == "GET" and request.url == origin + "/api/v1/events"
                    and ("GET", "/api/v1/events", 200) in responses):
                    closed_events.append("connected-event-stream-closed-with-context")
                else:
                    faults.append("paired-unexpected-request-failure")
            page.on("response", response)
            page.on("requestfailed", failed)
            page.on("pageerror", lambda _: faults.append("page-error"))
            page.route("**/*", guard)
            page.goto(origin + "/", wait_until="domcontentloaded")
            expect(page.locator("#project-actions")).to_be_visible()
            expect(page.locator("#token")).to_have_count(0)
            expect(page.locator("#updates")).to_have_attribute("data-channel", "connected")
            check("workspace" in observed and "projectNotesV1" not in observed["workspace"]
                  and "agentEnrollmentV1" not in observed["workspace"]
                  and "agentMemoryV1" not in observed["workspace"],
                  "actual-paired-browser-marker-present")
            page.locator("#project-actions").click()
            dialog = page.get_by_role("dialog", name="Project actions", exact=True)
            expect(dialog).to_be_visible()
            expect(dialog.locator("#project-notes")).to_have_count(0)
            expect(dialog.locator("#agent-enrollment-entry, #agent-enrollment-panel, "
                                  "#agent-memory-open, #agent-memory-panel, "
                                  "#agent-memory-entry-slot, #agent-memory-panel-slot")).to_have_count(0)
            check(("POST", NOTES) not in requests, "paired-menu-auto-request")
            # Explicit API refusal probe, separate from the visible UI
            # (which properly has no such control), on this actual paired server.
            ws = observed["workspace"]
            expected_probe = True
            result = page.evaluate("""async q => {
                const res = await fetch('/api/v1/project-notes', {method:'POST',
                    credentials:'same-origin', mode:'same-origin', redirect:'error',
                    headers:{'Content-Type':'application/json'}, body:JSON.stringify(q)});
                return {status:res.status, body:await res.text()};
            }""", {"operation":"list", "projectId":ws["projectId"],
                    "expectedRevision":str(ws["revision"])})
            expected_probe = False
            # The authenticated stock router excludes the private route:
            # after the real guard passes, POST reaches its asset fallback
            # and returns exactly405. A 401/403/5xx is NOT this evidence.
            check(result["status"] == 405, "paired-private-route-absent-exact-405")
            no_note_exposure(result)
            before_gets = requests.count(("GET", WORKSPACE))
            after = page.evaluate("""async () => {
                const res = await fetch('/api/v1/workspace', {method:'GET',
                    credentials:'same-origin', mode:'same-origin', redirect:'error'});
                return {status:res.status, body:await res.json()};
            }""")
            check(after["status"] == 200 and isinstance(after["body"], dict)
                  and after["body"]["projectId"] == ws["projectId"]
                  and after["body"]["revision"] == ws["revision"]
                  and "projectNotesV1" not in after["body"]
                  and "agentEnrollmentV1" not in after["body"]
                  and "agentMemoryV1" not in after["body"]
                  and requests.count(("GET", WORKSPACE)) == before_gets + 1,
                  "post-probe-actual-authenticated-same-workspace-200")
            expect(dialog.locator("#project-notes")).to_have_count(0)
            expect(dialog.locator("#agent-enrollment-entry, #agent-enrollment-panel, "
                                  "#agent-memory-open, #agent-memory-panel, "
                                  "#agent-memory-entry-slot, #agent-memory-panel-slot")).to_have_count(0)
            page.wait_for_timeout(QUIET)
            mark(REMOTE_CASE)
            closing = True
            context.close()
            context = None
            check(not faults and requests.count(("POST", NOTES)) == 1
                  and responses.count(("POST", NOTES, 405)) == 1
                  and responses.count(("GET", WORKSPACE, 200)) >= 2
                  and ("GET", "/api/v1/events", 200) in responses
                  and len(closed_events) <= requests.count(("GET", "/api/v1/events"))
                  and all(m == "GET" or (m == "POST" and p == NOTES) for m, p in requests),
                  "final-paired-probe-ledger")
            video_info = video_receipt(args, Path(video.path()), scratch)
            video_info["relativeDirectory"] = "paired-negative"
            return {"cases": rows, "video": video_info, "nativePrivateRoute": False,
                    "actualPairedDirectProbeStatus": result["status"],
                    "directProbeNotAVisibleControl": True,
                    "actualPostProbeWorkspaceStatus": after["status"],
                    "offRecordPairRequests": dict(Counter(m + " " + p for m, p in seed_requests)),
                    "offRecordResponseStatuses": [{"method":m, "path":p, "status":s} for m,p,s in seed_responses],
                    "offRecordExpectedClosedStreams": len(seed_closed_events),
                    "actualRecordedResponseStatuses": [{"method":m, "path":p, "status":s} for m,p,s in responses],
                    "recordedExpectedClosedStreams": len(closed_events),
                    "browserRequestCounts": dict(Counter(m + " " + p for m, p in requests))}
        finally:
            if context is not None:
                closing = True
                context.close()
            del cookies


def main():
    try:
        args = arguments()
        pins = preflight(args)
    except Exception:
        raise SystemExit("Project Notes QA NOT_RUN: reviewed release kit or executable prerequisite unavailable") from None
    # Import only the exact reviewed existing paired helper after preflight.
    sys.path.insert(0, str(args.qa_root / "ui/tests"))
    import browser as helpers
    require(Path(helpers.__file__).resolve() == (args.qa_root / "ui/tests/browser.py").resolve(),
            "reviewed-helper-import")
    args.out.mkdir(mode=0o700)
    report = {"kit": pins, "scope": "Actual Linux Embedded persisted Store + Release WASM/Chromium",
              "desktopMenuNotifications": "Simulated exact native PREFLIGHT/CANCEL only; no OS chooser or WebView2.",
              "windows": "NOT_RUN", "provider": "NOT_RUN", "ordinaryTurnNoteIsolation": "NOT_RUN: no separately qualified actual actor in this driver",
              "secureErasure": "NOT_CLAIMED", "oldPairDelayedDenial": "NOT_RUN: legitimate pending guard prevents native rebind",
              "performance": "NOT_RUN", "cases": [], "scenarios": [], "complete": False}
    provisional = []
    try:
        with sync_playwright() as pw:
            launch_home = args.out / "browser-home"
            launch_home.mkdir(mode=0o700)
            browser = pw.chromium.launch(executable_path=str(args.chromium), headless=True,
                                          chromium_sandbox=True, env=isolated(launch_home),
                                          args=["--disable-background-networking"])
            try:
                for name, fn in [
                    ("main", lambda: private_case(args, browser, args.out, "main", main_journey,
                                                  MAIN_CASES, expected_main)),
                    ("lost", lambda: private_case(args, browser, args.out, "lost", lost_journey,
                                                  LOST_CASES, expected_lost, loss=True)),
                    ("paired-negative", lambda: remote_case(args, browser, args.out, helpers)),
                ]:
                    try:
                        result = fn()
                        result["scenario"] = name
                        provisional.append(result)
                    except Exception:
                        report["scenarios"].append({"scenario": name, "verdict": "FAILED_OR_INCOMPLETE",
                                                    "passingCaseRowsPublished": 0})
            finally:
                browser.close()
    except Exception:
        report["runnerFailure"] = "browser-or-fixture-incomplete"
    # No PASS before complete postflight identity requalification.
    qualified = False
    try:
        qualified = preflight(args) == pins
    except Exception:
        pass
    report["postflight"] = {"qualified": qualified, "sameReviewedKit": qualified}
    for result in provisional:
        result["verdict"] = "PASS" if qualified else "UNQUALIFIED_INPUT_IDENTITY"
        result["passingCaseRowsPublished"] = len(result["cases"]) if qualified else 0
        for row in result["cases"]:
            row["verdict"] = result["verdict"]
            report["cases"].append(row)
        report["scenarios"].append(result)
    expected = (*MAIN_CASES, *LOST_CASES, REMOTE_CASE)
    report["complete"] = (qualified and "runnerFailure" not in report
                          and tuple(row["id"] for row in report["cases"]) == expected
                          and all(row["verdict"] == "PASS" for row in report["cases"]))
    (args.out / "cases.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    if not report["complete"]:
        raise SystemExit("Project Notes QA incomplete; see private case receipt without raw bodies/tickets")
    print(f"PASS: {len(report['cases'])} qualified Project Notes states; Linux fixture, not Windows or provider acceptance.")


if __name__ == "__main__":
    main()
