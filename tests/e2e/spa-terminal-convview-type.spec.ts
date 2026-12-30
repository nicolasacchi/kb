import { test, expect, type Page } from "./test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { awaitFitSettled } from "./fixtures/term-fit";
import { touchDrag } from "./fixtures/touch-drag";
import { openPhoneReader, openReader, PHONE_CONVERSATION, turnsSettled } from "./fixtures/reader";

// CVTYPE - the Conversation view stays open while the operator types AND sends (desktop and phone): it
// opens and closes only by its own controls. The phone cases model the soft keyboard with CDP
// `Emulation.setDeviceMetricsOverride` (the layout and visual viewport shrink, the SCREEN keeps its
// size): `page.setViewportSize` alone is not a keyboard.
// The `/view` read is mocked with SYNTHETIC turns; the xterm, the phone scroller, the geometry and the fake
// tap's recorded input are real. CHROMIUM only (real Android is the operator's by-hand pass).

interface Stats {
  inputs: string[];
}

const PROXY = "[data-kb-term-input]";
const VP = "[data-kb-term-viewport]";
const CONV = ".kb-term-phone__conv";
const WATCH = ".kb-term-phone__watch";
const SCROLL = '[data-testid="convview-scroll"]';
const VIEW = "[data-kb-convview]";
const KB_NO_ROOM = "No room for the conversation view above the prompt while the keyboard is open.";

const BOX = [
  "\r\n",
  "─".repeat(100),
  "\r\n> \r\n",
  "─".repeat(100),
  "\r\n  status line\r\n  mode line",
  "\u001b[3A\u001b[3G",
].join("");

function turn(ordinal: number): unknown {
  const human = ordinal % 2 === 0;
  return {
    id: `t-${String(ordinal).padStart(12, "0")}`,
    ordinal,
    role: human ? "human" : "assistant",
    ts: null,
    sidechain: false,
    agent_id: null,
    items: [{ item: "Prose", text: human ? `synthetic operator prompt number ${ordinal}` : `synthetic answer ${ordinal}. ${"filler text for height ".repeat(14)}` }],
    raw_lines: [ordinal],
  };
}

/** `delayFirstMs` delays only the FIRST `/view` answer (a cold eligibility read). */
async function mockView(page: Page, total: number, delayFirstMs = 0): Promise<void> {
  const turns = Array.from({ length: total }, (_, i) => turn(i));
  const gen = `${Math.floor(Date.now() / 1000) - 30}-${total}`;
  let first = true;
  await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
    if (first) {
      first = false;
      if (delayFirstMs > 0) await new Promise((r) => setTimeout(r, delayFirstMs));
    }
    const u = new URL(route.request().url());
    const fields = (u.searchParams.get("fields") ?? "").split(",");
    const spec = u.searchParams.get("turns") ?? "40";
    let picked = turns as Array<{ ordinal: number }>;
    if (/^\d+$/.test(spec)) picked = picked.slice(Math.max(0, picked.length - Number(spec)));
    else if (spec.includes("..")) {
      const [a, b] = spec.split("..").map(Number);
      picked = picked.filter((t) => t.ordinal >= a && t.ordinal <= b);
    }
    const body: Record<string, unknown> = {
      grammar: "session-view/1",
      session_id: SID,
      kb: "mem",
      artifact_id: "synthetic",
      turns_total: turns.length,
      turns_returned: picked.length,
    };
    if (fields.includes("turns")) body.turns = picked;
    if (fields.includes("conversation")) {
      body.conversation = {
        schema: "conversation/1",
        total: 0,
        from: null,
        next_cursor: null,
        capture_gen: gen,
        unchanged: u.searchParams.get("conv_gen") === gen,
        rows: [],
      };
    }
    await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
  });
  await page.route(new RegExp(`/api/sessions/${SID}$`), (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ session_id: SID, kb: "mem", source_relative: "sessions/synthetic-convview.html" }),
    }),
  );
}

const typed = (stats: Stats): string =>
  stats.inputs
    .map((f) => JSON.parse(f) as { t: string; data?: string })
    .filter((m) => m.t === "input")
    .map((m) => m.data ?? "")
    .join("");

async function openPhone(page: Page, delayFirstMs = 0): Promise<Stats> {
  await installCloseWatcherStub(page);
  const stats = (await installFakeTerminal(page, {
    total: 300,
    seedLines: 300,
    harness: "claude",
    tailText: BOX,
    drive: true,
    viewer: "ws-e2eviewer01",
  })) as Stats;
  await mockView(page, 24, delayFirstMs);
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await expect(page.locator(".kb-drive")).toBeVisible();
  return stats;
}

