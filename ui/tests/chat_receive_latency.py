"""Receive-latency v1: real isolated Rust/WASM + paired Linux Chromium.

Preserves the prior P20 workload. A separately reviewed fixed stdio fixture
emits synthetic text only; no product hook, mock response or added API request.
DOM observation and frame opportunity are not physical display or provider
network latency. Requires an independently reviewed exact release kit.
"""
import argparse
import hashlib
import importlib.metadata
import json
import math
import os
import platform
import re
import stat
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from urllib.parse import urlsplit

DRIVER = "ui/tests/chat_receive_latency.py"
FIXTURE = "ui/tests/chat_receive_provider.py"
CHAT = "/api/v1/chat"
SEND = "/api/v1/chat/send"
WORKSPACE = "/api/v1/workspace"
ASSETS = ("index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm")
VIEW = {"width": 1440, "height": 900}
PLAN = tuple((mode, i, count) for mode, count in (("idle", 10), ("warm", 20), ("burst", 20))
             for i in range(3))
TOTAL = sum(row[2] for row in PLAN)
BUDGET = 10.0
MAX_GETS = 256
MAX_BODY = 1024 * 1024
MAX_MANIFEST = 2 * 1024 * 1024
MAX_SOURCE = 16 * 1024 * 1024
READ_CHUNK = 1024 * 1024
MAX_ASSET = 32 * 1024 * 1024
MAX_BINARY = 256 * 1024 * 1024
TERMINAL_QUIET_MS = 400
TERMINAL_QUIET_LIMIT_MS = 4000
EPS = 0.1
CLOCK_LIMIT = 2.0
PRODUCT_PINS = {
    "crates/providers/src/process.rs": "a7bd0863ea2bcf80b2e2ec5a6467076e487f347ab07149b1578c7b99272c1a03",
    "crates/providers/src/process/codex.rs": "141290549cac4de4952130f1e1d0e81e023a8bbd3da4e88a498e0bc209caea0d",
    "crates/server/src/lib.rs": "f70941e64e95e4dece6070618ab69f9c874489fc2f02eaad0df692d3021527f6",
    "crates/dreaming-web/src/chat/local.rs": "86317c033d01ece768aabbe1d75251d70402dd5c91118e42914534d9ff10aed8",
    "crates/dreaming-web/src/chat/prefix.rs": "4799b229a8aaa1ec795665e5ba801510fc7385837a18a0ef9abef1cfa7ec2a9e",
    "crates/dreaming-web/src/browser/events.rs": "55aaed1e478fb8a3f09ac7bcca7285b42b31dabdc7e9a103e19f3faac70cd849",
    "crates/dreaming-web/src/browser/tail.rs": "06641fca5ab7c623fae6a479ef4be0137ad2e08047350548796e0c1b7d986ba5",
    "Cargo.lock": "da4779f087b15c1916ccfc6a0706c2d0630f3cefbd694f159f4e8fce5da1cc32",
    "crates/server/src/native.rs": "67c0bbef52387def56f27ea9f8336c6e13a490699abce7f30df6ecd15ba148b0",
    "crates/server/src/events.rs": "8db559abeaae02be842dfbdf3810a36694ea8222a31980f23da7d55dd160081a",
    "crates/server/src/native/prefix.rs": "e94f192ddbbfed470deb2dab6565eb5ba317f16fa8558236cea5499cdfc8d61c",
    "crates/dreaming-web/src/browser.rs": "ad01129bb3e7ff72560b3b95c1e41f9defdae388ec463e05f5f88cc16f10e078",
    "crates/dreaming-web/src/browser/workspace.rs": "24db1baebb67021f7d2bc725d535f6fa75756801d35c243bb8041f5be6ac8202",
    "crates/dreaming-web/src/browser/workspace/agent_enrollment.rs": "37564796d372edad0e98a17a2e3d3f8fdc335c0d1a92f29b0094a7827e28d568",
    "crates/dreaming-web/src/browser/workspace/agent_enrollment/memory.rs": "6b7b789f548ba5f95cd140467cd096f05d223abae176f7053e6b4b2370047ff2",
    "crates/dreaming-web/src/browser/chatting.rs": "92c6ea3b08090c255273a4cb8c512844d5f8d420130bcdb25539721844fa0a70",
    "crates/dreaming-web/src/browser/palette.rs": "ed1426494bfe2158e63f29ebe887345a69ea2b5d3a58a5e41d140d5d57d3d251",
    "crates/dreaming-web/src/chat.rs": "4ebf52aaeada8dfdb11f51b90a4d89addb4f0aae374302a249b7080ccf4e2036",
    "desktop/src/shell.rs": "afdaa5b2114c92560f69492f0254669263f23872b79c9ef42500cb835fb00a52",
    "crates/server/src/service.rs": "81eae16dec03d2882b9d8bd90b3f19f99a3d0136a5666dd30ecd2780bc2d08c8",
    "crates/ui-contract/src/lib.rs": "dcbec880d56a554cbaec6a5c11aa1ee743e1f0f2a27a192d466b739f0e987813",
    "crates/dreaming-web/src/lib.rs": "6c11877c795649f6cdbb086a0075075aaa72d761d8c6fa23c56678e54f6ad57d",
    "crates/dreaming-web/src/view.rs": "87facc8092a7c80126533e6551e381ef87a9f484adf606a31035a60072503934",
}
QA_REFS = {
    "ui/tests/core_p20.py": "fb07ac983160aa61e6d68c0b26796babc5baf92f541a3ec9fd184fc8bbafd763",
    "ui/tests/p20_provider.py": "98a3ff7ec944069f028a058f956f9318edc6459f4cccf5c31cc9864bc6effa9f",
    "ui/tests/chat_invalidation.py": "4728e55ad27a68d35ced389b7bda577d285538836eea04a593e1b7c24e9d250a",
    "ui/tests/browser.py": "7295a7bf7c7c6520dc2c81a9a231ae801119aaf9ba8beda4be4201cfb9279ada",
    "tools/qualification/browser_kit_preflight.py": "d11dbd12f12f1615c4f7ff158299363c9f1f575412007f45f5027bfe149626d6",
    "docs/core/a5-p20.md": "a432d12a6fe871344150da749be7fe03c09eb25f02fe8508711e9ec554bd571c",
}


class Unqualified(Exception):
    pass


def require(ok, reason):
    if not ok:
        raise Unqualified(reason)


def sha(path):
    # Product/QA pins precede the standard verifier; apply the same
    # nonblocking regular-file fence here, not an unbounded convenience read.
    return read_regular(path,MAX_SOURCE)[0]


def isolated(root):
    return {"PATH": "/usr/bin:/bin", "HOME": str(root), "TMPDIR": str(root),
            "XDG_CONFIG_HOME": str(root / "config"), "XDG_CACHE_HOME": str(root / "cache"),
            "LANG": "C.UTF-8", "LC_ALL": "C.UTF-8", "TZ": "UTC"}


