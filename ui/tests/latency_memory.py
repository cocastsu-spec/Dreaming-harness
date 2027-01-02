"""Linux release benchmark for the 10 ms action / 100 ms startup limits.

Use performance.py's CLI and an isolated test runner with Playwright + psutil.
DREAMING_TRIALS and DREAMING_LAUNCHES adjust sampling. Run without recording,
other browser workloads or concurrent builds. Never pair with a real home.
"""
import json
import os
import platform
import shutil
import subprocess
import tempfile
from pathlib import Path
from statistics import median
from time import perf_counter, sleep

import psutil
from playwright.sync_api import expect, sync_playwright

from browser import connect, digest, isolated, options, service
from performance import PANEL_VISIBILITY, panel_trial, stats, trial

# A mark alone is not success: confirm the rendered target too. Queue the
# frame directly from the mutation checkpoint, not a PerformanceObserver task.
# Neither requestAnimationFrame nor a subsequent task proves physical display.
PROBE = """
window.arm = (mode, selector, text, kind, visiblePanel = false) => {
""" + PANEL_VISIBILITY + """
  window.proof = new Promise((resolve, reject) => {
    const opening = mode === "navigation";
    const latest = name => performance.getEntriesByName("dreaming:" + name).at(-1)?.startTime;
    let start = opening ? 0 : null;
    if (!opening) {
      addEventListener(kind, e => {
        if (e.isTrusted) start = e.timeStamp;
      }, {capture:true, once:true});
    }
    const cutoff = setTimeout(() => reject(Error("Missing app response: " + selector)), 10000);
    const observer = new MutationObserver(() => {
      if (start === null) return;
      const commit = latest(mode === "local" ? "dom-commit" : "readback-dom");
      const target = document.querySelector(selector);
      if (!(commit >= start) || !target || (text && target.textContent.trim() !== text)) return;
      const handler = latest("handler");
      if (!opening && !(handler >= start)) return;
      observer.disconnect();
      const result = {start, commitMs:commit-start, domMs:performance.now()-start};
      if (!opening) result.dispatchMs = handler-start;
      requestAnimationFrame(() => setTimeout(() => {
        clearTimeout(cutoff);
        result.frameTaskMs = performance.now()-start;
        if (visiblePanel ? !panelVisible(selector, text) :
            (!target.isConnected || !target.getClientRects().length ||
             (text && target.textContent.trim() !== text))) {
          reject(Error("Target not present at frame: " + selector));
        } else resolve(result);
      }, 0));
    });
    observer.observe(document,{childList:true,subtree:true,attributes:true,characterData:true});
  });
};
window.arm("navigation","#token:not(:disabled),#objective:not(:disabled)","");
"""


def launch(pw, args, root):
    return pw.chromium.launch(executable_path=args.chromium, headless=True,
                              chromium_sandbox=True, env=isolated(root),
                              args=["--disable-background-networking"])


def tab(browser):
    return browser.new_page(viewport={"width": 1440, "height": 900},
                            color_scheme="dark", reduced_motion="reduce")


def startup(pw, args):
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        # Fixture provisioning only. No browser, app process or cookie exists.
        subprocess.run(["git", "init", "-q", str(root / "Dreaming demo β")],
                       check=True, env=isolated(root))
        shutil.copytree(args.dist, root / "assets")
        start = perf_counter()

        def elapsed():
            return (perf_counter() - start) * 1000

        with service(args, root) as (origin, code):
            row = {"scenario": "full-launch", "serviceReadyMs": elapsed()}
            browser = launch(pw, args, root)
            try:
                row["browserReadyMs"] = elapsed()
                page = tab(browser)
                page.add_init_script(script=PROBE)
                page.goto(origin, wait_until="domcontentloaded")
                page.evaluate("window.proof")
                row["pairingPromptMs"] = elapsed()
                try:
                    page.locator("#token").fill(code)
                    trial(page, "pair", "service", "#objective:not(:disabled)",
                          page.get_by_role("button", name="Connect", exact=True).click)
                except Exception:
                    raise AssertionError("Could not verify the paired workspace") from None
                row["authenticatedReadyMs"] = elapsed()
                return row
            finally:
                browser.close()


