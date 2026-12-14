"""P20-C1 v1: paired Linux browser / real WASM and server / isolated stdio fixture.

Run as documented in docs/core/a5-p20.md. Errors fail closed; proxy data
must not be reported as native-provider, desktop or physical-paint results.
"""
import json
import math
import os
import platform
import sys
import tempfile
from pathlib import Path
from statistics import median

from playwright.sync_api import expect, sync_playwright

from browser import digest, isolated, options, service
from p20_provider import install_fixture, now

# Keep hot callbacks local to Chromium. No Python round trip or observer task
# between the matching mutation and the rendering opportunity.
PROBE = r"""
() => {
  function visible(el) {
    if (!el?.isConnected || !el.getClientRects().length) return false;
    const r = el.getBoundingClientRect();
    return r.height > 0 && r.width > 0 && r.bottom > 0 && r.top < innerHeight &&
           r.left < innerWidth && r.right > 0 && getComputedStyle(el).visibility === "visible";
  }
  function paintedContent(el, key) {
    if (!visible(el)) return false;
    if (key === "pending" || key === "open") return true;
    // A 48 KiB paragraph can intersect the viewport while the requested
    // tail is out of view. Confirm the marker itself, including feed clip.
    const needle = key === "complete" ? "[f19]" : key;
    const text = el.firstChild;
    if (!text || text.nodeType !== Node.TEXT_NODE) return false;
    const pos = text.data.lastIndexOf(needle);
    if (pos < 0) return false;
    const range = new Range();
    range.setStart(text, pos);
    range.setEnd(text, pos + needle.length);
    const box = range.getBoundingClientRect(), feed = $("#feed").getBoundingClientRect();
    return box.width > 0 && box.height > 0 && box.bottom > Math.max(0, feed.top) &&
           box.top < Math.min(innerHeight, feed.bottom) && box.right > Math.max(0, feed.left) &&
           box.left < Math.min(innerWidth, feed.right);
  }
  const $ = selector => document.querySelector(selector);
  const answer = () => Array.from(document.querySelectorAll("#chat-history .answer p")).at(-1);
  const state = () => $("#chat-controls .status")?.dataset.state;
  function ready(key) {
    const selected = $('#chat-list [aria-current="true"]');
    if (key === "open") return $("#chat-history details[open] code");
    if (key === "pending") {
      const pending = $("#chat-pending") || $("#chat-error");
      if (pending?.textContent.includes("Sending")) return pending;
      if (state() === "running" && selected?.title === "alpha") return $("#chat-controls .status");
      return null;
    }
    if (key === "complete") {
      return state() === "completed" && answer()?.textContent.endsWith("[f19]") ? answer() : null;
    }
    if (key.startsWith("[")) return answer()?.textContent.includes(key) ? answer() : null;
    return selected?.title === key && answer()?.textContent.endsWith(key) && state() === "completed"
      ? answer() : null;
  }
  window.armP20 = ({kind, keys}) => {
    let start = null;
    const pending = new Set(keys);
    const rows = [];
    function input(e) {
      if (!e.isTrusted || (e.type === "keydown" && (e.key !== "Enter" || !e.ctrlKey))) return;
      removeEventListener(kind, input, true);
      start = e.timeStamp;
    }
    addEventListener(kind, input, true);
    window.p20 = new Promise(resolve => {
      const finish = () => {
        clearTimeout(timer);
        watch.disconnect();
        resolve({start, rows, missing: [...pending]});
      };
      const timer = setTimeout(finish, 15000);
      const watch = new MutationObserver(() => {
        if (start === null) return;
        for (const key of pending) {
          if (!ready(key)) continue;
          pending.delete(key);
          const mutation = performance.now();
          requestAnimationFrame(() => setTimeout(() => {
            const frame = performance.now();
            const target = ready(key);
            rows.push({key, mutation, frame, visible: paintedContent(target, key)});
            if (rows.length === keys.length) finish();
          }, 0));
        }
      });
      watch.observe(document, {subtree:true,attributes:true,childList:true,characterData:true});
    });
  };
}
"""


def verify(check, reason):
    if not check:
        raise ValueError(reason)


