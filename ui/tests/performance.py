"""Release-only app timing. Never install extensions, record auth or reuse a live profile."""
from browser import connect, digest, isolated, options, service
import json
import math
import os
from pathlib import Path
import platform
from statistics import median
import tempfile
from time import perf_counter
from playwright.sync_api import sync_playwright

# Local planning fixture: confirm a heading inside the selected detail body,
# not just an active tab button or an arbitrary article from the old panel.
PANEL_CASES = {
    "profiles": ('nav [data-action="profiles"]', "section.profiles h2#profiles-title", "Agent profiles"),
    "router": ('aside [data-action="router"]', "h2.cockpit-title", "Cockpit"),
    "supervisor": ('aside [data-action="supervisor"]', "section.advisor h2", "Supervisor"),
}

# Shared by both timing probes. A frame/task is only an opportunity to present;
# require a current, non-hidden destination heading at that opportunity.
PANEL_VISIBILITY = """
const panelVisible = (selector, text) => {
  const target = document.querySelector(selector);
  if (!target?.isConnected || target.textContent.trim() !== text ||
      getComputedStyle(target).visibility !== "visible" || !target.getClientRects().length) return false;
  for (let node = target; node; node = node.parentElement) {
    if (Number(getComputedStyle(node).opacity) === 0) return false;
  }
  const rect = target.getBoundingClientRect();
  const left = Math.max(0, rect.left), right = Math.min(innerWidth, rect.right);
  const top = Math.max(0, rect.top), bottom = Math.min(innerHeight, rect.bottom);
  return right > left && bottom > top &&
    target.contains(document.elementFromPoint((left + right) / 2, (top + bottom) / 2));
};
"""


# Each mark is emitted by the product. Input timing uses the original trusted
# event timestamp. A frame + task is an opportunity to present, not proof
# photons reached a physical display in this headless build.
SCRIPT = """
(() => {
  const now = () => performance.now();
  const mark = key => performance.getEntriesByName("dreaming:" + key).at(-1)?.startTime;
  const ready = () => document.querySelector("nav") &&
    document.querySelector("#objective:not(:disabled),main .objective");
  window.arm = (mode, selector, text, kind, visiblePanel = false) => {
""" + PANEL_VISIBILITY + """
    window.proof = new Promise((resolve, reject) => {
      let start = mode === "navigation" ? 0 : null;
      const begin = e => {
        if (e.isTrusted && start === null) start = e.timeStamp;
      };
      if (start === null) addEventListener(kind, begin, {capture:true, once:true});
      let awaiting = null;
      let pending = null;
      if (mode === "service") {
        const busy = document.getElementById("busy");
        awaiting = new MutationObserver(() => {
          if (start === null || !busy.textContent || pending) return;
          pending = {pendingDomMs: now() - start};
          requestAnimationFrame(() => setTimeout(() => {
            if (busy.isConnected && busy.textContent) pending.pendingFrameTaskMs = now() - start;
          }, 0));
        });
        awaiting.observe(busy, {childList:true,subtree:true,characterData:true});
      }
      const cutoff = setTimeout(() => reject(Error("App did not reach " + selector)), 5000);
      const observer = new PerformanceObserver(entries => {
        if (start === null) return;
        const expected = mode === "local" ? "dom-commit" : "readback-dom";
        const committed = entries.getEntries().find(e =>
          e.name === "dreaming:" + expected && e.startTime >= start);
        if (!committed || !ready()) return;
        const el = document.querySelector(selector);
        if (!el || (text && el.textContent.trim() !== text)) return;
        const handler = mark("handler");
        const dom = committed.startTime;
        const bounds = {start, dom, commitMs: dom-start};
        if (mode === "navigation") {
          bounds.wasmMs = mark("wasm-ready") - mark("wasm-start");
          bounds.navResponseMs = performance.getEntriesByType("navigation")[0]?.responseEnd;
        } else {
          if (!(handler >= start)) throw Error("Missing input handler mark");
          bounds.dispatchMs = handler - start;
          bounds.handlerToCommitMs = dom - handler;
        }
        observer.disconnect();
        awaiting?.disconnect();
        requestAnimationFrame(t => setTimeout(() => {
          clearTimeout(cutoff);
          const frameTaskMs = now()-start;
          if (visiblePanel && !panelVisible(selector, text)) {
            reject(Error("Panel destination not visible at frame: " + selector));
            return;
          }
          resolve({...bounds, ...pending, frameTimestamp:t, frameTaskMs});
        }, 0));
      });
      observer.observe({type:"mark",buffered:mode==="navigation"});
    });
  };
  window.arm("navigation", "nav", "", "");
})();
"""