def actions(page, origin, n):
    frames = page.evaluate("""() => new Promise(done => {
        const times = [];
        function tick(t) {
          times.push(t);
          if (times.length === 31) done(times.slice(1).map((v,i) => v-times[i]));
          else requestAnimationFrame(tick);
        }
        requestAnimationFrame(tick);
    })""")
    rows = []
    page.add_init_script(script=PROBE)
    cdp = page.context.new_cdp_session(page)
    for i in range(n):
        cdp.send("Network.clearBrowserCache")
        for scenario in ("cold-navigation", "warm-navigation"):
            page.goto(origin, wait_until="domcontentloaded")
            result = page.evaluate("window.proof")
            expect(page.locator("#objective")).to_be_enabled()
            rows.append({"scenario": scenario, "sample": i, **result})

    def click(name, source, target, text="", mode="local"):
        result = trial(page, name, mode, target, page.locator(source).first.click, text)
        rows.append({"sample": i, **result})

    for i in range(2):
        if i:
            page.locator('nav [data-action="new"]').click()
        page.locator("#objective").fill(f"Local mission {i}")
        page.locator("form.composer button.primary").click()
        expect(page.locator("main .status").first).to_have_text("planning")
    for i in range(n):
        # Always select a different chat; check its actual objective.
        click("switch", f'nav .row[title="Local mission {i % 2}"]',
              "main .objective", f"Local mission {i % 2}")
    for i in range(n):
        for name, panel in (("profiles", "profiles"), ("cockpit", "router"),
                            ("supervisor", "supervisor")):
            rows.append({"sample": i, **panel_trial(page, name, panel)})
        click("dismiss", 'aside [data-action="inspect"]', '.shell[data-inspect=false]')
        click("new", 'nav [data-action="new"]', "#objective")
        click("search", 'nav [data-action="palette"]', "#search")
        match = page.locator("#matches button").first
        selected = match.get_attribute("title") or match.text_content().strip()
        click("select", "#matches button", "main .objective", selected)
        expect(page.locator("#mission-search")).to_have_count(0)
        click("refresh", 'header [data-action="refresh"]', "main .objective", selected, "service")
    for i in range(n):
        page.locator('nav [data-action="new"]').click()
        page.locator("#objective").fill(f"Run {i}")
        click("start", "form.composer button.primary", "main .status", "planning", "service")
        expect(page.locator("main .objective")).to_have_text(f"Run {i}")
        click("stop", '[data-action="stop"]', "main .status", "stopped", "service")
        expect(page.locator("main .objective")).to_have_text(f"Run {i}")
    return rows, frames


INCOMPLETE_PSS = "Incomplete process tree; cannot report a PSS total"


def _descendant_inventory(owner):
    # Only the isolated runner's descendants. Store psutil identities (PID +
    # creation time), not just PIDs, and reject observed exit/reuse races.
    try:
        inventory = {}
        for child in owner.children(recursive=True):
            parent_pid = child.ppid()
            if not child.is_running():
                raise RuntimeError(INCOMPLETE_PSS)
            inventory[child.pid] = (child, parent_pid)
        return inventory
    except psutil.Error:
        raise RuntimeError(INCOMPLETE_PSS) from None


def _lineage(pid, inventory, owner_pid):
    seen = set()
    while pid != owner_pid:
        if pid in seen or pid not in inventory:
            raise RuntimeError(INCOMPLETE_PSS)
        seen.add(pid)
        pid = inventory[pid][1]
    return seen


