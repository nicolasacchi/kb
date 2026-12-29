// One page over one mock daemon: a fresh browser context, a fresh daemon and, when asked, a slow
// line between them. The scenarios drive it; nothing here knows which bundle is the newer one.
import { startLink } from "./link.mjs";
import { MockDaemon } from "./daemon.mjs";
import { installProbe } from "./probe.mjs";

/** How long the button is down in a click: a page may use that time to prepare, as it does for a person. */
const PRESS_MS = 60;
/** Nothing may move for this long before a screen counts as settled. */
const REST_MS = 250;
const ACTION_TIMEOUT_MS = 20_000;

const PREFS = { "kb-term-switch-open": "1", "kb-term-rail-open": "1", "kb-term-rail-tab": "now" };
const COSTS = { scriptMs: "ScriptDuration", layoutMs: "LayoutDuration", styleMs: "RecalcStyleDuration", taskMs: "TaskDuration" };

const testId = (id) => `[data-testid="${id}"]`;

/** Polls `test` until it holds; throws with `what` when it does not in time. */
export async function until(test, what, timeoutMs) {
  const from = performance.now();
  while (!test()) {
    if (performance.now() - from > timeoutMs) throw new Error(`${what}: not within ${timeoutMs} ms`);
    await new Promise((r) => setTimeout(r, 20));
  }
}

/**
 * The longest run of requests that waited for each other, or could have: each was asked for after the one
 * before it was there. `spans`: `{ from, to }` of each request.
 */
export function longestChain(spans) {
  let length = 0;
  let free = -Infinity;
  for (const { from, to } of [...spans].sort((a, b) => a.to - b.to)) {
    if (from < free) continue;
    length += 1;
    free = to;
  }
  return length;
}

export class Session {
  /**
   * `cell`: `{ device, rtt, daemon, prefs }`, where `daemon` is what `MockDaemon` takes and `prefs` are more of
   * the browser's stored settings.
   */
  static async open(browser, cell, { devices, phoneCpu, timeoutMs }) {
    const s = new Session();
    s.phone = cell.device === "phone";
    s.rtt = cell.rtt;
    s.timeoutMs = timeoutMs;
    s.errors = [];
    try {
      s.daemon = await new MockDaemon(cell.daemon).listen();
      s.link = cell.rtt > 0 ? await startLink(s.daemon.port, cell.rtt) : null;
      s.origin = `http://127.0.0.1:${(s.link ?? s.daemon).port}`;
      s.context = await browser.newContext({
        ...(s.phone ? devices["Pixel 7"] : { viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 }),
        colorScheme: "dark",
        serviceWorkers: "block",
      });
      s.page = await s.context.newPage();
      s.page.setDefaultTimeout(ACTION_TIMEOUT_MS);
      s.page.on("pageerror", (e) => s.errors.push(String(e.message).slice(0, 300)));
      await s.page.addInitScript((prefs) => {
        // The empty page between two loads has no storage, and asking for it is an error.
        if (window.location.protocol === "about:") return;
        for (const [k, v] of Object.entries(prefs)) window.localStorage.setItem(k, v);
      }, { ...PREFS, ...cell.prefs });
      await s.page.addInitScript(installProbe);
      s.cdp = await s.context.newCDPSession(s.page);
      await s.cdp.send("Performance.enable");
      await s.cdp.send("HeapProfiler.enable");
      if (s.phone && phoneCpu > 1) await s.cdp.send("Emulation.setCPUThrottlingRate", { rate: phoneCpu });
      return s;
    } catch (e) {
      await s.close();
      throw e;
    }
  }

  async close() {
    await this.context?.close().catch(() => {});
    await this.link?.close();
    await this.daemon?.close();
  }

  terminal(id) {
    return this.daemon.terminals.get(id);
  }

  // ---------------------------------------------------------------- waiting

  /** The page has asked for everything it wants: no request for a while, a round trip counted in. */
  calm(ms = 200) {
    return this.daemon.quiet(ms + 2 * this.rtt, this.timeoutMs);
  }

  async load(path, selector) {
    await this.page.goto(this.origin + path, { waitUntil: "load" });
    await this.page.locator(selector).first().waitFor();
    await this.page.evaluate(() => document.fonts.ready.then(() => undefined));
    await this.calm(500);
  }

  async result() {
    const at = await this.page.evaluate(() => window.__kbPerf.result);
    if (at.error) throw new Error(JSON.stringify(at));
    return at;
  }

  watch(options) {
    return this.page.evaluate((o) => window.__kbPerf.watch(o), { restMs: REST_MS, timeoutMs: this.timeoutMs, ...options });
  }