def trial(page, name, mode, selector, action, text="", kind="click", *, visible_panel=False):
    page.evaluate("argv=>window.arm(...argv)", [mode, selector, text, kind, visible_panel])
    action()
    return {"scenario": name, **page.evaluate("window.proof")}


def panel_trial(page, name, panel):
    source, heading, text = PANEL_CASES[panel]
    selector = (f'#workspace[data-inspect=true] #inspector:not([inert])'
                f':has(#detail-tab-{panel}[aria-pressed=true]) '
                f'#detail-content[aria-labelledby="detail-tab-{panel}"] {heading}')
    return trial(page, name, "local", selector, page.locator(source).first.click,
                 text, visible_panel=True)


def stats(values, budget):
    ordered = sorted(values)
    result = {"count": len(values), "max": max(values)}
    for p in (50, 95, 99):
        result["p" + str(p)] = ordered[math.ceil(p * len(values) / 100) - 1]
    if budget:
        misses = sum(value > budget for value in values)
        result.update(budget=budget, misses=misses, verdict="TARGET_NOT_MET" if misses else "WITHIN_SAMPLE")
    return result


def rollup(rows):
    groups = {}
    for row in rows:
        for key, n in row.items():
            if key.endswith("Ms") and n is not None:
                groups.setdefault((row["scenario"], key), []).append(n)
    results = {}
    for (name, key), values in groups.items():
        target = 10 if name in ("cold-navigation", "warm-reopen") else 15
        results[name + "." + key] = stats(values, target if key in ("frameTaskMs", "commitMs", "pendingFrameTaskMs", "pendingDomMs") else None)
    return results


def run(args, p, root, samples, launches):
    rows = []

    def launch():
        start = perf_counter()
        browser = p.chromium.launch(executable_path=args.chromium, headless=True,
                                    chromium_sandbox=True, env=isolated(root),
                                    args=["--disable-background-networking"])
        rows.append({"scenario": "browser-process", "launchMs": (perf_counter() - start) * 1000})
        return browser

    for _ in range(launches - 1):
        launch().close()
    browser = launch()
    try:
        with service(args, root) as (origin, code):
            page = browser.new_page(viewport={"width": 1440, "height": 900}, color_scheme="dark",
                                    reduced_motion="reduce")
            connect(page, origin, code)
            editor = page.locator("#objective")
            editor.wait_for()
            frames = page.evaluate("""() => new Promise(done => {
              const a=[]; function frame(t){a.push(t); if(a.length < 31) requestAnimationFrame(frame);
              else done(a.slice(1).map((x,i)=>x-a[i]));} requestAnimationFrame(frame);})""")
            inspector_only = os.environ.get("DREAMING_INSPECTOR_ONLY") == "1"
            page.add_init_script(script=SCRIPT)
            cdp = page.context.new_cdp_session(page)
            for i in range(1 if inspector_only else samples):
                for name in ("cold-navigation", "warm-reopen"):
                    if name == "cold-navigation":
                        cdp.send("Network.clearBrowserCache")
                    page.goto(origin, wait_until="domcontentloaded")
                    record = page.evaluate("window.proof")
                    rows.append({"scenario": name, "sample": i, **record})
            # One stopped mission for repeated route transitions.
            page.locator("#objective").fill("Measure local planning")
            page.locator("form.composer button").click()
            stop = page.locator('[data-action="stop"]')
            stop.wait_for()
            stop.click()
            page.get_by_text("stopped", exact=True).wait_for()
            for i in range(samples):
                for name, panel in (("profile-panel", "profiles"), ("router-panel", "router"),
                                    ("supervisor-panel", "supervisor")):
                    rows.append({"sample": i, **panel_trial(page, name, panel)})
                for name, source, target in (
                    ("dismiss-panel", 'aside [data-action="inspect"]', '.shell[data-inspect=false]'),
                    ("new", 'nav [data-action="new"]', "#objective"),
                    ("search", 'nav [data-action="palette"]', "#search"),
                    ("select", "#matches button", "main .objective"),
                    ("refresh", 'header [data-action="refresh"]', "main .objective"),
                ):
                    if inspector_only and name == "new":
                        break
                    row = trial(page, name, "service" if name == "refresh" else "local",
                                target, page.locator(source).first.click)
                    rows.append({"sample": i, **row})
            # Deliberately report size. No provider is launched; planning and
            # stopped are the real server states observed by this client.
            for i in range(0 if inspector_only else samples):
                page.locator('nav [data-action="new"]').click()
                editor.fill(f"Plan {i}")
                for name, source, target in [("start", "form.composer button", "planning"),
                                             ("stop", '[data-action="stop"]', "stopped")]:
                    rows.append({"sample": i, "missions": i + 2,
                                 **trial(page, name, "service", "main .status", page.locator(source).click, target)})
            browser_version = browser.version
    finally:
        browser.close()
    return rows, browser_version, frames