def signature(s):
    return (s.st_dev,s.st_ino,s.st_mode,s.st_size,s.st_nlink,s.st_mtime_ns,s.st_ctime_ns)


def read_regular(path,limit,*,dir_fd=None,size=None,expected=None,keep=False,
                 executable=False,elf=False):
    # Port the existing stock verifier's stable_open/read_at pattern:
    # pre-stat regular singly linked path; O_NONBLOCK closes the FIFO race
    # before fstat; same identity before and after bounded reads. No read
    # from a device, symlink, FIFO, or unbounded grown file.
    if dir_fd is None:
        absolute=Path(path)
        require(absolute.is_absolute() and absolute.resolve()==absolute,
                "canonical-bounded-input-path")
    before=os.stat(path,dir_fd=dir_fd,follow_symlinks=False)
    require(stat.S_ISREG(before.st_mode) and before.st_nlink==1
            and not before.st_mode&(stat.S_ISUID|stat.S_ISGID|stat.S_ISVTX)
            and 0<before.st_size<=limit and (size is None or before.st_size==size),
            "bounded-regular-input")
    require(not executable or before.st_mode&stat.S_IXUSR,"exact-executable-mode")
    fd=os.open(path,os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK,dir_fd=dir_fd)
    try:
        first=os.fstat(fd)
        require(signature(first)==signature(before) and stat.S_ISREG(first.st_mode),
                "regular-input-changed-before-open")
        digest=hashlib.sha256()
        remaining=before.st_size
        raw=bytearray()
        head=bytearray()
        while remaining:
            chunk=os.read(fd,min(remaining,READ_CHUNK))
            require(bool(chunk) and len(chunk)<=remaining,"truncated-bounded-input")
            if elf and len(head)<4:
                head.extend(chunk[:4-len(head)])
            digest.update(chunk)
            remaining-=len(chunk)
            if keep:raw.extend(chunk)
        require(not os.read(fd,1),"regular-input-grew-while-reading")
        require(signature(os.fstat(fd))==signature(before)==
                signature(os.stat(path,dir_fd=dir_fd,follow_symlinks=False)),
                "regular-input-changed-while-reading")
        require(not elf or bytes(head)==b"\x7fELF","actual-linux-executable")
        value=digest.hexdigest()
        require(expected is None or value==expected,"exact-bounded-input-pin")
        return value,bytes(raw),before
    finally:
        os.close(fd)


def exact_executable(path, expected, elf=True, size=None):
    require(path.is_absolute() and path.resolve()==path and not path.is_symlink(),
            "exact-executable-path")
    return read_regular(path,MAX_BINARY,size=size,expected=expected,
                        executable=True,elf=elf)[0]

def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("server", "fixture", "dist", "chromium", "out", "kit-manifest",
                 "product-root", "qa-root"):
        parser.add_argument("--" + name, required=True, type=Path)
    for name in ("revision", "qa-tree", "kit-sha256", "chromium-sha256",
                 "python-sha256", "playwright-version"):
        parser.add_argument("--" + name, required=True)
    parser.add_argument("--profile", choices=["release"], required=True)
    args = parser.parse_args()
    require(sys.platform == "linux" and platform.machine() == "x86_64",
            "linux-x86_64-release-only")
    # The Playwright driver itself inherits this process environment.
    # Demand a cleared launcher, not just a sanitized child service.
    allowed_env = {"PATH","HOME","TMPDIR","XDG_CONFIG_HOME","XDG_CACHE_HOME",
                   "LANG","LC_ALL","LC_CTYPE","TZ"}
    require(os.environ.get("PATH") == "/usr/bin:/bin"
            and set(os.environ) <= allowed_env, "cleared-runner-environment")
    for value in (args.revision, args.qa_tree):
        require(re.fullmatch(r"[0-9a-f]{40}", value) is not None, "exact-source-root")
    for value in (args.kit_sha256, args.chromium_sha256, args.python_sha256):
        require(re.fullmatch(r"[0-9a-f]{64}", value) is not None, "exact-review-digest")
    for name in ("server", "fixture", "dist", "chromium", "out", "kit_manifest",
                 "product_root", "qa_root"):
        value = getattr(args, name)
        require(value.is_absolute() and value.resolve() == value, "canonical-absolute-path")
    require(Path(__file__).resolve() == args.qa_root / DRIVER and not args.out.exists(),
            "reviewed-driver-fresh-output")
    require(not any(args.out.is_relative_to(p) for p in (args.product_root, args.qa_root, args.dist)),
            "output-outside-reviewed-inputs")
    require(not any(args.fixture.is_relative_to(p) for p in (args.product_root, args.qa_root, args.dist)),
            "fixture-executable-outside-source-project")
    return args


def unique_pairs(pairs):
    result=dict(pairs)
    require(len(result)==len(pairs),"duplicate-reviewed-manifest-key")
    return result


def forbidden_constant(_):
    raise Unqualified("nonfinite-reviewed-manifest")


def external_manifest(args):
    # Same raw, externally reviewed manifest used by the independent
    # byte/tree verifier. Never derive expected artifact hashes from local
    # binaries or from the directory the service happened to copy.
    _,raw,_=read_regular(args.kit_manifest,MAX_MANIFEST,expected=args.kit_sha256,keep=True)
    v=json.loads(raw,object_pairs_hook=unique_pairs,parse_constant=forbidden_constant)
    require(isinstance(v,dict) and set(v)=={"schema","kind","profile","product","qa",
            "driver","server","fixture","assets"}
            and type(v["schema"]) is int and v["schema"]==1
            and v["kind"]=="dreaming-browser-kit-preflight" and v["profile"]=="release"
            and v["driver"]==DRIVER and set(v["assets"])==set(ASSETS),
            "reviewed-manifest-scope")
    def pin(x,limit):
        require(isinstance(x,dict) and set(x)=={"bytes","sha256"}
                and type(x["bytes"]) is int and 0<x["bytes"]<=limit
                and isinstance(x["sha256"],str) and re.fullmatch(r"[0-9a-f]{64}",x["sha256"]),
                "reviewed-artifact-pin")
        return {"bytes":x["bytes"],"sha256":x["sha256"]}
    return {"server":pin(v["server"],MAX_BINARY),"fixture":pin(v["fixture"],MAX_BINARY),
            "assets":{name:pin(v["assets"][name],MAX_ASSET) for name in ASSETS}}