async function dragTerminal(page: Page, px = 300, dy = 20): Promise<void> {
  const w = (await page.locator(WATCH).boundingBox())!;
  await touchDrag(page, Math.round(w.x + 40), Math.round(w.y + dy), Math.round(w.y + dy + px));
}

async function viewport(page: Page): Promise<{ vy: number; base: number }> {
  const vp = page.locator(VP);
  return { vy: Number(await vp.getAttribute("data-kb-term-vy")), base: Number(await vp.getAttribute("data-kb-term-base")) };
}

/**
 * The soft keyboard, modelled: the layout and visual viewport shrink to `height`, the screen keeps its size.
 * The session stays attached so the override holds until the page closes (or `height` is the full 844 again).
 */
async function keyboard(page: Page, height: number): Promise<void> {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setDeviceMetricsOverride", {
    width: 390,
    height,
    deviceScaleFactor: 1,
    mobile: true,
    screenWidth: 390,
    screenHeight: 844,
  });
  await expect.poll(() => page.evaluate(() => Math.round(window.visualViewport?.height ?? 0))).toBe(height);
}

/** Diagnostics for the keyboard signal and the room, printed to the CI log (the numbers behind the PR body). */
async function diag(page: Page, label: string): Promise<void> {
  const d = await page.evaluate((sel) => {
    const a = document.activeElement;
    const watch = document.querySelector(sel.watch)?.getBoundingClientRect();
    const screen = document.querySelector(".xterm-screen")?.getBoundingClientRect();
    const rows = Number(document.querySelector(sel.vp)?.getAttribute("data-kb-term-rows"));
    return {
      innerH: window.innerHeight,
      vvH: window.visualViewport?.height,
      vvScale: window.visualViewport?.scale,
      screenWH: [window.screen.width, window.screen.height],
      active: a ? `${a.tagName}${a.hasAttribute("data-kb-term-input") ? "[proxy]" : ""}` : null,
      watchTop: watch?.top,
      watchH: watch?.height,
      dockH: document.querySelector(".kb-drive")?.getBoundingClientRect().height,
      screenTop: screen?.top,
      screenH: screen?.height,
      rows,
      cell: screen && rows ? screen.height / rows : null,
      conv: !!document.querySelector(sel.conv),
      convH: document.querySelector(sel.conv)?.getBoundingClientRect().height ?? null,
      toasts: [...document.querySelectorAll("[role=status],[role=alert],.toast")].map((e) => e.textContent),
    };
  }, { vp: VP, conv: CONV, watch: WATCH });
  console.log(`CVTYPE-DIAG ${label} ${JSON.stringify(d)}`);
}

async function geometry(page: Page): Promise<Record<string, number>> {
  return page.evaluate((sel) => {
    const r = (s: string): DOMRect => document.querySelector(s)!.getBoundingClientRect();
    const rows = Number(document.querySelector(sel.vp)!.getAttribute("data-kb-term-rows"));
    const screen = r(".xterm-screen");
    const conv = document.querySelector(sel.conv);
    return {
      visualViewportH: Math.round(window.visualViewport?.height ?? 0),
      aboveWatchH: Math.round(r(sel.watch).top),
      dockH: Math.round(r(".kb-drive").height),
      watchH: Math.round(r(sel.watch).height),
      cellPx: Math.round((screen.height / rows) * 10) / 10,
      rows,
      convH: conv ? Math.round(conv.getBoundingClientRect().height) : -1,
    };
  }, { vp: VP, conv: CONV, watch: WATCH });
}