def stats(values, budget=20):
    data = sorted(values)
    verify(data and all(math.isfinite(x) and x >= 0 for x in data), "Invalid timing distribution")
    return {"count": len(data), "maxMs": data[-1], "budgetMs": budget,
            "exceeded": sum(x > budget for x in data),
            **{f"p{q}Ms": data[math.ceil(q * len(data) / 100) - 1] for q in (50, 95, 99)}}


def bracket(page):
    samples = []
    for _ in range(12):
        before = now()
        value = page.evaluate("performance.now()")
        after = now()
        # Allow 0.1 ms either side for Chromium's reduced precision clock.
        samples.append((before - value - 0.1, after - value + 0.1))
    return min(samples, key=lambda pair: pair[1] - pair[0])


def measure(page, kind, keys, activate):
    page.evaluate("args => window.armP20(args)", {"kind": kind, "keys": keys})
    activate()
    result = page.evaluate("window.p20")
    verify(result["start"] is not None and not result["missing"], f"Missing input or update: {result['missing']}")
    records = {r["key"]: r for r in result["rows"]}
    verify(len(result["rows"]) == len(keys) == len(records), "Incomplete or repeated samples")
    for key in keys:
        row = records[key]
        verify(row["frame"] >= row["mutation"] >= result["start"], "Invalid clock order")
        if not row["visible"]:
            print(f"FAILED: {key} not visible at rendering opportunity", file=sys.stderr)
    return result["start"], records


def send(page, label):
    page.locator("#message").fill(label)
    page.keyboard.press("Control+Enter")


def capture(page, root):
    page.evaluate(PROBE)
    intervals = page.evaluate("""() => new Promise(resolve => {
      const ticks = [];
      function tick(t) {
        ticks.push(t);
        if (ticks.length===31) resolve(ticks.slice(1).map((v,i) => v - ticks[i]));
        else requestAnimationFrame(tick);
      }
      requestAnimationFrame(tick);
    })""")
    for label in ("alpha", "beta"):
        page.keyboard.press("Alt+c")
        page.locator("#chat-model").fill("fixture")
        send(page, label)
        expect(page.locator("#chat-controls .status")).to_have_attribute("data-state", "completed")
        answer = page.locator("#chat-history .answer p").inner_text()
        verify(len(answer) == 49152 and answer.endswith(label), "Wrong seed transcript")
    switches = []
    for label in ("alpha", "beta") * 4:
        source = page.locator(f'#chat-list button[title="{label}"]')
        start, rows = measure(page, "click", [label], source.click)
        switches.append({"input": start, **rows[label]})
    tool = page.locator("#chat-history details.tool summary").first
    start, rows = measure(page, "click", ["open"], tool.click)
    opened = {"input": start, **rows["open"]}
    verify(len(page.locator("#chat-history details[open] code").first.text_content()) >= 12288,
           "Missing tool output")
    tool.click()
    send(page, "background")
    expect(page.locator("#chat-controls .status")).to_have_attribute("data-state", "running")
    page.locator('#chat-list button[title="alpha"]').click()
    page.locator("#message").fill("foreground")
    before = bracket(page)
    keys = [f"[f{i:02}]" for i in range(20)]
    start, rows = measure(page, "keydown", ["pending", *keys, "complete"],
                          lambda: page.keyboard.press("Control+Enter"))
    after = bracket(page)
    verify(page.locator("#chat-history .answer p").last.inner_text() == "".join(keys),
           "Lost, duplicated or reordered foreground events")
    page.locator('#chat-list button[title="beta"]').click()
    expect(page.locator("#chat-controls .status")).to_have_attribute("data-state", "completed")
    expect(page.locator("#chat-history .answer p").last).to_have_text(
        "".join(f"[b{i:02}]" for i in range(48)))
    fg, bg = (json.loads((root / (name + ".json")).read_text()) for name in ["foreground", "background"])
    verify(len(fg["preWrite"]) == 20 and len(bg["preWrite"]) == 48 and
           bg["preWrite"][0] <= fg["preWrite"][0] < fg["preWrite"][-1] <= bg["preWrite"][-1],
           "Streams did not overlap for entire foreground workload")
    low = min(before[0], after[0])
    high = max(before[1], after[1])
    verify(high - low < 5, "Host/renderer clock uncertainty too high")
    samples = [{"input": start, "preWrite": t, **rows[k]} for k, t in zip(keys, fg["preWrite"])]
    summary = {
        "switchDom": stats([r["mutation"] - r["input"] for r in switches]),
        "switchFrameTask": stats([r["frame"] - r["input"] for r in switches]),
        "toolFrameTask": stats([opened["frame"] - opened["input"]]),
        "pendingFrameTask": stats([rows["pending"]["frame"] - start]),
        "stdioDomUpper": stats([r["mutation"] + high - r["preWrite"] for r in samples]),
        "stdioFrameTaskLower": stats([max(0, r["frame"] + low - r["preWrite"]) for r in samples]),
        "stdioFrameTaskUpper": stats([r["frame"] + high - r["preWrite"] for r in samples]),
    }
    return {"refreshHz": 1000 / median(intervals), "intervals": intervals, "offsetMs": [low, high],
            "switches": switches, "tool": opened, "events": samples, "summary": summary,
            "foreground": fg, "background": bg, "pending": rows["pending"], "complete": rows["complete"],
            "inputToChildReceiveMs": [fg["turnReceived"] - start - x for x in (high, low)],
            "inputToCompletedFrameTaskMs": rows["complete"]["frame"] - start}