def served_assets(directory,pins):
    # Stock browser.service() copies the reviewed dist to the actual local
    # service asset root. Check THAT root, not just its source counterpart.
    # Bound the inventory and disallow symlinks/nonregular/extraneous files.
    before=os.stat(directory,follow_symlinks=False)
    require(stat.S_ISDIR(before.st_mode),"served-root-directory")
    fd=os.open(directory,os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK|os.O_DIRECTORY)
    def inventory():
        found=set()
        # New directory file description each time, independent of any
        # directory iterator offset, still inside the pinned directory.
        scan_fd=os.open(".",os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK|os.O_DIRECTORY,
                        dir_fd=fd)
        try:
            require(signature(os.fstat(scan_fd))==signature(before),"served-inventory-root-identity")
            with os.scandir(scan_fd) as entries:
                for entry in entries:
                    require(len(found)<len(ASSETS) and entry.name in ASSETS
                            and entry.name not in found,"served-asset-exact-membership")
                    found.add(entry.name)
            require(found==set(ASSETS)==set(pins) and
                    signature(os.fstat(scan_fd))==signature(before),"served-asset-exact-membership")
        finally:
            os.close(scan_fd)
    try:
        require(signature(os.fstat(fd))==signature(before),"served-root-identity")
        inventory()
        observed={}
        for name in ASSETS:
            expected=pins[name]
            digest,_,first=read_regular(name,MAX_ASSET,dir_fd=fd,
                                         size=expected["bytes"],expected=expected["sha256"])
            observed[name]={"bytes":first.st_size,"sha256":digest,
                            "identity":signature(first)}
        inventory()
        require(signature(before)==signature(os.fstat(fd))==
                signature(os.stat(directory,follow_symlinks=False)),"served-root-changed")
        return {"directoryIdentity":signature(before),"files":observed}
    finally:
        os.close(fd)


def preflight(args):
    require(all(sha(args.product_root / p) == v for p, v in PRODUCT_PINS.items()),
            "actual-receive-product-pins")
    require(all(sha(args.qa_root / p) == v for p, v in QA_REFS.items()),
            "frozen-workload-and-helper-pins")
    reviewed=external_manifest(args)
    python = Path(sys.executable).resolve()
    exact_executable(python, args.python_sha256)
    require(str(python).isascii() and not any(c.isspace() for c in str(python))
            and len(str(python)) < 120, "reviewed-fixture-interpreter")
    require(importlib.metadata.version("playwright") == args.playwright_version,
            "reviewed-playwright-version")
    _,fixture_source,_=read_regular(args.qa_root/FIXTURE,64*1024,keep=True)
    expected=b"#!" + str(python).encode("ascii") + b"\n" + fixture_source
    require(len(expected)<=64*1024,"exact-reviewed-stdio-fixture-size")
    _,fixture_raw,_=read_regular(args.fixture,64*1024,size=len(expected),keep=True,
                                  executable=True)
    require(fixture_raw==expected,"exact-reviewed-stdio-fixture-source")
    require(len(expected)==reviewed["fixture"]["bytes"] and
            hashlib.sha256(expected).hexdigest()==reviewed["fixture"]["sha256"],
            "independently-reviewed-fixture-artifact")
    fixture_digest=exact_executable(args.fixture,reviewed["fixture"]["sha256"],elf=False,
                                    size=reviewed["fixture"]["bytes"])
    chromium = exact_executable(args.chromium, args.chromium_sha256)
    helper = args.qa_root / "tools/qualification/browser_kit_preflight.py"
    with tempfile.TemporaryDirectory(prefix="receive-kit-") as temp:
        work = Path(temp)
        result = subprocess.run([str(python), "-I", str(helper), str(args.kit_manifest),
            "--manifest-sha256", args.kit_sha256, "--product-tree", args.revision,
            "--qa-tree", args.qa_tree, "--product-root", str(args.product_root),
            "--qa-root", str(args.qa_root), "--server", str(args.server),
            "--fixture", str(args.fixture), "--dist", str(args.dist)],
            cwd=work, env=isolated(work), capture_output=True, timeout=120, check=False)
    require(result.returncode == 0 and not result.stderr, "reviewed-kit-byte-check")
    lines = result.stdout.decode("utf-8").splitlines()
    require(len(lines) == 2, "reviewed-kit-receipt-shape")
    receipt = json.loads(lines[0])
    require(receipt["productTree"] == args.revision and receipt["qaTree"] == args.qa_tree
            and receipt["driver"] == DRIVER and receipt["fixturePinned"] is True
            and receipt["assets"] == len(ASSETS), "reviewed-kit-receipt-scope")
    require(external_manifest(args)==reviewed,"reviewed-manifest-post-verifier")
    server_digest=exact_executable(args.server,reviewed["server"]["sha256"],
                                   size=reviewed["server"]["bytes"])
    require(exact_executable(args.fixture,reviewed["fixture"]["sha256"],elf=False,
                             size=reviewed["fixture"]["bytes"])==fixture_digest,
            "reviewed-fixture-post-verifier")
    return {"byteOnlyPreflight": receipt, "kitSha256": args.kit_sha256,
            "serverSha256": server_digest, "fixtureSha256": fixture_digest,
            "serverBytes": reviewed["server"]["bytes"],"fixtureBytes":reviewed["fixture"]["bytes"],
            "fixtureSourceSha256": sha(args.qa_root / FIXTURE), "driverSha256": sha(args.qa_root / DRIVER),
            "chromiumSha256": chromium, "pythonSha256": args.python_sha256,
            "playwright": args.playwright_version, "assetPins": reviewed["assets"],
            "assetSha256": {n:reviewed["assets"][n]["sha256"] for n in ASSETS}}


def marker(label, i):
    return f"[{label}-{i:02}]"