test.describe("CVTYPE phone 390x844", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("the view stays open while typing with the keyboard up, keeps its scroll, and stays open through a send", async ({ page }) => {
    const stats = await openPhone(page);
    await openPhoneReader(page);
    const sc = page.locator(SCROLL);
    // A view that just opened goes to its end over a few frames: a position set meanwhile is lost to that.
    await turnsSettled(page);
    await sc.evaluate((e) => {
      e.scrollTop = 120;
    });
    // Near its top the list loads older turns above and keeps the place: the position is read after that.
    await turnsSettled(page);
    const before = await sc.evaluate((e) => e.scrollTop);
    expect(before).toBeGreaterThan(0);
    expect(await sc.evaluate((e) => e.scrollHeight - e.clientHeight - e.scrollTop), "away from the end, which is kept in view when the room shrinks").toBeGreaterThan(200);
    const down = await geometry(page);

    await page.locator(PROXY).focus();
    await diag(page, "keyboard-down");
    // 480 = a tall phone (about 790 px of browser viewport) minus a ~300 px soft keyboard. Measured on CI
    // at 390x844: header above the watch 153 px, dock 105 px with the keyboard up (153 px down), 40 rows of
    // 16 px. At 480 the watch is 222 px; the view gets what the prompt box strip leaves.
    await keyboard(page, 480);
    await page.waitForTimeout(500);
    await diag(page, "keyboard-480");
    await expect(page.locator(CONV)).toBeVisible();
    // Several frames of layout settling: the view must not close "geometry".
    await page.waitForTimeout(600);
    await expect(page.locator(CONV)).toBeVisible();
    const up = await geometry(page);
    test.info().annotations.push({ type: "geometry-keyboard-down", description: JSON.stringify(down) });
    test.info().annotations.push({ type: "geometry-keyboard-up", description: JSON.stringify(up) });
    expect(up.convH).toBeGreaterThanOrEqual(72);

    await page.keyboard.insertText("hello");
    await expect.poll(() => typed(stats)).toBe("hello");
    await page.keyboard.press("Backspace");
    await expect.poll(() => typed(stats)).toBe("hello\x7f");
    await page.keyboard.press("ArrowLeft");
    await page.waitForTimeout(300);
    await expect(page.locator(CONV)).toBeVisible();
    expect(Math.abs((await sc.evaluate((e) => e.scrollTop)) - before)).toBeLessThanOrEqual(2);
    // The view never covers the prompt box: it ends above its top rule. The synthetic box is 5 rows (rule,
    // typed line, rule, two status rows); the strip is the 6-row minimum.
    const clear = await page.evaluate((sel) => {
      const c = document.querySelector(sel.conv)!.getBoundingClientRect();
      const s = document.querySelector(".xterm-screen")!.getBoundingClientRect();
      const rows = Number(document.querySelector(sel.vp)!.getAttribute("data-kb-term-rows"));
      return s.bottom - 5 * (s.height / rows) - c.bottom;
    }, { vp: VP, conv: CONV });
    expect(clear).toBeGreaterThanOrEqual(-2);

    // The tap saw the typing, and the live terminal was not scrolled by it.
    const v = await viewport(page);
    expect(v.vy).toBe(v.base);

    // A send is not a reason to close: Enter reaches the agent and the view stays.
    await page.keyboard.press("Enter");
    await expect.poll(() => typed(stats)).toContain("\r");
    await page.waitForTimeout(400);
    await expect(page.locator(CONV)).toBeVisible();
  });

  test("Tab and Enter on the key bar both reach the agent and keep the view open", async ({ page }) => {
    const stats = await openPhone(page);
    await openPhoneReader(page);
    await page.locator('[data-testid="kb-drive-key-Tab"]').click();
    await expect.poll(() => stats.inputs.length).toBeGreaterThan(0);
    await expect(page.locator(CONV)).toBeVisible();
    const sent = stats.inputs.length;
    await page.locator('[data-testid="kb-drive-key-Enter"]').click();
    await expect.poll(() => stats.inputs.length).toBeGreaterThan(sent);
    await page.waitForTimeout(400);
    await expect(page.locator(CONV)).toBeVisible();
  });

  test("a drag never opens the view, however long; one press of the icon does, also while the read is slow", async ({ page }) => {
    // The read itself is slow (3 s): the press is not repeated.
    await openPhone(page, 3000);
    await dragTerminal(page, 300);
    // The drag is the terminal's own history: the live terminal left the bottom and nothing opened.
    await expect.poll(async () => {
      const v = await viewport(page);
      return v.vy < v.base;
    }).toBe(true);
    await page.waitForTimeout(3600);
    await expect(page.locator(CONV)).toHaveCount(0);
    await page.locator(PHONE_CONVERSATION).click();
    await expect(page.locator(CONV)).toBeVisible({ timeout: 8_000 });
    await expect(page.locator(PHONE_CONVERSATION)).toHaveAttribute("aria-pressed", "true");
  });

  // PHUI-TERM: the phone chrome shrank by 148 px (258 to 110 with direct typing), so the viewport that leaves the
  // old ~30 px of room is 148 px shorter than the 400 px this case used to raise.
  const NO_ROOM_VVH = 252;
  test(`with the keyboard up and no room (a ${NO_ROOM_VVH} px viewport leaves ~30 px) the view gives way without closing, says nothing, and comes back at the same place`, async ({ page }) => {
    const stats = await openPhone(page);
    await openPhoneReader(page);
    const sc = page.locator(SCROLL);
    // A view that just opened goes to its end over a few frames: a position set meanwhile is lost to that.
    await turnsSettled(page);
    await sc.evaluate((e) => {
      e.scrollTop = 120;
    });
    await turnsSettled(page);
    const before = await sc.evaluate((e) => e.scrollTop);
    await page.locator(PROXY).focus();
    await keyboard(page, NO_ROOM_VVH);
    await diag(page, "keyboard-no-room");
    await page.waitForTimeout(600);
    // Collapsed to its bar, or out of sight when not even the bar fits: never a list, never over the prompt or the dock.
    const state = await page.evaluate((sel) => {
      const view = document.querySelector("[data-kb-convview]");
      const conv = document.querySelector(sel.conv)?.getBoundingClientRect() ?? null;
      const dock = document.querySelector(".kb-drive")!.getBoundingClientRect();
      const screen = document.querySelector(".xterm-screen")!.getBoundingClientRect();
      const rows = Number(document.querySelector(sel.vp)!.getAttribute("data-kb-term-rows"));
      return {
        collapsed: view?.hasAttribute("data-collapsed") ?? false,
        convH: conv ? conv.height : 0,
        convBottom: conv && conv.height > 0 ? conv.bottom : null,
        dockTop: dock.top,
        boxTop: screen.bottom - 5 * (screen.height / rows),
      };
    }, { conv: CONV, vp: VP });
    test.info().annotations.push({ type: "no-room-state", description: JSON.stringify(state) });
    await expect(sc, "no list is drawn in a room that cannot hold one").toBeHidden();
    // What is left of it is its one 44 px bar at most, above the dock and above the prompt box.
    expect(state.convH, JSON.stringify(state)).toBeLessThanOrEqual(46);
    if (state.convBottom !== null) {
      expect(state.convBottom, JSON.stringify(state)).toBeLessThanOrEqual(state.dockTop + 1);
      expect(state.convBottom, JSON.stringify(state)).toBeLessThanOrEqual(state.boxTop + 2);
    }
    // It is still the open view to its icon, and no toast came with the keyboard.
    await expect(page.locator(PHONE_CONVERSATION)).toHaveAttribute("aria-pressed", "true");
    await expect(page.getByText(KB_NO_ROOM)).toHaveCount(0);
    // The prompt is typeable the whole time.
    await page.keyboard.insertText("x");
    await expect.poll(() => typed(stats)).toContain("x");

    // The keyboard goes: the view is back by itself, at the place it was read at.
    await keyboard(page, 844);
    await expect(page.locator(CONV)).toBeVisible({ timeout: 8_000 });
    await expect.poll(async () => Math.abs((await sc.evaluate((e) => e.scrollTop)) - before)).toBeLessThanOrEqual(2);
  });
});