class PssSampler:
    """Track the two exact executable roots and their attached descendants."""

    def __init__(self, owner, server_path, chromium_path):
        self.owner = owner
        server_path, chromium_path = (str(Path(path).resolve()) for path in (server_path, chromium_path))
        if server_path == chromium_path:
            raise RuntimeError(INCOMPLETE_PSS)
        inventory = _descendant_inventory(owner)
        ancestry = {pid: _lineage(pid, inventory, owner.pid) for pid in inventory}
        server, browser, matched = [], [], set()
        try:
            # Visit ancestors first, then stop inspecting executable paths
            # below matched roots. Renderer/zygote executables may be the
            # same as Chromium, but all are attributed via parent linkage.
            for pid in sorted(inventory, key=lambda pid: len(ancestry[pid])):
                if (ancestry[pid] - {pid}) & matched:
                    continue
                child, parent_pid = inventory[pid]
                exe = child.exe()
                if not child.is_running():
                    raise RuntimeError(INCOMPLETE_PSS)
                if exe == server_path and parent_pid == owner.pid:
                    server.append(pid)
                    matched.add(pid)
                if exe == chromium_path:
                    browser.append(pid)
                    matched.add(pid)
        except psutil.Error:
            raise RuntimeError(INCOMPLETE_PSS) from None
        if len(server) != 1 or len(browser) != 1:
            raise RuntimeError(INCOMPLETE_PSS)
        self.roots = {"server": inventory[server[0]][0], "chromium": inventory[browser[0]][0]}
        self.executables = {"server": server_path, "chromium": chromium_path}

    def capture_groups(self):
        inventory = _descendant_inventory(self.owner)
        groups = {key: [] for key in self.roots}
        try:
            for key, root in self.roots.items():
                current = inventory.get(root.pid, (None, None))[0]
                # A fresh Process object also checks the executable in case
                # the same live PID has exec'd a different program.
                if current != root or current.exe() != self.executables[key] or not current.is_running():
                    raise RuntimeError(INCOMPLETE_PSS)
        except psutil.Error:
            raise RuntimeError(INCOMPLETE_PSS) from None
        if inventory[self.roots["server"].pid][1] != self.owner.pid:
            raise RuntimeError(INCOMPLETE_PSS)
        for pid, (child, _) in inventory.items():
            ancestry = _lineage(pid, inventory, self.owner.pid)
            matches = [name for name, root in self.roots.items() if root.pid in ancestry]
            if len(matches) > 1:
                raise RuntimeError(INCOMPLETE_PSS)
            if matches:
                groups[matches[0]].append(child)
        return groups

    @staticmethod
    def sum_groups(groups):
        # This is a sequential point sample, not an atomic/high-water sample.
        # An observed disappearance or missing PSS invalidates the point.
        sums = {}
        try:
            for name, children in groups.items():
                total = 0
                for child in children:
                    if not child.is_running():
                        raise RuntimeError(INCOMPLETE_PSS)
                    pss = getattr(child.memory_full_info(), "pss", None)
                    if not isinstance(pss, int) or pss <= 0 or not child.is_running():
                        raise RuntimeError(INCOMPLETE_PSS)
                    total += pss
                if not total:
                    raise RuntimeError(INCOMPLETE_PSS)
                sums[name] = total
        except psutil.Error:
            raise RuntimeError(INCOMPLETE_PSS) from None
        return {"serverPss": sums["server"], "chromiumPss": sums["chromium"],
                "serverProcesses": len(groups["server"]), "browserProcesses": len(groups["chromium"]),
                "totalPss": sums["server"] + sums["chromium"]}

    def point(self):
        groups = self.capture_groups()
        sums = self.sum_groups(groups)
        # Check membership again: a new child, exit or branch move observed
        # across the read invalidates it. This still cannot see transient
        # processes born and gone between inventories.
        after = self.capture_groups()
        if any(set(groups[key]) != set(after[key]) for key in groups):
            raise RuntimeError(INCOMPLETE_PSS)
        return sums


def memory(page, server_path, chromium_path):
    # Separate workload: sampling /proc during official click latency would
    # contaminate it. Pin the launched roots; do not count other branches.
    snapshots = []
    sampler = PssSampler(psutil.Process(), server_path, chromium_path)
    cdp = page.context.new_cdp_session(page)

    def point(phase, count):
        snapshots.append({"phase": phase, "count": count, **sampler.point(),
                          "domCounters": cdp.send("Memory.getDOMCounters"),
                          "markCount": page.evaluate('performance.getEntriesByType("mark").length')})

    sleep(1)
    point("idle", 0)
    for i in range(24):
        if i:
            page.locator('nav [data-action="new"]').click()
        page.locator("#objective").fill(f"Planning {i:02}")
        page.locator("form.composer button.primary").click()
        expect(page.locator("main .status").first).to_have_text("planning")
        expect(page.locator("nav .row")).to_have_count(i + 1)
        point("planning", i + 1)
    sleep(1)
    point("steady", 24)
    for i in range(96):
        objective = f"Planning {i % 24:02}"
        page.locator(f'nav .row[title="{objective}"]').click()
        expect(page.locator("main .objective")).to_have_text(objective)
        expect(page.locator("main .status").first).to_have_text("planning")
        if (i + 1) % 8 == 0:
            point("switch", i + 1)
    for i in range(24):
        page.locator(f'nav .row[title="Planning {i:02}"]').click()
        page.locator('[data-action="stop"]').click()
        expect(page.locator("main .status").first).to_have_text("stopped")
        point("stopped", i + 1)
    sleep(3)
    point("retainedAfterStop", 24)
    return snapshots