# Observe only the actual product DOM. No fetch monkeypatch, synthetic
# event, content injection, generic perf mark or forced scroll. The scope
# is bound before release and each advancement includes every new ordinal.
PROBE = r"""
({id, title, keys}) => {
  const wanted = keys.map((_, i) => keys.slice(0,i+1).join(""));
  const rows = [], faults = [];
  let seen = 0, pendingFrames = 0, terminal = false, terminalDomMs = null, done = false;
  const scope = () => {
    const selected = [...document.querySelectorAll('#chat-list [aria-current="true"]')];
    return selected.length === 1 && selected[0].isConnected &&
      selected[0].getAttribute("data-id") === id && selected[0].title === title &&
      document.visibilityState === "visible" && !document.querySelector("#token") &&
      !(document.querySelector("#chat-error")?.textContent.trim());
  };
  const answer = () => [...document.querySelectorAll("#chat-history .answer p")].at(-1);
  const state = () => document.querySelector("#chat-controls .status")?.dataset.state;
  const visible = (i) => {
    const el = answer(), feed = document.querySelector("#feed");
    if (!scope() || !el?.isConnected || !feed?.isConnected ||
        el.closest("[hidden],[inert]") || el.childNodes.length !== 1 ||
        el.firstChild.nodeType !== Node.TEXT_NODE ||
        getComputedStyle(el).visibility !== "visible") return false;
    const text = el.firstChild, pos = text.data.indexOf(keys[i]);
    if (pos < 0 || text.data.lastIndexOf(keys[i]) !== pos) return false;
    const rg = new Range(); rg.setStart(text, pos); rg.setEnd(text, pos+keys[i].length);
    const r = rg.getBoundingClientRect(), f = feed.getBoundingClientRect();
    return r.width>0 && r.height>0 && r.bottom>Math.max(0,f.top) &&
        r.top<Math.min(innerHeight,f.bottom) && r.right>Math.max(0,f.left) &&
        r.left<Math.min(innerWidth,f.right);
  };
  let complete;
  window.receiveProbe = new Promise(r => complete = r);
  const finish = () => {
    if (done) return; done = true; clearTimeout(timer); observer.disconnect();
    complete({rows, seen, terminal, terminalDomMs, faults, pendingFrames});
  };
  const check = () => {
    if (done) return;
    // Timestamp before geometry or formatting, keep all coalesced ordinals.
    const at = performance.now();
    if (!scope()) { faults.push("selection-or-access-changed"); finish(); return; }
    const el = answer(), text = el?.textContent || "";
    if (text) {
      const count = wanted.indexOf(text) + 1;
      if (!count || count < seen) { faults.push("wrong-or-reversed-tail"); finish(); return; }
      if (count > seen) {
        for (let i=seen; i<count; ++i) {
          const row = {ordinal:i, count, domMs:at, visibleAtDom:visible(i)};
          rows.push(row); pendingFrames++;
          requestAnimationFrame(() => {
            if (done) return;
            row.rafMs = performance.now(); row.visibleAtRaf = visible(i);
            setTimeout(() => {
              if (done) return;
              row.frameTaskMs = performance.now(); row.visibleAtFrame = visible(i);
              pendingFrames--;
              if (terminal && seen===keys.length && !pendingFrames) finish();
            },0);
          });
        }
        seen = count;
      }
    }
    if (state()==="completed") {
      terminal = seen===keys.length && text===wanted.at(-1);
      if (!terminal) { faults.push("terminal-before-exact-tail"); finish(); return; }
      if (terminalDomMs===null) terminalDomMs=at;
      if (!pendingFrames) finish();
    } else if (state()!=="running") {
      faults.push("not-running-or-completed"); finish();
    }
  };
  const observer = new MutationObserver(check);
  const timer = setTimeout(finish, 18000);
  observer.observe(document, {subtree:true,attributes:true,childList:true,characterData:true});
  if (!scope() || state()!=="running" || answer()) { faults.push("not-empty-current-running"); finish(); }
}
"""


def ns():
    return time.monotonic_ns()


def offset_bracket(page):
    rows = []
    for _ in range(12):
        before = ns() / 1e6
        browser = page.evaluate("performance.now()")
        after = ns() / 1e6
        require(all(math.isfinite(v) for v in (before, browser, after)) and after >= before,
                "invalid-calibration-clock")
        rows.append([before-browser-EPS, after-browser+EPS])
    return min(rows, key=lambda row: row[1]-row[0])


def timer_resolution(page):
    # Measure effective reported positive step; require the conservative
    # 0.1 ms allowance used in all comparisons to cover that observation.
    value = page.evaluate("""() => {
      let last=performance.now(), min=Infinity;
      for(let i=0;i<32768;i++){const x=performance.now();
        if(x>last) min=Math.min(min,x-last); last=x;}
      return Number.isFinite(min)?min:null;
    }""")
    require(value is not None and math.isfinite(value) and 0 < value <= EPS+0.00001,
            "reported-renderer-timer-resolution")
    return value


def frame_cadence(page):
    return page.evaluate("""() => new Promise(resolve => {
      const a=[]; function k(t) { a.push(t); if(a.length===31)
        resolve(a.slice(1).map((v,i)=>v-a[i])); else requestAnimationFrame(k); }
      requestAnimationFrame(k);
    })""")


class Ledger:
    """Passive bounded response references. Never alters a request or logs raw body."""
    def __init__(self, page, origin):
        self.origin = origin.rstrip("/")
        self.entries = []
        self.gets = []
        self.posts = []
        self.errors = []
        self.active = []
        self.lastActivityNs=ns()
        page.on("request", self.request)
        page.on("response", self.response)
        page.on("requestfinished", self.finished)
        page.on("requestfailed", self.failed)
        page.on("pageerror", lambda _: self.errors.append("page-error"))

    def kind(self, request):
        u = urlsplit(request.url)
        if request.url.startswith(self.origin + "/"):
            if u.query or u.fragment:
                if u.path.startswith("/api/"):
                    self.errors.append("unexpected-api-query")
                return None
            if request.method == "GET" and u.path == CHAT:
                return "get"
            if request.method == "POST":
                if u.path not in (SEND, "/api/v1/pair"):
                    self.errors.append("unexpected-post")
                return "send" if u.path == SEND else "pair"
            if request.method not in ("GET", "HEAD"):
                self.errors.append("unexpected-method")
        else:
            self.errors.append("unexpected-origin")
        return None

    def request(self, request):
        kind = self.kind(request)
        if kind is None:
            return
        if len(self.entries) >= MAX_GETS + 2:
            self.errors.append("request-cap"); return
        if request.redirected_from is not None:
            self.errors.append("redirect")
        row = {"request": request, "kind": kind, "response": None, "finished": False,
               "startNs": ns(), "endNs": None}
        self.entries.append(row)
        self.lastActivityNs=ns()
        if kind == "get":
            if self.active:
                self.errors.append("overlapping-chat-get")
            self.active.append(row)
            self.gets.append(row)
        elif kind == "send":
            self.posts.append(row)

    def find(self, request):
        return next((r for r in self.entries if r["request"] == request), None)

    def response(self, response):
        row = self.find(response.request)
        if row is not None:
            row["response"] = response
            self.lastActivityNs=ns()

    def finished(self, request):
        row = self.find(request)
        if row is not None:
            row["finished"] = True
            row["endNs"] = ns()
            self.lastActivityNs=row["endNs"]
            if row in self.active:
                self.active.remove(row)

    def failed(self, request):
        row = self.find(request)
        if row is not None:
            self.errors.append("actual-request-failed")
            self.finished(request)

    def seal(self):
        # Actual request object identities are transient and NEVER delivered.
        # Include all admitted recorded GET/send/pair entries, response
        # identity/status and completion. No ignored late successful GET.
        require(not self.active and not self.errors and all(r["finished"] and
                r["endNs"] is not None and r["response"] is not None for r in self.entries),
                "final-passive-ledger-not-complete")
        return (tuple((id(r["request"]),id(r["response"]),r["kind"],r["response"].status,
                       r["startNs"],r["endNs"]) for r in self.entries),
                tuple(id(r["request"]) for r in self.gets))

    @staticmethod
    def payload(row):
        response = row["response"]
        require(row["finished"] and response is not None and response.status == 200,
                "actual-successful-response-required")
        require(response.headers.get("content-type", "").split(";")[0].strip() == "application/json",
                "actual-json-response-required")
        body = response.body()
        require(0 < len(body) <= MAX_BODY, "actual-response-size")
        v = json.loads(body)
        require(isinstance(v, dict), "actual-response-map")
        return v