test.describe("CVTYPE desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  test("typing, Backspace, arrows, a multi-line paste and a bare Enter all reach the agent and keep the view open", async ({ page }) => {
    const stats = (await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", tailText: BOX })) as Stats;
    await mockView(page, 24);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await awaitFitSettled(page);
    await page.waitForTimeout(400);

    await openReader(page);

    await page.locator(".xterm-helper-textarea").focus();
    await page.keyboard.type("hello");
    await page.keyboard.press("Backspace");
    await page.keyboard.press("ArrowLeft");
    await page.keyboard.press("ArrowUp");
    await page.evaluate(() => {
      const ta = document.querySelector(".xterm-helper-textarea") as HTMLTextAreaElement;
      const dt = new DataTransfer();
      dt.setData("text/plain", "line one\nline two");
      ta.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
    });
    await expect.poll(() => typed(stats)).toContain("hello");
    await expect.poll(() => typed(stats)).toContain("\x7f");
    await expect.poll(() => typed(stats)).toContain("line two");
    await page.waitForTimeout(300);
    await expect(page.locator(VIEW)).toBeVisible();

    await page.keyboard.press("Enter");
    await expect.poll(() => typed(stats)).toContain("\r");
    await page.waitForTimeout(300);
    await expect(page.locator(VIEW)).toBeVisible();
  });
});