def main():
    args = options()
    if args.profile != "release":
        raise SystemExit("Benchmark requires the same revision release service and UI")
    try:
        samples = int(os.environ.get("DREAMING_TRIALS", "100"))
        launches = int(os.environ.get("DREAMING_LAUNCHES", "20"))
    except ValueError:
        raise SystemExit("DREAMING_TRIALS and DREAMING_LAUNCHES must be positive integers") from None
    if min(samples, launches) < 1:
        raise SystemExit("DREAMING_TRIALS and DREAMING_LAUNCHES must be positive integers")
    with tempfile.TemporaryDirectory(prefix="dreaming-perf-") as d, sync_playwright() as pw:
        load = os.getloadavg() if hasattr(os, "getloadavg") else None
        rows, version, frames = run(args, pw, Path(d), samples, launches)
    traces = args.out / "timing-traces.jsonl"
    traces.write_text("".join(json.dumps(r) + "\n" for r in rows), encoding="utf-8")
    summary = rollup(rows)
    cpu = platform.processor()
    if Path("/proc/cpuinfo").exists():
        cpu = next((x.split(":", 1)[-1].strip() for x in Path("/proc/cpuinfo").read_text().splitlines()
                    if x.startswith("model name")), cpu)
    audit = {"spec": "2026-12-13", "requirements": ["D21a", "D21b"], "candidate": args.revision,
             "browser": version, "serverSha256": digest(args.server),
             "wasmSha256": digest(args.dist / "dreaming_web_bg.wasm"), "traceSha256": digest(traces),
             "platform": platform.platform(), "cpu": cpu, "logicalCpus": os.cpu_count(),
             "loadBefore": load, "loadAfter": os.getloadavg() if hasattr(os, "getloadavg") else None,
             "scope": "Linux headless, 1440x900 dark release, loopback real Rust, no native provider",
             "frameMs": frames, "observedHz": 1000 / median(frames),
             "scopeFilter": "four panel transitions only; navigation is warmup" if os.environ.get("DREAMING_INSPECTOR_ONLY")=="1" else "all",
             "dataset": "0 missions on openings; 1 stopped on transitions; incremental 2..N+1 on start/stop",
             "cache": "Process launch separate. Paired, clear HTTP cache before cold nav. Warm same browser; server no-store.",
             "endpoints": "Navigation start or trusted input through confirmed workspace DOM plus frame/task opportunity. Not display hardware or provider completion.",
             "pending": "A pending DOM update may be replaced by final readback before a frame. Only survivors have pendingFrameTaskMs.",
             "metrics": summary,
             "verdict": "TARGET_NOT_MET" if any(x.get("misses", 0) for x in summary.values()) else "WITHIN_SAMPLE_ONLY"}
    (args.out / "summary.json").write_text(json.dumps(audit, indent=2), encoding="utf-8")
    print(audit["verdict"], "trace sha256", digest(traces))


if __name__ == "__main__":
    main()