def matching(v, project, thread, turn):
    require(v.get("projectId") == project and isinstance(v.get("threads"), list),
            "actual-project-response")
    rows = [t for t in v["threads"] if t.get("id") == thread]
    require(len(rows) == 1 and rows[0].get("turnId") == turn
            and rows[0].get("provider") == "codex" and rows[0].get("mode") == "read-only"
            and rows[0].get("supervisorFor") is None and rows[0].get("cockpitPin") is None,
            "actual-direct-thread-turn")
    return rows[0]


def response_prefix(row, expected, label):
    messages = row.get("messages")
    require(isinstance(messages, list) and all(isinstance(m,dict) for m in messages),
            "actual-message-rows")
    roles=[m.get("role") for m in messages]
    require(roles in ([],["user"],["assistant"],["user","assistant"])
            and all(m.get("text")==label for m in messages if m.get("role")=="user"),
            "actual-ordinary-fixture-rows")
    tails = [m.get("text") for m in messages if m.get("role") == "assistant"]
    if not tails:
        # Existing opt-in prefix may omit settled final messages; only a
        # real wire tail containing the exact canaries can qualify receipt.
        return 0
    require(len(tails) == 1 and tails[0] in expected, "actual-wire-tail-mismatch")
    return expected.index(tails[0])+1


def bind_responses(ledger, page, project, thread, turn, keys, label, observed, terminal_dom):
    expected = ["".join(keys[:i+1]) for i in range(len(keys))]
    resource = page.evaluate("""u => ({origin:performance.timeOrigin,
      entries:performance.getEntriesByName(u,"resource").map(x=>({
         start:x.startTime,end:x.responseEnd,kind:x.initiatorType
      }))})""", ledger.origin + CHAT)
    records = resource["entries"]
    require(len(records) == len(ledger.gets) and len(records) <= MAX_GETS
            and not ledger.active and not ledger.errors, "actual-get-resource-ledger-mismatch")
    require(len(ledger.posts)==1 and len([r for r in ledger.entries if r["kind"]=="pair"])==1,
            "exact-one-owner-send-and-pair")
    require(all(r["kind"]!="get" or r["finished"] for r in ledger.entries), "unfinished-chat-get")
    prefixes, intervals, completed = {}, [], []
    previous_end = 0.0
    for index, (net, row) in enumerate(zip(records, ledger.gets)):
        start, end = net["start"], net["end"]
        require(net["kind"] == "fetch" and all(math.isfinite(x) for x in (start,end))
                and end >= start >= previous_end-EPS, "actual-resource-order")
        previous_end = end
        timing = row["request"].timing
        # Cross-check resource/request identity rather than trusting a
        # same-URL resource list or wall clock as a latency measurement.
        require(timing["startTime"] > 0 and timing["responseEnd"] >= 0
                and abs((timing["startTime"]-resource["origin"])-start) <= 2.0
                and abs((timing["startTime"]-resource["origin"]+timing["responseEnd"])-end) <= 2.0,
                "actual-request-resource-correlation")
        v = ledger.payload(row)
        require(v.get("projectId") == project, "actual-project-response")
        # Reads before the admitted thread existed are legitimate, but
        # cannot establish a timed ordinal.
        candidates = [t for t in v.get("threads", []) if t.get("id") == thread]
        count = 0
        if candidates:
            found = matching(v, project, thread, turn)
            count = response_prefix(found, expected, label)
            require(found.get("status") in ("running", "completed"), "actual-reported-state")
            if found["status"]=="completed" and count==len(keys):
                completed.append((index,end))
        if count:
            prefixes.setdefault(count, []).append((index,end))
        intervals.append({"index":index,"startMs":start,"endMs":end,"tailOrdinals":count})
    for event in observed:
        count = event["count"]
        # The exact full prefix seen in the selected DOM, not simply a
        # successful GET or terminal receipt, must have arrived on wire.
        matches = [i for i,end in prefixes.get(count,[]) if end <= event["domMs"]+EPS]
        require(matches, "no-prior-real-get-with-exact-observed-tail")
        event["wireResponseIndex"] = matches[-1]
    # All ordinals may have been rendered while the thread was still
    # running. Require the actual same-turn completed GET carrying the
    # exact entire assistant tail BEFORE the DOM terminal observation.
    require(type(terminal_dom) in (int,float) and math.isfinite(terminal_dom)
            and terminal_dom>=max(event["domMs"] for event in observed),
            "actual-terminal-dom-clock")
    terminal=[(index,end) for index,end in completed if end<=terminal_dom+EPS]
    require(terminal,"no-prior-completed-get-with-exact-terminal-tail")
    index,end=terminal[-1]
    return intervals,{"responseIndex":index,"responseEndMs":end,"terminalDomMs":terminal_dom}


def stamps(root, label, count):
    path = root / f"stamps-{label}.ndjson"
    if not path.exists():
        return {}, None, False, "fixture-stamp-absent"
    raw = path.read_bytes()
    if len(raw) > 64 * 1024:
        return {}, None, False, "fixture-stamp-cap"
    rows, received, finished, fault = {}, None, False, None
    for line in raw.splitlines(keepends=True):
        try:
            require(line.endswith(b"\n") and len(line)<=256, "stamp-frame")
            v=json.loads(line)
            if v.get("kind")=="turn":
                require(received is None and not rows and set(v)=={"kind","receivedNs"}
                        and type(v["receivedNs"]) is int and v["receivedNs"]>0, "turn-stamp")
                received=v["receivedNs"]
            elif v.get("kind")=="delta":
                i=v["ordinal"]; pre=v["preWriteNs"]; post=v["postFlushNs"]
                require(received is not None and not finished and set(v)=={"kind","ordinal","preWriteNs","postFlushNs"}
                        and all(type(x) is int for x in (i,pre,post)) and i==len(rows) and i<count
                        and post>=pre>=(rows[i-1]["postFlushNs"] if i else received), "delta-stamp")
                rows[i]={"preWriteNs":pre,"postFlushNs":post}
            elif v.get("kind")=="finished":
                require(not finished and set(v)=={"kind","count"} and v["count"]==count==len(rows),
                        "finish-stamp")
                finished=True
            else:
                raise Unqualified("unknown-stamp")
        except Exception:
            fault="invalid-or-truncated-stamp"
            break
    return rows, received, finished, fault


def planned_trial(mode,index,count):
    return {"cohort":mode,"trial":index,"planned":count,"invocationStarted":False,
            "faults":[],"rows":[{"ordinal":i,"actualStamped":False,"observed":False,
                                  "classification":"missing"} for i in range(count)]}