def main():
    args = options()
    verify(args.profile == "release" and sys.platform == "linux", "Linux release only")
    with tempfile.TemporaryDirectory(prefix="dreaming-p20-") as tmp, sync_playwright() as pw:
        root = Path(tmp)
        fixture = install_fixture(root)
        errors = []
        started = now()
        with service(args, root, process_fixture=fixture) as (origin, code):
            service_ready = now()
            browser = pw.chromium.launch(executable_path=args.chromium, headless=True, chromium_sandbox=True,
                                         args=["--disable-background-networking"], env=isolated(root))
            page = browser.new_page(viewport={"width": 1440, "height": 900}, color_scheme="dark",
                                    reduced_motion="reduce")
            page.on("pageerror", lambda _: errors.append(True))
            page.goto(origin, wait_until="domcontentloaded")
            page.locator("#token").wait_for()
            prompt = now()
            try:
                page.locator("#token").fill(code)
                page.get_by_role("button", name="Connect", exact=True).click()
                page.locator("nav").wait_for()
            except Exception:
                raise AssertionError("Pairing did not result in a visible workspace") from None
            ready = now()
            data = capture(page, root)
            verify(not errors, "Uncaught application errors")
            model = next((line.partition(":")[2].strip() for line in Path("/proc/cpuinfo").read_text().splitlines()
                          if line.startswith("model name")), "unreported")
            missed = any(row["exceeded"] for row in data["summary"].values())
            samples = [*data["switches"], data["tool"], data["pending"], data["complete"], *data["events"]]
            hidden = [sample["key"] for sample in samples if not sample["visible"]]
            # Retain each attempted frame for diagnosis even if its marker was
            # hidden. Such a sample is NOT visible latency or a timing pass.
            result = "VISIBILITY_FAILURE" if hidden else "TARGET_NOT_MET" if missed else "WITHIN_PROXY_BUDGET"
            data.update(cpuModel=model, proxyResult=result, hiddenAtFrame=hidden,
                        workload="P20-C1-v1", revision=args.revision, profile=args.profile,
                        os=platform.platform(), cpus=len(os.sched_getaffinity(0)),
                        ramBytes=os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGE_SIZE"),
                        browser=browser.version, nativeProvider=False, physicalPaint=False,
                        scope="Chromium paired, two stdio fixture children, monotonic ms, no model",
                        serverSha256=digest(args.server), wasmSha256=digest(args.dist / "dreaming_web_bg.wasm"),
                        providerSha256=digest(fixture), scriptSha256=digest(Path(__file__)),
                        coldMs={"service": service_ready - started, "prompt": prompt - started,
                                "pairedWorkspace": ready - started, "over100ms": ready - started > 100})
            browser.close()
    (args.out / "p20.json").write_text(json.dumps(data, indent=2, allow_nan=False) + "\n")
    print(json.dumps(data["summary"], indent=2))
    verify(not hidden, f"Hidden at first frame: {hidden}")


if __name__ == "__main__":
    main()