  /**
   * A page load of `path`, from its start to the settled screen, with what the browser's cache holds by now.
   * Traffic is that of the whole load, also what comes after the right screen.
   */
  async openLink(path, watch) {
    // The page before it lets go of its connections first.
    await this.page.goto("about:blank");
    await this.calm(500);
    const net = this.daemon.mark();
    const options = JSON.stringify({ own: "", restMs: REST_MS, timeoutMs: this.timeoutMs, ...watch, from: "load" });
    // Runs before the page's own scripts, before or after the probe.
    await this.cdp.send("Page.enable");
    const { identifier } = await this.cdp.send("Page.addScriptToEvaluateOnNewDocument", {
      source: `{ const o = ${options}; if (window.__kbPerf) window.__kbPerf.watch(o); else window.__kbPerfArmed = o; }`,
    });
    try {
      await this.page.goto(this.origin + path, { waitUntil: "commit" });
      const at = await this.result();
      await this.calm(500);
      const { paintMs, fetched } = await this.page.evaluate(() => window.__kbPerf.loaded());
      const d = this.daemon.since(net);
      return {
        ...at,
        paintMs,
        chain: longestChain(fetched.filter((r) => r.from < at.rightMs)),
        kib: (d.httpBytes + d.wsBytes) / 1024,
        requests: d.requests,
        sockets: d.sockets,
        tickets: d.tickets,
      };
    } finally {
      await this.cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
    }
  }

  /** Wait for a screen without a click: `what` is "terminal" (then `id` names it) or "conversation". */
  async see(what, marker, id = "") {
    await this.watch({ what, marker, own: `${id}:`, from: "now" });
    return this.result();
  }

  // ---------------------------------------------------------------- measuring

  async costs() {
    const { metrics } = await this.cdp.send("Performance.getMetrics");
    const by = new Map(metrics.map((m) => [m.name, m.value]));
    return Object.fromEntries(Object.entries(COSTS).map(([k, name]) => [k, (by.get(name) ?? 0) * 1000]));
  }

  /** Main-thread time and traffic between now and the call of the returned function. */
  async meter() {
    const net = this.daemon.mark();
    const before = await this.costs();
    return async () => {
      const after = await this.costs();
      const d = this.daemon.since(net);
      return {
        ...Object.fromEntries(Object.keys(COSTS).map((k) => [k, after[k] - before[k]])),
        kib: (d.httpBytes + d.wsBytes) / 1024,
        requests: d.requests,
        sockets: d.sockets,
        tickets: d.tickets,
        takes: d.takes,
        tailKib: d.tailBytes / 1024,
        tailPolls: d.tailPolls,
      };
    };
  }

  /** What `press` leads to, from its click to the settled screen. */
  async measure(watch, press) {
    await this.watch({ from: "click", ...watch });
    const read = await this.meter();
    await press();
    const at = await this.result();
    return { ...at, ...(await read()) };
  }

  /** The heap after a forced collection. xterm keeps its rows in array buffers, which are counted apart. */
  async memory() {
    await this.cdp.send("HeapProfiler.collectGarbage");
    await this.cdp.send("HeapProfiler.collectGarbage");
    const heap = await this.cdp.send("Runtime.getHeapUsage");
    return {
      heapMib: heap.usedSize / 1048576,
      ...(typeof heap.backingStorageSize === "number" ? { buffersMib: heap.backingStorageSize / 1048576 } : {}),
      openSockets: this.daemon.openSockets,
    };
  }

  // ---------------------------------------------------------------- the reader's own acts

  press(locator) {
    return this.phone ? locator.tap() : locator.click({ delay: PRESS_MS });
  }

  /** Off the lists, so that no preview of another row opens under a resting pointer. */
  async rest() {
    if (!this.phone) await this.page.mouse.move(720, 450);
    await this.calm();
  }

  screenOf(id) {
    return { what: "terminal", marker: this.terminal(id).marker, own: `${id}:` };
  }

  /** The hub page's row. */
  async openFromHub(id) {
    const row = this.page.locator(`${testId("hub-row")}[data-term="${id}"]`);
    const values = await this.measure(this.screenOf(id), () => this.press(row));
    await this.rest();
    return values;
  }

  /** Another terminal, by the way each device offers: the left list, or the switcher sheet of a phone. */
  async switchTo(id) {
    let row = this.page.locator(`${testId("switch-row")}[data-term="${id}"]`);
    if (this.phone) {
      await this.press(this.page.locator(`${testId("kb-term-switcher-btn")}:visible`));
      row = this.page.locator(`${testId("kb-term-switcher-pop")} ${testId("kb-term-switcher-row")}[data-term="${id}"]`);
      await row.waitFor();
    }
    const values = await this.measure(this.screenOf(id), () => this.press(row));
    await this.rest();
    return values;
  }

  /** Open the conversation of the terminal on screen: the title bar's icon, or its row of More when the bar is too narrow. */
  async openConversation(marker) {
    let control = this.page.locator(testId("kb-term-bar-conversation"));
    if (!(await control.isVisible())) {
      await this.page.locator(testId("kb-term-more")).click();
      control = this.page.locator(testId("kb-term-conversation"));
      await control.waitFor();
    }
    return this.measure({ what: "conversation", marker }, () => this.press(control));
  }
}