def trial(args, pw, service, connect, mode, index, count, result, qualification):
    label=f"receive-{mode}-{index}"
    keys=[marker(label,i) for i in range(count)]
    result["invocationStarted"]=True
    observed=[]
    bracket=None; ledger=None; resource=[]; version=None; cadence=[]; resolution=None
    served_before=None; sealed=None; bound=False
    with tempfile.TemporaryDirectory(prefix="dreaming-receive-") as work:
        root=Path(work)
        (root/"receive-latency-sandbox").write_bytes(b"fixture-v1\n")
        browser=None
        try:
            require(not (root/"assets").exists() and not (root/"assets").is_symlink(),
                    "fresh-actual-served-root-absent")
            exact_executable(args.server,qualification["serverSha256"],size=qualification["serverBytes"])
            exact_executable(args.fixture,qualification["fixtureSha256"],elf=False,
                             size=qualification["fixtureBytes"])
            result["reviewedExecutablesBeforeTrialVerified"]=True
            with service(args, root, process_fixture=args.fixture) as (origin, code):
                served_before=served_assets(root/"assets",qualification["assetPins"])
                result["servedAssetsBeforeVerified"]=True
                browser=pw.chromium.launch(executable_path=args.chromium, headless=True,
                    chromium_sandbox=True, args=["--disable-background-networking"], env=isolated(root))
                version=browser.version
                context=browser.new_context(viewport=VIEW, reduced_motion="reduce", color_scheme="dark")
                page=context.new_page()
                page.set_default_timeout(8000)
                ledger=Ledger(page,origin)
                page.evaluate("performance.setResourceTimingBufferSize(4096)")
                connect(page, origin, code)
                page.locator('#updates[data-channel="connected"]').wait_for()
                page.evaluate("performance.setResourceTimingBufferSize(4096)")
                resolution=timer_resolution(page)
                cadence=frame_cadence(page)
                require(len(cadence)==30 and all(math.isfinite(x) and x>0 for x in cadence),
                        "actual-render-opportunity-cadence")
                page.keyboard.press("Alt+c")
                page.locator("#chat-provider").select_option("codex")
                page.locator("input#chat-model").fill("fixture")
                page.locator("#message").fill(label)
                # Trusted actual keyboard activation; normal product send.
                page.evaluate("""() => {
                  window.receiveTrustedSend = 0;
                  const observe = e => {
                    if(e.isTrusted && e.ctrlKey && e.key==="Enter") {
                      window.receiveTrustedSend++;
                      window.removeEventListener("keydown",observe,true);
                    }
                  };
                  window.addEventListener("keydown",observe,true);
                }""")
                page.keyboard.press("Control+Enter")
                require(page.evaluate("window.receiveTrustedSend") == 1, "trusted-owner-input")
                page.locator('#chat-controls .status[data-state="running"]').wait_for()
                deadline=time.monotonic()+8
                while len(ledger.posts)!=1 or not ledger.posts[0]["finished"]:
                    require(time.monotonic()<deadline and not ledger.errors, "admitted-send-timeout")
                    page.wait_for_timeout(10)  # setup only, before release
                posted=ledger.posts[0]
                sent=posted["request"].post_data_json
                require(sent.get("prompt")==label and sent.get("provider")=="codex"
                        and sent.get("model")=="fixture" and sent.get("threadId") is None
                        and sent.get("mode") in (None,"read-only") and sent.get("profile") is None
                        and sent.get("routerInstanceId") is None, "exact-disposable-owner-send")
                accepted=ledger.payload(posted)
                project=accepted["projectId"]; thread=accepted["selectedThreadId"]
                candidates=[r for r in accepted["threads"] if r.get("id")==thread]
                require(len(candidates)==1 and isinstance(project,str) and isinstance(thread,str),
                        "actual-selected-send-row")
                turn=candidates[0]["turnId"]
                require(isinstance(turn,str) and bool(turn)
                        and matching(accepted,project,thread,turn).get("status")=="running"
                        and response_prefix(candidates[0],["".join(keys[:i+1]) for i in range(count)],label)==0
                        and len(candidates[0]["messages"])==1
                        and candidates[0]["messages"][0]["role"]=="user",
                        "actual-selected-running-turn")
                # Wait for real GET confirming the exact admitted row. Do not
                # issue a test fetch. The fixture is held before all timing.
                ready=False
                while not ready:
                    require(time.monotonic()<deadline and not ledger.errors, "actual-selected-get-timeout")
                    for row in reversed(ledger.gets):
                        if row["finished"]:
                            v=ledger.payload(row)
                            if any(t.get("id")==thread for t in v.get("threads",[])):
                                found=matching(v,project,thread,turn)
                                ready=(found["status"]=="running"
                                       and response_prefix(found,["".join(keys[:i+1]) for i in range(count)],label)==0)
                                if ready: break
                    if not ready: page.wait_for_timeout(10)
                selected=page.locator('#chat-list [aria-current="true"]')
                require(selected.count()==1 and selected.get_attribute("data-id")==thread
                        and selected.get_attribute("title")==label, "selected-dom-before-release")
                before=offset_bracket(page)
                page.evaluate(PROBE,{"id":thread,"title":label,"keys":keys})
                with (root/f"release-{label}").open("xb") as release:
                    release.write(b"go\n")
                witness=page.evaluate("window.receiveProbe")
                observed=witness["rows"]
                after=offset_bracket(page)
                bracket=[min(before[0],after[0]),max(before[1],after[1])]
                result["offsetMs"]=bracket
                result["observerSeen"]=witness["seen"]
                result["terminal"]=witness["terminal"]
                result["terminalDomMs"]=witness["terminalDomMs"]
                result["faults"].extend(witness["faults"])
                if witness["pendingFrames"]:
                    result["faults"].append("unfinished-frame-observation")
                require(len(observed)==count and witness["terminal"] and not witness["faults"],
                        "missing-or-invalid-dom-observation")
                require(bracket[1]-bracket[0]<=CLOCK_LIMIT, "host-renderer-clock-uncertainty")
                # Wait outside timed stage for a bounded real terminal quiet
                # window; any late GET resets quiet. No artificial requests.
                deadline=time.monotonic()+TERMINAL_QUIET_LIMIT_MS/1000
                while ledger.active or ns()-ledger.lastActivityNs<TERMINAL_QUIET_MS*1_000_000:
                    require(time.monotonic()<deadline and not ledger.errors,
                            "final-get-quiet-window-unqualified")
                    page.wait_for_timeout(10)
                sealed=ledger.seal()
                resource,terminal_wire=bind_responses(ledger,page,project,thread,turn,keys,label,observed,
                                                      witness["terminalDomMs"])
                require(ledger.seal()==sealed and len(resource)==len(ledger.gets),
                        "passive-ledger-changed-during-binding")
                result["boundGetCount"]=len(resource)
                result["actualCompletedTerminalGet"]=terminal_wire
                bound=True
                require(page.locator("#chat-history .answer p").last.inner_text()=="".join(keys),
                        "actual-exact-terminal-text")
                require(not ledger.errors, "actual-page-or-network-failure")
                context.close()
                # We keep the seal until the owned host AND browser close,
                # including any final passive events from application teardown.
                require(ledger.seal()==sealed, "passive-ledger-changed-at-context-close")
        except Unqualified as error:
            result["faults"].append(str(error))
        except Exception:
            # Avoid leaking provider/session IDs, pairing code or raw content.
            result["faults"].append("actual-trial-failed-or-timeout")
        finally:
            if browser is not None:
                try: browser.close()
                except Exception: result["faults"].append("browser-cleanup-failed")
            try:
                exact_executable(args.server,qualification["serverSha256"],size=qualification["serverBytes"])
                exact_executable(args.fixture,qualification["fixtureSha256"],elf=False,
                                 size=qualification["fixtureBytes"])
                result["reviewedExecutablesAfterOwnedCloseVerified"]=True
            except Exception:
                result["faults"].append("actual-server-or-fixture-after-owned-close-unqualified")
            if served_before is not None:
                try:
                    after_assets=served_assets(root/"assets",qualification["assetPins"])
                    require(after_assets==served_before,"actual-served-assets-changed-across-host")
                    result["servedAssetsAfterHostCloseVerified"]=True
                    # Do not persist raw device/inode/path witnesses.
                    result["servedAssetPins"]=qualification["assetPins"]
                except Exception:
                    result["faults"].append("actual-served-assets-after-owned-host-close-unqualified")
            else:
                result["faults"].append("actual-served-assets-before-browser-unqualified")
            try:
                require(ledger is not None and bound and sealed is not None and
                        ledger.seal()==sealed and len(ledger.gets)==result.get("boundGetCount")
                        and len(ledger.posts)==1 and len([r for r in ledger.entries if r["kind"]=="pair"])==1,
                        "final-passive-request-ledger-failure")
                result["throughOwnedCloseLedgerVerified"]=True
            except Exception:
                result["faults"].append("final-passive-request-ledger-failure")
            # Qualify at the last boundary only, not in the still-live view.
            result["qualifiedEvidence"]=(not result["faults"]
                and result.get("reviewedExecutablesBeforeTrialVerified",False)
                and result.get("reviewedExecutablesAfterOwnedCloseVerified",False)
                and result.get("servedAssetsBeforeVerified",False)
                and result.get("servedAssetsAfterHostCloseVerified",False)
                and result.get("throughOwnedCloseLedgerVerified",False)
                and "actualCompletedTerminalGet" in result)
            emitted, received, finished, fault=stamps(root,label,count)
            if fault: result["faults"].append(fault)
            if not finished: result["faults"].append("fixture-not-completely-finished")
            result["fixtureComplete"]=finished
            result["fixtureReceivedNs"]=received
            result["actualGetCount"]=len(ledger.gets) if ledger else 0
            result["getResources"]=resource
            result["browserVersion"]=version
            result["frameIntervalsMs"]=cadence
            result["reportedTimerStepMs"]=resolution
            # Preserve physical write evidence in the preallocated trial
            # before attempting any derived calculation.
            for i,row in enumerate(result["rows"]):
                row["actualStamped"]=i in emitted
                row.update(emitted.get(i,{}))
            by_id={}
            for row in observed:
                i=row.get("ordinal")
                if type(i) is not int or i<0 or i>=count or i in by_id:
                    result["faults"].append("invalid-or-duplicate-observer-ordinal")
                else: by_id[i]=row
            for i,row in enumerate(result["rows"]):
                row["observed"]=i in by_id
                obs=by_id.get(i)
                if obs is not None:
                    row.update(obs)
                if i in emitted and obs is not None and bracket is not None:
                    pre,post=emitted[i]["preWriteNs"]/1e6,emitted[i]["postFlushNs"]/1e6
                    dom=obs["domMs"]
                    lower=max(0.0,dom+bracket[0]-post)
                    upper=dom+bracket[1]-pre
                    row.update(domLowerMs=lower,domUpperMs=upper)
                    for name, field in (("raf","rafMs"),("frameTask","frameTaskMs")):
                        if field in obs:
                            row[name+"LowerMs"]=max(0.0,obs[field]+bracket[0]-post)
                            row[name+"UpperMs"]=obs[field]+bracket[1]-pre
                    valid=(math.isfinite(lower) and math.isfinite(upper) and 0<=lower<=upper
                           and "rafMs" in obs and "frameTaskMs" in obs
                           and dom<=obs["rafMs"]<=obs["frameTaskMs"]
                           and all(math.isfinite(row[k]) and row[k]>=0
                                   for k in ("rafUpperMs","frameTaskUpperMs")))
                    if not valid: result["faults"].append("invalid-sample-clock-order")
                    elif (not obs["visibleAtDom"] or not obs.get("visibleAtRaf",False)
                          or not obs.get("visibleAtFrame",False)):
                        row["classification"]="hidden"
                    elif not result.get("qualifiedEvidence") or bracket[1]-bracket[0]>CLOCK_LIMIT:
                        row["classification"]="unqualified"
                    elif upper<=BUDGET: row["classification"]="proven-within"
                    elif lower>BUDGET: row["classification"]="definite-miss"
                    else: row["classification"]="uncertain"
                if i in emitted and i-1 in emitted:
                    row["actualGapAfterPreviousFlushMs"]=(emitted[i]["preWriteNs"]
                        -emitted[i-1]["postFlushNs"])/1e6
                if resource and bracket is not None and i in emitted:
                    pre_ms=emitted[i]["preWriteNs"]/1e6
                    # Browser resource start/end share performance.now.
                    # Conservative host bounds: never infer idle when a
                    # possible in-flight read overlaps the emission instant.
                    definite = any(r["startMs"]+bracket[1] <= pre_ms
                                   < r["endMs"]+bracket[0] for r in resource)
                    possible = any(r["startMs"]+bracket[0] <= pre_ms
                                   < r["endMs"]+bracket[1] for r in resource)
                    row["getAtPreWrite"]="pending" if definite else "uncertain" if possible else "idle"
                if ledger and i in emitted:
                    pre_ns=emitted[i]["preWriteNs"]
                    row["getInFlightAtPreWriteObserved"]=any(r["startNs"]<=pre_ns
                        and (r["endNs"] is None or pre_ns<r["endNs"]) for r in ledger.gets)
    if mode=="idle" and not any(r.get("getAtPreWrite")=="idle" for r in result["rows"]):
        result["faults"].append("no-proven-idle-emission-in-scheduled-idle-trial")
    if result["faults"]:
        # Keep each actual measurement but cannot qualify a partial trial.
        result["qualifiedEvidence"]=False
        for row in result["rows"]:
            if row["classification"] in ("proven-within","definite-miss","uncertain"):
                row["classification"]="unqualified"
    return result


