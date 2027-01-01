// What runs inside the page: it reads what the reader can see, once per animation frame, and says
// when it was right. Installed before the bundle loads, as `window.__kbPerf`. `installProbe` is
// serialised into the page, so it may use nothing from this module.
//
// WHEN A SCREEN COUNTS AS SHOWN. The text is read from the terminal itself (the xterm buffer's
// visible rows on the desktop, the drawn rows on a phone), never from a `live` flag: the stream is
// live before the first byte of the screen has arrived. Text that is in the visible rows at the
// start of one frame is drawn in that frame or, when the terminal was hidden until now, in the
// next one. So the time taken is that of the NEXT frame, for both bundles.

export function installProbe() {
  const P = { clickAt: null, startsAt: "click", result: null, frames: null };
  window.__kbPerf = P;
  // The first click (or key) after a watch was armed is where its clock starts.
  for (const [from, type] of [["click", "click"], ["key", "keydown"]]) {
    window.addEventListener(
      type,
      (e) => {
        if (P.clickAt === null && P.startsAt === from) P.clickAt = e.timeStamp;
      },
      true,
    );
  }
  // When the page asks a tap that kept silent to go on (`unpark`): before or after the pane of that terminal is
  // in the document. Counted for a connection that was silent before the watch began: one that had to be made
  // again has no output to ask for earlier.
  const silentSince = new WeakMap();
  let watches = 0;
  let current = null;
  const send = WebSocket.prototype.send;
  WebSocket.prototype.send = function (data) {
    if (data === '{"t":"park"}') silentSince.set(this, watches);
    else if (data === '{"t":"unpark"}' && current !== null && silentSince.get(this) < watches) {
      const id = /\/api\/terms\/([^/]+)\/ws/.exec(this.url)?.[1];
      current.unparks += 1;
      if (!document.querySelector(`[data-testid="term-shell"][data-term="${id}"]`)) current.unparksEarly += 1;
    }
    return send.call(this, data);
  };

  // How many components React draws, counted after each commit from the tree it has just made, as its own developer
  // tools do: a component that was drawn carries the first flag, one that was passed over does not. A new one is
  // counted apart. React looks for this hook when it starts, in a production build too.
  const PERFORMED_WORK = 1;
  const DRAWS = new Set([0, 1, 11, 15]); // function, class, forwardRef, simple memo
  const countDraws = (fiber, before, at) => {
    if (DRAWS.has(fiber.tag)) {
      if (before === null) at.mounts += 1;
      else if ((fiber.flags & PERFORMED_WORK) !== 0) at.redraws += 1;
    }
    // The same children as before: nothing under here was looked at.
    if (before !== null && fiber.child === before.child) return;
    for (let child = fiber.child; child !== null; child = child.sibling) {
      // A child that stands in both trees as it is was not looked at either.
      if (before === null || !standsIn(before, child)) countDraws(child, before === null ? null : child.alternate, at);
    }
  };
  const standsIn = (parent, child) => {
    for (let c = parent.child; c !== null; c = c.sibling) if (c === child) return true;
    return false;
  };
  window.__REACT_DEVTOOLS_GLOBAL_HOOK__ = {
    supportsFiber: true,
    renderers: new Map(),
    inject: () => 1,
    checkDCE() {},
    onCommitFiberUnmount() {},
    onPostCommitFiberRoot() {},
    onCommitFiberRoot(_id, root) {
      if (current !== null && root.current !== null) countDraws(root.current, root.current.alternate, current);
    },
  };

  // Page loads of the same files must all be told, and a load asks for more than the 250 a page keeps by default.
  performance.setResourceTimingBufferSize(5000);

  const DESKTOP = "[data-kb-term]";
  const PHONE = "[data-kb-term-viewport]";
  const host = () => document.querySelector(DESKTOP) ?? document.querySelector(PHONE);

  /** The rows of the terminal on screen, or null while there is none. */
  P.rows = () => {
    const el = host();
    if (!el || el.clientWidth === 0) return null;
    if (el.matches(DESKTOP)) {
      const term = el.__kbTerm;
      if (!term?.element || !el.contains(term.element)) return null;
      const b = term.buffer.active;
      return Array.from({ length: term.rows }, (_, y) => b.getLine(b.viewportY + y)?.translateToString(true) ?? "");
    }
    const rows = el.querySelector(".xterm-rows");
    return rows ? Array.from(rows.children, (r) => (r.textContent ?? "").replace(/\u00a0/g, " ")) : null;
  };

  /** Everything a later frame may still change about a terminal, or null while it is not ready. */
  const terminalAtRest = () => {
    const el = host();
    if (!el || el.getAttribute("data-kb-term-phase") !== "live") return null;
    if (el.matches(DESKTOP) && el.getAttribute("data-kb-term-fit") !== "settled") return null;
    if (document.querySelector('[data-testid="kb-term-overlay"]')) return null;
    const box = el.querySelector(".xterm-screen")?.getBoundingClientRect();
    return box ? `${Math.round(box.width)}x${Math.round(box.height)}/${el.__kbTerm?.cols ?? ""}x${el.__kbTerm?.rows ?? ""}` : null;
  };

  const list = () => document.querySelector('[data-testid="convview-scroll"]');

  /** The text of the turns that cross five points of the list's middle line. */
  const turnsInView = () => {
    const el = list();
    if (!el) return "";
    const box = el.getBoundingClientRect();
    const seen = new Set();
    for (const share of [0.05, 0.25, 0.5, 0.75, 0.95]) {
      const turn = document
        .elementFromPoint(box.left + box.width / 2, box.top + box.height * share)
        ?.closest('[data-testid="convview-turn"]');
      if (turn) seen.add(turn);
    }
    return Array.from(seen, (t) => t.textContent ?? "").join("\n");
  };
  const listAtRest = () => {
    const el = list();
    return el ? `${el.scrollHeight}/${el.clientHeight}/${Math.round(el.scrollTop)}` : null;
  };

  /** The conversation list in numbers. `held` of `total` turns are loaded, `mounted` are in the page. */
  P.list = () => {
    const el = list();
    const caption = document.querySelector('[data-testid="convview-caption"]')?.textContent ?? "";
    const m = /last (\d+) of (\d+)/.exec(caption);
    return {
      held: m ? Number(m[1]) : 0,
      total: m ? Number(m[2]) : 0,
      mounted: document.querySelectorAll('[data-testid="convview-turn"]').length,
      top: el ? el.scrollTop : 0,
    };
  };

  /**
   * Watch every frame until the right thing is on screen and at rest, and leave the promise in
   * `P.result` (it always resolves; `error` says what was there instead).
   *   what      "terminal" or "conversation"
   *   marker    text that only the right screen shows
   *   own       terminal only: text any screen of this terminal shows, the newest or an older one
   *   from      "click" or "key" (the next one starts the clock), "now", or "load" (the start of this page load)
   *   restMs    how long nothing may move before it counts as settled
   */
  P.watch = ({ what, marker, own, from, restMs, timeoutMs }) => {
    P.startsAt = from;
    P.clickAt = from === "now" ? performance.now() : from === "load" ? 0 : null;
    const armed = performance.now();
    const at = { ownMs: null, rightMs: null, settledMs: null, unparks: 0, unparksEarly: 0, redraws: 0, mounts: 0 };
    watches += 1;
    current = at;
    let sawOwn = false;
    let sawRight = false;
    let rest = null;
    let restSince = 0;
    /** One frame's look; true once the right thing has been at rest for long enough. */
    const look = (now) => {
      if (sawOwn && at.ownMs === null) at.ownMs = now - P.clickAt;
      if (sawRight && at.rightMs === null) at.rightMs = now - P.clickAt;
      const terminal = what === "terminal";
      const text = terminal ? (P.rows() ?? []).join("\n") : turnsInView();
      const right = text.includes(marker);
      sawRight ||= right;
      sawOwn ||= right || (terminal && text.includes(own));
      let still = null;
      if (right) still = terminal ? terminalAtRest() : listAtRest();
      if (still === null || still !== rest) {
        rest = still;
        restSince = now;
        return false;
      }
      if (at.rightMs === null || now - restSince < restMs) return false;
      at.settledMs = Math.max(at.rightMs, restSince - P.clickAt);
      return true;
    };
    const complaint = () => ({
      error: `the ${what} never showed "${marker}" at rest within ${timeoutMs} ms`,
      clicked: P.clickAt !== null,
      ...at,
      phase: host()?.getAttribute("data-kb-term-phase") ?? null,
      fit: host()?.getAttribute("data-kb-term-fit") ?? null,
      overlay: document.querySelector('[data-testid="kb-term-overlay"]')?.textContent ?? null,
      shows: (what === "terminal" ? (P.rows() ?? []).filter((r) => r.trim() !== "").slice(-4).join(" | ") : turnsInView()).slice(0, 400),
    });
    P.result = new Promise((resolve) => {
      const frame = () => {
        const now = performance.now();
        if (P.clickAt !== null && look(now)) resolve(at);
        else if (now - armed > timeoutMs) resolve(complaint());
        else requestAnimationFrame(frame);
      };
      requestAnimationFrame(frame);
    });
  };

  /** This page load so far: its first drawing, and when each file or answer that came over the line was asked for and there. */
  P.loaded = () => ({
    paintMs: performance.getEntriesByName("first-contentful-paint")[0]?.startTime ?? null,
    // Nothing is transferred for what the browser's cache answers.
    fetched: performance.getEntriesByType("resource").filter((r) => r.transferSize > 0).map((r) => ({ from: r.startTime, to: r.responseEnd })),
  });

  /** Start counting frames; `framesStop` answers how many there were and how long the longest ones took. */
  P.framesStart = () => {
    const f = { deltas: [], on: true, last: performance.now() };
    P.frames = f;
    const tick = () => {
      if (!f.on) return;
      const now = performance.now();
      f.deltas.push(now - f.last);
      f.last = now;
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  };
  P.framesStop = () => {
    const f = P.frames;
    f.on = false;
    return { frames: f.deltas.length, over50: f.deltas.filter((d) => d > 50).length, longestMs: Math.max(0, ...f.deltas) };
  };

  /** The highest output line number a terminal shows. */
  P.lastLine = (id) => {
    let max = 0;
    for (const row of P.rows() ?? []) {
      const m = row.startsWith(`${id}:`) ? /^[a-z0-9]+:(\d+):/.exec(row) : null;
      if (m) max = Math.max(max, Number(m[1]));
    }
    return max;
  };

  /** Read the conversation from top to bottom, most of a screen per frame. `blank`: frames with no turn in the middle. */
  P.sweep = ({ marker, timeoutMs }) =>
    new Promise((resolve) => {
      const began = performance.now();
      let blank = 0;
      const step = () => {
        const el = list();
        if (!el) return resolve({ error: "the conversation closed while it was read" });
        if (performance.now() - began > timeoutMs) return resolve({ error: `the end of the conversation was not reached within ${timeoutMs} ms` });
        const atEnd = el.scrollHeight - el.clientHeight - el.scrollTop <= 4;
        if (atEnd && turnsInView().includes(marker)) return resolve({ ...P.framesStop(), ms: performance.now() - began, blank });
        el.scrollTop += Math.round(el.clientHeight * 0.8);
        const box = el.getBoundingClientRect();
        if (!document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2)?.closest("[data-block]")) blank += 1;
        requestAnimationFrame(step);
      };
      P.framesStart();
      requestAnimationFrame(step);
    });

  // A watch over a page load is asked for before the page exists (`Session.openLink`).
  if (window.__kbPerfArmed) P.watch(window.__kbPerfArmed);
}