def summarize(rows):
    groups = {}
    for row in rows:
        name = row["scenario"]
        if name == "full-launch":
            metrics = ("serviceReadyMs", "browserReadyMs", "pairingPromptMs", "authenticatedReadyMs")
            budget = 100
        else:
            metrics = ("commitMs", "domMs", "frameTaskMs")
            budget = 100 if name.endswith("-navigation") else 10
        for key in metrics:
            groups.setdefault((name, key, budget), []).append(row)
            if budget == 10:
                groups.setdefault(("all-actions", key, budget), []).append(row)
    results = {}
    for (name, key, budget), group in groups.items():
        worst = max(group, key=lambda r: r[key])
        results[f"{name}.{key}"] = {
            **stats([r[key] for r in group], budget),
            "slowest": [worst["scenario"], worst["sample"]],
        }
    return results


def main():
    args = options()
    samples = int(os.environ.get("DREAMING_TRIALS", "100"))
    launches = int(os.environ.get("DREAMING_LAUNCHES", "20"))
    if args.profile != "release" or min(samples, launches) < 1:
        raise SystemExit("Requires release service + UI and positive sample counts")
    load = os.getloadavg()
    with sync_playwright() as pw:
        rows = [{"sample": i, **startup(pw, args)} for i in range(launches)]
        for job in (actions, memory):
            with tempfile.TemporaryDirectory() as d, service(args, Path(d)) as (origin, code):
                browser = launch(pw, args, Path(d))
                try:
                    version = browser.version
                    page = tab(browser)
                    connect(page, origin, code)
                    if job is actions:
                        clicks, frames = actions(page, origin, samples)
                        rows.extend(clicks)
                    else:
                        ram = memory(page, args.server, args.chromium)
                finally:
                    browser.close()
    trace = args.out / "samples.json"
    trace.write_text(json.dumps({"timings": rows, "frameIntervalsMs": frames, "pssBytes": ram}))
    metrics = summarize(rows)
    summary = {
        "revision": args.revision, "platform": platform.platform(), "chromium": version,
        "wasmSha256": digest(args.dist / "dreaming_web_bg.wasm"), "serverSha256": digest(args.server),
        "traceSha256": digest(trace), "loadBefore": load, "loadAfter": os.getloadavg(),
        "hz": 1000 / median(frames), "metrics": metrics,
        "scope": "1440x900 Linux Chromium headless, release, dark reduced motion, loopback. No native providers or Windows.",
        "launch": "Clock begins before service spawn, includes fresh Chromium, first pairing prompt, automated pairing and confirmed usable workspace (including automation overhead).",
        "navigation": "Already paired, zero Missions. Clear HTTP cache once per cold/warm pair; browser process remains open.",
        "actions": "Trusted click timestamp to product mark, confirmed DOM and frame+task opportunity, not display hardware. Two initial local planning Missions, then one extra stopped Mission per Start/Stop pair.",
        "memory": "Separate run: sequential Linux PSS point samples from the tracked service and Chromium executable roots plus their attached descendants. Playwright controller, other branches, detached/orphaned processes are excluded. An observed incomplete tree invalidates the sample. Not atomic, peak, leak or live-agent RAM proof. 24 local planning states, 96 switches, all stopped and history retained for 3 s; zero model processes. Verdict below covers timing budgets only.",
        "peakSample": max(ram, key=lambda r: r["totalPss"]),
        "verdict": "TARGET_NOT_MET" if any(r["misses"] for r in metrics.values()) else "WITHIN_SAMPLE_ONLY",
    }
    (args.out / "summary.json").write_text(json.dumps(summary, indent=2))
    print(summary["verdict"], summary["traceSha256"])


if __name__ == "__main__":
    main()