def stats(data):
    if not data:
        return None
    data=sorted(data)
    if not all(math.isfinite(x) and x>=0 for x in data):
        return None
    return {"count":len(data),"p50Ms":data[math.ceil(len(data)*0.50)-1],
            "p95Ms":data[math.ceil(len(data)*0.95)-1],"maxMs":data[-1]}


def summarize(trials):
    result={}
    for mode in ("idle","warm","burst"):
        rows=[r for t in trials if t["cohort"]==mode for r in t["rows"]]
        counts={name:sum(r["classification"]==name for r in rows)
                for name in ("missing","hidden","unqualified","proven-within","definite-miss","uncertain")}
        # Include every finite measurement, even hidden/unqualified; the
        # classification prevents a partial numeric distribution from passing.
        result[mode]={"planned":len(rows),"actualStamped":sum(r["actualStamped"] for r in rows),
                      "observed":sum(r["observed"] for r in rows),"classifications":counts,
                      "diagnosticUpperOverBudget":sum(r.get("domUpperMs",-1)>BUDGET for r in rows),
                      "observedGetPending":sum(r.get("getInFlightAtPreWriteObserved",False) for r in rows),
                      "calibratedGetAtPreWrite":{k:sum(r.get("getAtPreWrite")==k for r in rows)
                                                for k in ("idle","pending","uncertain")}}
        metrics=("domLowerMs","domUpperMs","rafLowerMs","rafUpperMs","frameTaskLowerMs","frameTaskUpperMs")
        # Numeric observations survive a later provenance/visibility/ledger
        # HOLD but remain plainly diagnostic, never an accepted p95.
        result[mode]["diagnosticObservedDistributions"]={key:stats([r[key] for r in rows if key in r])
                                                         for key in metrics}
        eligible=all(t.get("qualifiedEvidence") and not t["faults"] for t in trials if t["cohort"]==mode)
        eligible=eligible and len([t for t in trials if t["cohort"]==mode])==3 and all(
            r["classification"] in ("proven-within","definite-miss","uncertain") for r in rows)
        result[mode]["qualifiedDistributions"]=(result[mode]["diagnosticObservedDistributions"]
                                               if eligible else None)
    return result


def invalidate_global_kit(report):
    # Final exact kit failure must retire EVERY previous qualification,
    # including successful early trials; preserve numeric observations,
    # hidden/missing statuses and all planned rows for diagnosis.
    report["globalKitStable"]=False
    for trial in report["trials"]:
        trial["qualifiedEvidence"]=False
        if "global-kit-postcheck-unqualified" not in trial["faults"]:
            trial["faults"].append("global-kit-postcheck-unqualified")
        for row in trial["rows"]:
            if row["classification"] in ("proven-within","definite-miss","uncertain"):
                row["classification"]="unqualified"


def main():
    args=arguments()
    args.out.mkdir(parents=True,exist_ok=False)
    report={"test":"receive-latency-v3","budgetMs":BUDGET,"planned":TOTAL,
            "status":"NOT_RUN","liveProvider":"NOT_RUN","providerNetwork":"NOT_RUN",
            "physicalDisplay":"NOT_RUN","WindowsWebView2":"NOT_RUN","trials":[]}
    try:
        report["qualification"]=preflight(args)
        # Imports only after the exact offline byte/tree qualification.
        from playwright.sync_api import sync_playwright
        from browser import service, connect
        try:
            with sync_playwright() as pw:
                for mode,i,count in PLAN:
                    current=planned_trial(mode,i,count)
                    report["trials"].append(current)
                    trial(args,pw,service,connect,mode,i,count,current,report["qualification"])
        finally:
            # Always recheck after the owned execution attempt, including a
            # mid-run error. A changed kit invalidates every earlier verdict.
            try:
                require(preflight(args)==report["qualification"],"reviewed-kit-changed-during-run")
                report["globalKitStable"]=True
            except Exception:
                invalidate_global_kit(report)
        require(report.get("globalKitStable") is True,"reviewed-kit-postcheck-unqualified")
        report["summary"]=summarize(report["trials"])
        all_rows=[r for t in report["trials"] for r in t["rows"]]
        require(len(all_rows)==TOTAL==150 and len(report["trials"])==9, "all-planned-rows")
        report["actualStamped"]=sum(r["actualStamped"] for r in all_rows)
        report["observed"]=sum(r["observed"] for r in all_rows)
        if any(t["faults"] or not t.get("qualifiedEvidence") for t in report["trials"]):
            report["status"]="UNQUALIFIED"
        elif any(r["classification"] in ("missing","hidden","unqualified") for r in all_rows):
            report["status"]="UNQUALIFIED"
        elif any(r["classification"]!="proven-within" for r in all_rows):
            report["status"]="TARGET_NOT_MET"
        else:
            report["status"]="WITHIN_FIXTURE_DOM_UPPER_BUDGET"
    except Unqualified as error:
        report["status"]="UNQUALIFIED" if report["trials"] else "NOT_RUN"
        report["qualificationFault"]=str(error)
    except Exception:
        report["status"]="UNQUALIFIED" if report["trials"] else "NOT_RUN"
        report["qualificationFault"]="runner-or-preflight-failed"
    finally:
        report["scope"]="Inclusive fixed local stdio emission to selected DOM observer; frame opportunity only, not physical display or live provider"
        report["clock"]="Host monotonic preWrite/postFlush + bounded Chromium performance.now offset. No subtracted observer overhead."
        report["os"]=platform.system()
        report["machine"]=platform.machine()
        report["cpus"]=len(os.sched_getaffinity(0))
        report["ramBytes"]=os.sysconf("SC_PHYS_PAGES")*os.sysconf("SC_PAGE_SIZE")
        # All planned rows survive even if the kit was missing or a trial
        # aborted before emission; distinguish unknown from numeric zero.
        have={(t["cohort"],t["trial"]) for t in report["trials"]}
        for mode,i,count in PLAN:
            if (mode,i) not in have:
                current=planned_trial(mode,i,count)
                current["faults"].append("not-attempted")
                report["trials"].append(current)
        report["summary"]=summarize(report["trials"])
        report["actualStamped"]=sum(t["actualStamped"] for t in report["summary"].values())
        report["observed"]=sum(t["observed"] for t in report["summary"].values())
        def safe_json(value):
            # Preserve attempted rows even if a malformed measurement
            # contains a non-finite numeric value; never serialize NaN.
            if isinstance(value,float) and not math.isfinite(value):
                return None
            if isinstance(value,dict):
                return {k:safe_json(v) for k,v in value.items()}
            if isinstance(value,list):
                return [safe_json(v) for v in value]
            return value
        (args.out/"receive-latency.json").write_text(json.dumps(safe_json(report),indent=2,allow_nan=False)+"\n")
        print(report["status"])
    return 0 if report["status"]=="WITHIN_FIXTURE_DOM_UPPER_BUDGET" else 1


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Unqualified:
        raise SystemExit("NOT_RUN: qualification rejected") from None
